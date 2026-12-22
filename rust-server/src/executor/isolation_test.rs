use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::failure::CompileFailure;
use super::sandbox::{COMPILE_MAX_STDERR_BYTES, CompileSandbox, absolute_path};
use super::toolchain::{configured, locate_real};
use super::{ExecVerdict, compile_code, run_compiled};
use crate::file::RunLimits;
use crate::test_toolchain::{self, Tool, ready};

const SHELL: &[Tool] = &[Tool::Bwrap, Tool::Prlimit, Tool::Shell];

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let dir = PathBuf::from(format!("files/test_isolation_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("directory");
        Self(dir)
    }

    fn sandbox(&self, wall_ms: u64) -> CompileSandbox {
        let mut sandbox =
            CompileSandbox::new(absolute_path(&self.0.to_string_lossy()).expect("absolute"));
        sandbox.limits.wall_ms = wall_ms;
        sandbox
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// About 40 seconds, written in a way that identifies the process in `/proc`.
fn unique_duration() -> String {
    format!(
        "40.{:015}",
        Uuid::new_v4().as_u128() % 1_000_000_000_000_000
    )
}

fn processes_mentioning(marker: &str) -> usize {
    let own = std::process::id().to_string();

    std::fs::read_dir("/proc")
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_string_lossy() != own)
                .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
                .filter(|cmdline| String::from_utf8_lossy(cmdline).contains(marker))
                .count()
        })
        .unwrap_or(0)
}

