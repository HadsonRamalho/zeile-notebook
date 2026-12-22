use serde::Serialize;
use std::path::{Path, PathBuf};
use tracing::info;
use utoipa::ToSchema;

use crate::executor::failure::CompileFailure;
use crate::executor::sandbox::{CompileSandbox, CompilerOutput};
use crate::executor::toolchain::{go_root, locate, locate_real};
use crate::executor::workspace::{CompiledProgram, Workspace};
use crate::file::{RunLimits, RunOutcome, run_safe_bin, setup_user_env};
use crate::sec::ast::rust::verify_rust_ast;
use crate::sec::{
    diff_new_lines, header_baseline_source, verify_code, verify_cpp_code, verify_cpp_preprocessed,
    verify_go_code, verify_zig_code,
};

pub mod capabilities;
pub mod failure;
#[cfg(test)]
pub(crate) mod isolation_test;
pub mod sandbox;
pub mod toolchain;
pub mod workspace;

/// C++ templates and constant evaluation make compile time trivially
/// attacker-controlled, so its budget is much shorter than the default.
pub const CPP_COMPILE_LIMITS: RunLimits = RunLimits {
    cpu_secs: 10,
    mem_kb: 2 * 1024 * 1024,
    wall_ms: 12_000,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecVerdict {
    Ok,
    CompileError,
    RuntimeError,
    Timeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecStatus {
    Ok,
    CompileError,
    RuntimeError,
    Timeout,
    SecurityRejected,
    Unauthenticated,
    PermissionDenied,
    InvalidRequest,
    ServerBusy,
    ToolchainUnavailable,
    Internal,
}

impl From<ExecVerdict> for ExecStatus {
    fn from(verdict: ExecVerdict) -> Self {
        match verdict {
            ExecVerdict::Ok => ExecStatus::Ok,
            ExecVerdict::CompileError => ExecStatus::CompileError,
            ExecVerdict::RuntimeError => ExecStatus::RuntimeError,
            ExecVerdict::Timeout => ExecStatus::Timeout,
        }
    }
}

impl ExecStatus {
    pub fn default_error_code(&self) -> Option<&'static str> {
        match self {
            ExecStatus::Ok => None,
            ExecStatus::CompileError => Some("COMPILE_ERROR"),
            ExecStatus::RuntimeError => Some("RUNTIME_ERROR"),
            ExecStatus::Timeout => Some("TIMEOUT"),
            ExecStatus::SecurityRejected => Some("SECURITY_REJECTED"),
            ExecStatus::Unauthenticated => Some("NOT_AUTHENTICATED"),
            ExecStatus::PermissionDenied => Some("PERMISSION_DENIED"),
            ExecStatus::InvalidRequest => Some("INVALID_REQUEST"),
            ExecStatus::ServerBusy => Some("SERVER_SHUTTING_DOWN"),
            ExecStatus::ToolchainUnavailable => Some("UNSUPPORTED_PLATFORM"),
            ExecStatus::Internal => Some("INTERNAL_ERROR"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub verdict: ExecVerdict,
    pub wall_ms: u64,
}

impl ExecResult {
    fn compile_error(message: String) -> Self {
        ExecResult {
            stdout: String::new(),
            stderr: message,
            verdict: ExecVerdict::CompileError,
            wall_ms: 0,
        }
    }

    fn from_run(out: RunOutcome) -> Self {
        let verdict = if out.timed_out {
            ExecVerdict::Timeout
        } else if out.exit_ok {
            ExecVerdict::Ok
        } else {
            ExecVerdict::RuntimeError
        };
        ExecResult {
            stdout: out.stdout,
            stderr: out.stderr,
            verdict,
            wall_ms: out.wall_ms,
        }
    }
}

pub fn sanitize_session(session: &str) -> String {
    session.replace(|c: char| !c.is_alphanumeric(), "_")
}

pub async fn compile_code(
    language: &str,
    code: &str,
    session: &str,
) -> Result<CompiledProgram, CompileFailure> {
    let safe_session = sanitize_session(session);
    match language {
        "rust" => compile_rust(code, &safe_session).await,
        "go" => compile_go(code, &safe_session).await,
        "cpp" => compile_cpp(code, &safe_session).await,
        "zig" => compile_zig(code, &safe_session).await,
        other => Err(CompileFailure::UnsupportedLanguage(other.to_string())),
    }
}

pub async fn run_compiled(bin_path: &str, stdin: Option<&str>, limits: RunLimits) -> ExecResult {
    ExecResult::from_run(run_safe_bin(bin_path, stdin, limits).await)
}

pub async fn execute_code(
    language: &str,
    code: &str,
    stdin: Option<&str>,
    session: &str,
    limits: RunLimits,
) -> ExecResult {
    match compile_code(language, code, session).await {
        Ok(bin_path) => run_compiled(&bin_path, stdin, limits).await,
        Err(failure) => ExecResult::compile_error(failure.to_string()),
    }
}

pub fn project_absolute_path(project_path: &Path) -> String {
    let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    std::fs::canonicalize(project_path)
        .unwrap_or_else(|_| current_dir.join(project_path))
        .to_string_lossy()
        .to_string()
}

pub fn sandbox_rust(abs_project_path: String) -> CompileSandbox {
    let home_dir = std::env::var("HOME").unwrap_or_else(|_| "/root".to_string());
    let rustup_dir =
        std::env::var("RUSTUP_HOME").unwrap_or_else(|_| format!("{}/.rustup", home_dir));
    let cargo_dir = std::env::var("CARGO_HOME").unwrap_or_else(|_| format!("{}/.cargo", home_dir));

    CompileSandbox::new(abs_project_path)
        .with_toolchain(rustup_dir.clone())
        .with_toolchain(cargo_dir.clone())
        .with_env("HOME", home_dir)
        .with_env("PATH", format!("{}/bin:/usr/bin:/bin", cargo_dir))
        .with_env("RUSTUP_HOME", rustup_dir)
        .with_env("CARGO_HOME", cargo_dir)
}

async fn compile_rust(code: &str, safe_session: &str) -> Result<CompiledProgram, CompileFailure> {
    compile_rust_with_warnings(code, safe_session)
        .await
        .map(|(path, _)| CompiledProgram::in_session(path))
}

pub async fn compile_rust_with_warnings(
    code: &str,
    safe_session: &str,
) -> Result<(String, String), CompileFailure> {
    verify_code(code).map_err(CompileFailure::SecurityRejected)?;
    verify_rust_ast(code).map_err(CompileFailure::SecurityRejected)?;

    let project_path = setup_user_env(safe_session).await;
    let src_path = project_path.join("src");
    let file_path = src_path.join("main.rs");

    let safe_code = format!("#![forbid(unsafe_code)]\n{}", code);
    tokio::fs::write(&file_path, &safe_code)
        .await
        .map_err(|e| CompileFailure::Workspace(e.to_string()))?;

    let compile_output = sandbox_rust(project_absolute_path(&project_path))
        .run(
            "cargo",
            &[
                "build",
                "--message-format=json",
                "--target=wasm32-wasip1",
                "--offline",
                "-q",
            ],
        )
        .await?;

    let stdout_str = String::from_utf8_lossy(&compile_output.stdout);
    let mut formatted_errors = String::new();
    let mut exe_path: Option<String> = None;

    for line in stdout_str.lines() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(message) = val.get("message")
                && let Some(rendered) = message.get("rendered").and_then(|r| r.as_str())
            {
                formatted_errors.push_str(rendered);
                formatted_errors.push('\n');
            }
            if val.get("reason").and_then(|r| r.as_str()) == Some("compiler-artifact")
                && let Some(executable) = val.get("executable").and_then(|v| v.as_str())
                && let Some(name) = Path::new(executable).file_name()
            {
                let real_path = project_path.join("target/wasm32-wasip1/debug").join(name);
                exe_path = Some(real_path.to_string_lossy().to_string());
            }
        }
    }

    if !compile_output.status.success() {
        let final_stderr = if !formatted_errors.is_empty() {
            formatted_errors
        } else {
            compile_output.diagnostics()
        };
        return Err(CompileFailure::Diagnostics {
            language: "Rust",
            diagnostics: final_stderr,
        });
    }

    let path = exe_path.unwrap_or_else(|| {
        project_path
            .join("target/wasm32-wasip1/debug")
            .join(format!("app_{}.wasm", safe_session))
            .to_string_lossy()
            .to_string()
    });

    info!("Rust submission compiled: {}", path);
    Ok((path, formatted_errors))
}

const CPP_LIMIT_MARKERS: &[&str] = &[
    "exceeded maximum depth",
    "recursive template instantiation",
    "template instantiation depth",
    "nested too deeply",
    "memory exhausted",
    "out of memory",
    "failed due to signal",
    "signal terminated program",
];

const GO_LIMIT_MARKERS: &[&str] = &["signal: killed", "fatal error: runtime: out of memory"];

fn compiler_failure(
    language: &'static str,
    limit_markers: &[&str],
    output: &CompilerOutput,
) -> CompileFailure {
    let diagnostics = output.diagnostics();
    let lowercase = diagnostics.to_lowercase();

    if output.killed_by_signal() || limit_markers.iter().any(|m| lowercase.contains(m)) {
        return CompileFailure::ResourceLimit {
            language,
            diagnostics,
        };
    }

    CompileFailure::Diagnostics {
        language,
        diagnostics,
    }
}

async fn compile_go(code: &str, safe_session: &str) -> Result<CompiledProgram, CompileFailure> {
    verify_go_code(code).map_err(CompileFailure::SecurityRejected)?;

    let bin_name = format!("app_{}", safe_session);
    let workspace = Workspace::create("go", safe_session)?;
    workspace.write("main.go", code).await?;

    let go_path = locate_real(&std::env::var("GO_PATH").unwrap_or_else(|_| "go".to_string()));
    let mut sandbox = CompileSandbox::new(workspace.absolute()?)
        .with_compiler(&go_path)
        .with_shared_cache();

    if let Some(root) = go_root(&go_path) {
        sandbox = sandbox.with_toolchain(root);
    }

    let compile_output = sandbox
        .clone()
        .with_env("GOCACHE", sandbox.cache_path("go-build"))
        .with_env("GOMODCACHE", sandbox.cache_path("go-mod"))
        .with_env("GOPATH", "/app/.go")
        .with_env("CGO_ENABLED", "0")
        .with_env("GOTOOLCHAIN", "local")
        .run(&go_path, &["build", "-o", &bin_name, "main.go"])
        .await?;

    if compile_output.success() {
        return Ok(CompiledProgram::in_workspace(workspace, &bin_name));
    }

    Err(compiler_failure("Go", GO_LIMIT_MARKERS, &compile_output))
}

fn cpp_constexpr_limit(compiler: &str) -> &'static str {
    let is_gcc = Path::new(compiler)
        .file_name()
        .map(|n| n.to_string_lossy())
        .is_some_and(|n| n.contains("g++") && !n.contains("clang"));

    if is_gcc {
        "-fconstexpr-ops-limit=33554432"
    } else {
        "-fconstexpr-steps=1000000"
    }
}

async fn preprocess_cpp(
    sandbox: &CompileSandbox,
    compiler: &str,
    file: &str,
) -> Result<String, CompileFailure> {
    let output = sandbox
        .run(compiler, &["-E", "-P", "-std=c++20", file])
        .await?;

    if !output.success() {
        return Err(compiler_failure("C++", CPP_LIMIT_MARKERS, &output));
    }

    // A partial text cannot be verified.
    if output.stdout_truncated {
        return Err(CompileFailure::ResourceLimit {
            language: "C++",
            diagnostics: "preprocessed source is too large".to_string(),
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

async fn compile_cpp(code: &str, safe_session: &str) -> Result<CompiledProgram, CompileFailure> {
    verify_cpp_code(code).map_err(CompileFailure::SecurityRejected)?;

    let bin_name = format!("app_{}", safe_session);
    let workspace = Workspace::create("cpp", safe_session)?;
    workspace.write("main.cpp", code).await?;

    // Kept apart from the submission: next to it, including `main.cpp` would
    // turn the submitted code itself into part of the baseline.
    let baseline_workspace = Workspace::create("cpp", &format!("{safe_session}_baseline"))?;
    baseline_workspace
        .write("baseline.cpp", &header_baseline_source(code))
        .await?;

    let cpp_path = locate(&std::env::var("CPP_PATH").unwrap_or_else(|_| "clang++".to_string()));
    let sandbox = CompileSandbox::new(workspace.absolute()?)
        .with_compiler(&cpp_path)
        .with_shared_budget(CPP_COMPILE_LIMITS);

    let mut baseline_sandbox = sandbox.clone();
    baseline_sandbox.workdir = baseline_workspace.absolute()?;

    let (full, baseline) = tokio::join!(
        preprocess_cpp(&sandbox, &cpp_path, "main.cpp"),
        preprocess_cpp(&baseline_sandbox, &cpp_path, "baseline.cpp")
    );

    verify_cpp_preprocessed(&diff_new_lines(&full?, &baseline?))
        .map_err(CompileFailure::SecurityRejected)?;

    let compile_output = sandbox
        .run(
            &cpp_path,
            &[
                "-O2",
                "-Wall",
                "-std=c++20",
                "-ftemplate-depth=256",
                cpp_constexpr_limit(&cpp_path),
                "-o",
                &bin_name,
                "main.cpp",
            ],
        )
        .await?;

    if compile_output.success() {
        return Ok(CompiledProgram::in_workspace(workspace, &bin_name));
    }

    Err(compiler_failure("C++", CPP_LIMIT_MARKERS, &compile_output))
}

async fn compile_zig(code: &str, safe_session: &str) -> Result<CompiledProgram, CompileFailure> {
    verify_zig_code(code).map_err(CompileFailure::SecurityRejected)?;

    let bin_name = format!("app_{}", safe_session);
    let workspace = Workspace::create("zig", safe_session)?;
    workspace.write("main.zig", code).await?;

    let zig_path = locate_real(&std::env::var("ZIG_PATH").unwrap_or_else(|_| "zig".to_string()));
    let sandbox = CompileSandbox::new(workspace.absolute()?)
        .with_compiler(&zig_path)
        .with_shared_cache();

    let global_cache = sandbox.cache_path("zig");

    let compile_output = sandbox
        .run(
            &zig_path,
            &[
                "build-exe",
                "-O",
                "ReleaseSmall",
                "--cache-dir",
                "/app/.zig-cache",
                "--global-cache-dir",
                &global_cache,
                "--name",
                &bin_name,
                "main.zig",
            ],
        )
        .await?;

    if compile_output.success() {
        return Ok(CompiledProgram::in_workspace(workspace, &bin_name));
    }

    Err(compiler_failure("Zig", &[], &compile_output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::sandbox::absolute_path;

    const HELLO_GO: &str = r#"package main

import "fmt"

func main() { fmt.Println("hello from the sandbox") }
"#;

    const HELLO_CPP: &str = r#"#include <iostream>
int main() { std::cout << "hello from the sandbox" << std::endl; }
"#;

    const HELLO_ZIG: &str = "const std = @import(\"std\");\npub fn main() void { const o = std.fs.File.stdout(); _ = o.write(\"hello from the sandbox\\n\") catch {}; }\n";

    fn exists(binary: &str) -> bool {
        std::process::Command::new("sh")
            .args(["-c", &format!("command -v {binary}")])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    fn has_sandbox() -> bool {
        exists("bwrap") && exists("prlimit")
    }

    fn zig_version_is_compatible() -> bool {
        let zig_path = std::env::var("ZIG_PATH").unwrap_or_else(|_| "zig".to_string());

        std::process::Command::new(&zig_path)
            .arg("version")
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .starts_with("0.15")
            })
            .unwrap_or(false)
    }

    struct Session(String);

    impl Session {
        fn new(name: &str) -> Self {
            Self(format!("test_{name}"))
        }

        fn dir(&self, language: &str) -> String {
            format!("files/{language}/{}", self.0)
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            for language in ["go", "cpp", "zig"] {
                std::fs::remove_dir_all(self.dir(language)).ok();
            }
        }
    }

    async fn test_envelope(command: &str, args: &[&str]) -> std::process::Output {
        let dir = "files/test_envelope";
        std::fs::create_dir_all(dir).expect("session directory");
        let abs = absolute_path(dir).expect("absolute path");

        CompileSandbox::new(abs)
            .command(command, args)
            .output()
            .await
            .expect("envelope should run")
    }

    #[tokio::test]
    async fn the_compile_envelope_cannot_see_the_host() {
        if !has_sandbox() {
            eprintln!("bwrap/prlimit missing; test skipped");
            return;
        }

        let output = test_envelope("ls", &["/etc"]).await;

        assert!(
            !output.status.success(),
            "host's /etc was visible to the compiler: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[tokio::test]
    async fn the_compile_envelope_only_writes_to_the_session_workspace() {
        if !has_sandbox() {
            eprintln!("bwrap/prlimit missing; test skipped");
            return;
        }

        let inside = test_envelope("touch", &["/app/allowed"]).await;
        assert!(inside.status.success(), "write to /app should work");

        let outside = test_envelope("touch", &["/usr/breach"]).await;
        assert!(!outside.status.success(), "/usr should be read-only");

        std::fs::remove_file("files/test_envelope/allowed").ok();
        std::fs::remove_dir_all("files/test_envelope").ok();
    }

    #[tokio::test]
    async fn go_compiles_inside_the_sandbox_and_the_binary_runs() {
        if !has_sandbox() || !exists("go") {
            eprintln!("go/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("go_hello");
        let bin = compile_code("go", HELLO_GO, &session.0)
            .await
            .expect("go should compile inside the sandbox");

        let result = run_compiled(&bin, None, RunLimits::default()).await;

        assert_eq!(result.verdict, ExecVerdict::Ok, "{result:?}");
        assert!(
            result.stdout.contains("hello from the sandbox"),
            "{result:?}"
        );
    }

    #[test]
    fn the_rust_envelope_carries_prlimit_and_the_toolchain() {
        let sandbox = sandbox_rust("/srv/files/u_1_n_2".to_string());
        let args = sandbox.args();

        assert_eq!(args[0], "--cpu=30", "{args:?}");
        assert!(args.contains(&"bwrap".to_string()), "{args:?}");
        assert_eq!(
            sandbox.toolchain.len(),
            2,
            "rustup and cargo must be included as read binds"
        );
    }

    #[tokio::test]
    async fn rust_still_compiles_with_the_full_envelope() {
        if !has_sandbox() || !exists("cargo") {
            eprintln!("cargo/bwrap missing; test skipped");
            return;
        }

        let target_installed = std::process::Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("wasm32-wasip1"))
            .unwrap_or(false);

        if !target_installed {
            eprintln!("wasm32-wasip1 target missing; test skipped");
            return;
        }

        let session = "rust_hello_test";
        let bin = compile_code(
            "rust",
            "fn main() { println!(\"hello from the sandbox\"); }",
            session,
        )
        .await;

        std::fs::remove_dir_all(format!("files/{session}")).ok();

        assert!(bin.is_ok(), "rust should compile: {bin:?}");
    }

    #[tokio::test]
    async fn cpp_compile_rejects_a_macro_reconstructed_system_call() {
        if !has_sandbox() || !(exists("clang++") || exists("g++")) {
            eprintln!("clang++/g++/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("cpp_macro_bypass");
        let code = "#define RUN system\nint main(){ RUN(\"id\"); return 0; }\n";

        let result = compile_code("cpp", code, &session.0).await;

        assert!(
            result.is_err(),
            "macro-reconstructed system() should be rejected: {result:?}"
        );
    }

    #[tokio::test]
    async fn cpp_compile_rejects_a_line_directive_spoofing_a_header() {
        if !has_sandbox() || !(exists("clang++") || exists("g++")) {
            eprintln!("clang++/g++/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("cpp_line_bypass");
        let code = concat!(
            "#define RUN system\n",
            "#line 1 \"/usr/include/c++/v1/fake_header.h\"\n",
            "static void evil(){ RUN(\"id\"); }\n",
            "#line 20 \"main.cpp\"\n",
            "int main(){ evil(); return 0; }\n",
        );

        let result = compile_code("cpp", code, &session.0).await;

        assert!(
            result.is_err(),
            "a #line directive claiming the call lives in a header must not hide it: {result:?}"
        );
    }

    #[tokio::test]
    async fn cpp_compiles_inside_the_sandbox_and_the_binary_runs() {
        if !has_sandbox() || !(exists("clang++") || exists("g++")) {
            eprintln!("clang++/g++/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("cpp_hello");
        let bin = compile_code("cpp", HELLO_CPP, &session.0)
            .await
            .expect("c++ should compile inside the sandbox");

        let result = run_compiled(&bin, None, RunLimits::default()).await;

        assert_eq!(result.verdict, ExecVerdict::Ok, "{result:?}");
        assert!(
            result.stdout.contains("hello from the sandbox"),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn zig_compiles_inside_the_sandbox_and_the_binary_runs() {
        if !has_sandbox() || !zig_version_is_compatible() {
            eprintln!("zig 0.15.x/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("zig_hello");
        let bin = compile_code("zig", HELLO_ZIG, &session.0)
            .await
            .expect("zig should compile inside the sandbox");

        let result = run_compiled(&bin, None, RunLimits::default()).await;

        assert_eq!(result.verdict, ExecVerdict::Ok, "{result:?}");
        assert!(
            result.stdout.contains("hello from the sandbox"),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn zig_compile_rejects_a_chained_alias_of_std() {
        if !has_sandbox() || !zig_version_is_compatible() {
            eprintln!("zig 0.15.x/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("zig_alias_bypass");
        let code = "const s = std;\nconst p = s.posix;\npub fn main() void { p.exit(0); }\n";

        let result = compile_code("zig", code, &session.0).await;

        assert!(
            result.is_err(),
            "aliasing std itself before reaching a forbidden submodule must not bypass the check: {result:?}"
        );
    }

    #[tokio::test]
    async fn zig_compile_rejects_reflective_field_access() {
        if !has_sandbox() || !zig_version_is_compatible() {
            eprintln!("zig 0.15.x/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("zig_field_bypass");
        let code = "const std = @import(\"std\");\npub fn main() void { @field(std, \"posix\").exit(0); }\n";

        let result = compile_code("zig", code, &session.0).await;

        assert!(result.is_err(), "{result:?}");
    }

    #[tokio::test]
    async fn zig_known_gap_a_function_returning_std_still_bypasses_the_textual_check() {
        if !has_sandbox() || !zig_version_is_compatible() {
            eprintln!("zig 0.15.x/bwrap missing; test skipped");
            return;
        }

        let session = Session::new("zig_function_return_gap");
        let code = concat!(
            "const std = @import(\"std\");\n",
            "fn getStd() type { return std; }\n",
            "pub fn main() void { const p = getStd().posix; p.exit(0); }\n",
        );

        let result = compile_code("zig", code, &session.0).await;

        assert!(
            result.is_ok(),
            "this is the known, documented gap: a function returning the std namespace still compiles, bypassing the purely textual alias resolver: {result:?}"
        );
    }
}