async fn wait_until(condition: impl Fn() -> bool) -> bool {
    let started = Instant::now();

    while started.elapsed() < Duration::from_secs(5) {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    condition()
}

#[tokio::test]
async fn an_interrupted_compilation_leaves_no_process_behind() {
    if !ready(SHELL) {
        return;
    }

    let dir = TestDir::new();
    let marker = unique_duration();
    let script = format!("sleep {marker} & sleep {marker}");

    let result = dir.sandbox(1_000).run("sh", &["-c", &script]).await;

    assert!(result.is_err(), "the time limit should interrupt");
    assert!(
        wait_until(|| processes_mentioning(&marker) == 0).await,
        "a process survived the time limit"
    );
}

#[tokio::test]
async fn an_abandoned_compilation_leaves_no_process_behind() {
    if !ready(SHELL) {
        return;
    }

    let dir = TestDir::new();
    let marker = unique_duration();
    let script = format!("sleep {marker} & sleep {marker}");
    let sandbox = dir.sandbox(30_000);

    let task = tokio::spawn({
        let script = script.clone();
        async move { sandbox.run("sh", &["-c", &script]).await.is_ok() }
    });

    assert!(
        wait_until(|| processes_mentioning(&marker) > 0).await,
        "the process should have started"
    );

    task.abort();

    assert!(
        wait_until(|| processes_mentioning(&marker) == 0).await,
        "a process survived the abandoned request"
    );
}

#[tokio::test]
async fn a_long_cpp_compilation_is_interrupted_within_its_budget() {
    if !ready(test_toolchain::CPP) {
        return;
    }

    let session = format!("test_long_{}", Uuid::new_v4().simple());
    let code = "template<int D, long N> struct T { static constexpr long v = T<D - 1, N * 2>::v + T<D - 1, N * 2 + 1>::v; };\ntemplate<long N> struct T<0, N> { static constexpr long v = N; };\nint main() { return (int)T<40, 1>::v; }\n";

    let started = Instant::now();
    let failure = compile_code("cpp", code, &session)
        .await
        .expect_err("the limits should interrupt");

    assert!(
        matches!(
            failure,
            CompileFailure::Timeout { .. } | CompileFailure::ResourceLimit { .. }
        ),
        "{failure:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        wait_until(|| processes_mentioning(&session) == 0).await,
        "the compiler survived"
    );
}

#[tokio::test]
async fn an_expanding_macro_is_interrupted_before_verification() {
    if !ready(test_toolchain::CPP) {
        return;
    }

    let mut code = String::from("#define A0 1,1,1,1,1,1,1,1\n");
    for i in 1..9 {
        code.push_str(&format!(
            "#define A{i} {}\n",
            vec![format!("A{}", i - 1); 8].join(",")
        ));
    }
    code.push_str("int values[] = { A8 };\nint main() { return 0; }\n");

    let failure = compile_code("cpp", &code, &format!("test_{}", Uuid::new_v4().simple()))
        .await
        .expect_err("the expansion should be refused");

    assert!(
        matches!(
            failure,
            CompileFailure::Timeout { .. } | CompileFailure::ResourceLimit { .. }
        ),
        "{failure:?}"
    );
}

#[tokio::test]
async fn the_compiler_does_not_receive_the_servers_environment() {
    if !ready(SHELL) {
        return;
    }

    let dir = TestDir::new();

    unsafe {
        std::env::set_var("ZEILE_COMPILE_ENV_TEST", "server-only-value");
    }
    let output = dir.sandbox(10_000).run("env", &[]).await;
    unsafe {
        std::env::remove_var("ZEILE_COMPILE_ENV_TEST");
    }

    let output = output.expect("env should run");
    let text = String::from_utf8_lossy(&output.stdout);

    assert!(text.contains("PATH="), "{text}");
    assert!(!text.contains("server-only-value"), "{text}");
}

#[tokio::test]
async fn compiler_output_is_kept_up_to_a_limit() {
    if !ready(SHELL) {
        return;
    }

    let dir = TestDir::new();
    let output = dir
        .sandbox(20_000)
        .run("sh", &["-c", "head -c 5000000 /dev/zero >&2; echo done"])
        .await
        .expect("should finish");

    assert!(output.success());
    assert_eq!(output.stderr.len(), COMPILE_MAX_STDERR_BYTES);
    assert!(output.stderr_truncated);
    assert!(!output.stdout_truncated);
    assert_eq!(output.stdout, b"done\n");
}

#[tokio::test]
async fn a_generated_file_has_a_size_limit() {
    if !ready(SHELL) {
        return;
    }

    let dir = TestDir::new();
    let output = dir
        .sandbox(30_000)
        .run("sh", &["-c", "head -c 300000000 /dev/zero > /app/large"])
        .await
        .expect("should finish");

    assert!(!output.success(), "a file above the limit was written");
}

#[tokio::test]
async fn a_missing_compiler_is_an_invocation_failure() {
    if !ready(test_toolchain::SANDBOX) {
        return;
    }

    let dir = TestDir::new();
    let failure = dir
        .sandbox(10_000)
        .run("compiler-that-does-not-exist", &[])
        .await
        .expect_err("nothing to run");

    assert!(
        matches!(failure, CompileFailure::Invocation { .. }),
        "{failure:?}"
    );
}

#[tokio::test]
async fn the_shared_cache_is_writable_by_the_compiler() {
    if !ready(SHELL) {
        return;
    }

    let dir = TestDir::new();
    let sandbox = dir.sandbox(10_000).with_shared_cache();
    let file = sandbox.cache_path(&format!("test_{}", Uuid::new_v4().simple()));
    let script = format!("echo kept > {file} && cat {file} && rm {file}");

    let output = sandbox
        .run("sh", &["-c", &script])
        .await
        .expect("should finish");

    assert!(sandbox.cache.is_some());
    assert_eq!(output.stdout, b"kept\n", "{}", output.diagnostics());
}

const CHILD_LANGUAGE: &str = "ZEILE_TEST_CHILD_LANGUAGE";
const CHILD_RAN: &str = "child compiled and ran the program";

/// Body of `a_compiler_is_found_with_only_the_servers_path`. It runs in its own
/// process because it depends on environment variables other tests also read.
#[tokio::test]
async fn child_compiles_without_compiler_variables() {
    let Ok(language) = std::env::var(CHILD_LANGUAGE) else {
        return;
    };

    for variable in ["GO_PATH", "CPP_PATH", "ZIG_PATH"] {
        assert!(std::env::var_os(variable).is_none(), "{variable} is set");
    }

    let code = match language.as_str() {
        "go" => "package main\n\nimport \"fmt\"\n\nfunc main() { fmt.Println(\"found\") }\n",
        "cpp" => "#include <iostream>\nint main() { std::cout << \"found\\n\"; }\n",
        _ => {
            "const std = @import(\"std\");\npub fn main() void { _ = std.fs.File.stdout().write(\"found\\n\") catch {}; }\n"
        }
    };

    let program = compile_code(&language, code, "test_child")
        .await
        .unwrap_or_else(|failure| panic!("{language}: {failure}"));
    let result = run_compiled(&program, None, RunLimits::default()).await;

    assert_eq!(result.verdict, ExecVerdict::Ok, "{result:?}");
    assert_eq!(result.stdout, "found\n");
    println!("{CHILD_RAN}");
}

/// The server image installs Go and Zig outside `/usr/bin` and sets no variable.
#[test]
fn a_compiler_is_found_with_only_the_servers_path() {
    let extra_dir = std::env::temp_dir().join(format!("zeile_path_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&extra_dir).expect("directory");

    for (language, tools, variable, name) in [
        ("go", test_toolchain::GO, "GO_PATH", "go"),
        ("cpp", test_toolchain::CPP, "CPP_PATH", "clang++"),
        ("zig", test_toolchain::ZIG, "ZIG_PATH", "zig"),
    ] {
        if !ready(tools) {
            continue;
        }

        let compiler = PathBuf::from(super::toolchain::locate(&configured(variable, name)));
        let outside_usr_bin = if language == "cpp" {
            std::os::unix::fs::symlink(&compiler, extra_dir.join(name)).expect("symlink");
            extra_dir.clone()
        } else {
            PathBuf::from(locate_real(&compiler.to_string_lossy()))
                .parent()
                .expect("compiler directory")
                .to_path_buf()
        };
        assert_ne!(outside_usr_bin, Path::new("/usr/bin"));

        let server_path = std::env::var("PATH").unwrap_or_default();
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "executor::isolation_test::child_compiles_without_compiler_variables",
                "--nocapture",
            ])
            .env_remove("GO_PATH")
            .env_remove("CPP_PATH")
            .env_remove("ZIG_PATH")
            .env(CHILD_LANGUAGE, language)
            .env(
                "PATH",
                format!("{}:{server_path}", outside_usr_bin.display()),
            )
            .output()
            .expect("child test");

        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        assert!(
            output.status.success() && text.contains(CHILD_RAN),
            "{language} in {}: {text}",
            outside_usr_bin.display()
        );
    }

    std::fs::remove_dir_all(&extra_dir).ok();
}

fn rust_sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source directory").flatten() {
        let path = entry.path();

        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

fn without_inline_tests(source: &str) -> &str {
    let cut = source.match_indices("#[cfg(test)]\nmod ").find(|(at, _)| {
        source[*at..]
            .lines()
            .nth(1)
            .is_some_and(|line| line.ends_with('{'))
    });

    cut.map_or(source, |(at, _)| &source[..at])
}

/// Outside `executor/`, only these programs may be started.
fn is_allowed_process(file: &str, call: &str) -> bool {
    let compact: String = call.chars().filter(|c| !c.is_whitespace()).collect();

    match file {
        "file/mod.rs" => {
            compact.starts_with("\"prlimit\")")
                || compact.starts_with("\"kill\")")
                || compact.starts_with("\"cargo\").arg(\"init\")")
        }
        _ => false,
    }
}

#[test]
fn compilers_are_only_started_by_the_executor() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&root, &mut files);

    let mut violations = Vec::new();

    for path in files {
        let relative = path
            .strip_prefix(&root)
            .expect("inside src")
            .to_string_lossy()
            .to_string();

        let is_test = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains("test"));
        if relative.starts_with("executor/") || is_test {
            continue;
        }

        let source = std::fs::read_to_string(&path).expect("source file");
        let production = without_inline_tests(&source);

        for (at, call) in production.match_indices("Command::new(") {
            if !is_allowed_process(&relative, &production[at + call.len()..]) {
                violations.push(format!("{relative}: process started outside executor/"));
            }
        }

        for variable in ["GO_PATH", "CPP_PATH", "ZIG_PATH"] {
            if production.contains(variable) {
                violations.push(format!("{relative}: reads {variable}"));
            }
        }
    }

    assert!(violations.is_empty(), "{violations:#?}");
}
