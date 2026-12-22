use super::*;

const HELLO_GO: &str =
    "package main\n\nimport \"fmt\"\n\nfunc main() { fmt.Println(\"hello block\") }\n";

const HELLO_CPP: &str = r#"#include <algorithm>
#include <iostream>
#include <string>
#include <vector>

int main() {
    std::vector<std::string> words{"block", "hello"};
    std::sort(words.rbegin(), words.rend());
    std::cout << words[0] << " " << words[1] << std::endl;
}
"#;

const HELLO_ZIG: &str = "const std = @import(\"std\");\npub fn main() void { const o = std.fs.File.stdout(); _ = o.write(\"hello block\\n\") catch {}; }\n";

const TEMPLATE_RECURSION: &str = "template<int N> struct S { static constexpr int v = S<N + 1>::v; };\nint main() { return S<0>::v; }\n";

fn ready(tools: &[&str]) -> bool {
    crate::executor::isolation_test::ready(tools)
}

/// The language tests target the Zig version of the server image.
fn ready_for_zig_hello() -> bool {
    let supported = std::process::Command::new("zig")
        .arg("version")
        .output()
        .is_ok_and(|o| o.stdout.starts_with(b"0.15"));

    if !supported {
        assert!(
            !crate::executor::isolation_test::toolchains_required(),
            "zig 0.15.x is required"
        );
        eprintln!("zig 0.15.x missing; test skipped");
    }

    supported && ready(&["zig"])
}

async fn run(language: &NativeLanguage, code: &str) -> CodeResponse {
    let session = sanitize_session(&format!("test_block_{}", Uuid::new_v4()));
    execute_native_block(language, code, &session).await
}

fn assert_rejected(response: &CodeResponse, status: ExecStatus, code: &str) {
    assert_eq!(response.status, status, "{}", response.stderr);
    assert_eq!(
        response.error_code.as_deref(),
        Some(code),
        "{}",
        response.stderr
    );
    assert!(response.stdout.is_empty());
}

fn assert_hello(response: &CodeResponse) {
    assert_eq!(response.status, ExecStatus::Ok, "{}", response.stderr);
    assert_eq!(response.error_code, None);
    assert_eq!(response.stdout, "hello block\n");
}

#[tokio::test]
async fn a_go_block_compiles_and_runs() {
    if ready(&["go"]) {
        assert_hello(&run(&GO, HELLO_GO).await);
    }
}

#[tokio::test]
async fn a_cpp_block_with_common_headers_compiles_and_runs() {
    if ready(&["clang++"]) {
        assert_hello(&run(&CPP, HELLO_CPP).await);
    }
}

#[tokio::test]
async fn a_zig_block_compiles_and_runs() {
    if ready_for_zig_hello() {
        assert_hello(&run(&ZIG, HELLO_ZIG).await);
    }
}

/// `std.debug.print` exists in every recent Zig, so this covers the isolated
/// environment even when the installed version is not the one of the image.
#[tokio::test]
async fn any_zig_version_compiles_and_runs_in_the_isolated_environment() {
    if !ready(&["zig"]) {
        return;
    }

    let code = "const std = @import(\"std\");\npub fn main() void { std.debug.print(\"hello block\\n\", .{}); }\n";
    let response = run(&ZIG, code).await;

    assert_eq!(response.status, ExecStatus::Ok, "{}", response.stderr);
    assert_eq!(response.stderr, "hello block\n");
}

#[tokio::test]
async fn a_cpp_include_directive_with_spaces_is_accepted() {
    if !ready(&["clang++"]) {
        return;
    }

    let code = "#  include <iostream>\n# include <string>\nint main() { std::cout << \"hello block\\n\"; }\n";

    assert_hello(&run(&CPP, code).await);
}

#[tokio::test]
async fn a_program_that_fails_keeps_the_runtime_error_code() {
    if !ready(&["clang++"]) {
        return;
    }

    let response = run(&CPP, "int main() { return 3; }\n").await;

    assert_rejected(&response, ExecStatus::RuntimeError, "RUNTIME_ERROR");
}

#[tokio::test]
async fn a_syntax_error_keeps_the_compile_error_code_and_the_diagnostics() {
    for (language, tool, code, expected) in [
        (
            &GO,
            "go",
            "package main\n\nfunc main() { missing() }\n",
            "Erro de Compilação Go:\n",
        ),
        (
            &CPP,
            "clang++",
            "int main() { missing(); }\n",
            "Erro de Compilação C++:\n",
        ),
        (
            &ZIG,
            "zig",
            "pub fn main() void { missing(); }\n",
            "Erro de Compilação Zig:\n",
        ),
    ] {
        if !ready(&[tool]) {
            continue;
        }

        let response = run(language, code).await;

        assert_rejected(&response, ExecStatus::CompileError, "COMPILE_ERROR");
        assert!(response.stderr.starts_with(expected), "{}", response.stderr);
        assert!(response.stderr.contains("missing"), "{}", response.stderr);
    }
}

#[tokio::test]
async fn forbidden_code_keeps_the_security_code() {
    for (language, code) in [
        (&GO, "package main\nimport \"os/exec\"\nfunc main() {}\n"),
        (&CPP, "int main() { system(\"id\"); }\n"),
        (
            &ZIG,
            "const std = @import(\"std\");\npub fn main() void { std.posix.exit(0); }\n",
        ),
    ] {
        let response = run(language, code).await;

        assert_rejected(&response, ExecStatus::SecurityRejected, "SECURITY_REJECTED");
    }
}

#[tokio::test]
async fn a_call_built_by_a_macro_is_rejected() {
    if !ready(&["clang++"]) {
        return;
    }

    for code in [
        "#include <iostream>\n#define RUN system\nint main() { return RUN(\"true\"); }\n",
        "#include <iostream>\n#define CAT(a, b) a##b\nint main() { return CAT(sys, tem)(\"true\"); }\n",
    ] {
        let response = run(&CPP, code).await;

        assert_rejected(&response, ExecStatus::SecurityRejected, "SECURITY_REJECTED");
    }
}

#[tokio::test]
async fn a_source_that_includes_itself_is_still_verified() {
    if !ready(&["clang++"]) {
        return;
    }

    for path in ["main.cpp", "/app/main.cpp"] {
        let code = format!(
            "#ifndef ONCE\n#define ONCE\n#include \"{path}\"\n#include <iostream>\n#define RUN system\nint main() {{ return RUN(\"true\"); }}\n#endif\n"
        );

        let response = run(&CPP, &code).await;

        assert_ne!(response.status, ExecStatus::Ok);
        assert_ne!(response.status, ExecStatus::RuntimeError);
    }
}

#[tokio::test]
async fn a_file_outside_the_workspace_is_not_readable_by_the_compiler() {
    if !ready(&["clang++"]) {
        return;
    }

    let file = std::env::temp_dir().join(format!("zeile_outside_{}.txt", Uuid::new_v4()));
    std::fs::write(&file, "OUTSIDE_MARKER_7319\n").expect("fixture");

    let code = format!(
        "#include \"{}\"\nint main() {{ return 0; }}\n",
        file.display()
    );
    let response = run(&CPP, &code).await;

    std::fs::remove_file(&file).ok();

    assert_rejected(&response, ExecStatus::CompileError, "COMPILE_ERROR");
    assert!(
        !response.stderr.contains("OUTSIDE_MARKER_7319"),
        "{}",
        response.stderr
    );
}

#[tokio::test]
async fn deep_template_recursion_keeps_the_resource_limit_code() {
    if !ready(&["clang++"]) {
        return;
    }

    let response = run(&CPP, TEMPLATE_RECURSION).await;

    assert_rejected(
        &response,
        ExecStatus::SecurityRejected,
        "COMPILATION_RESOURCE_LIMIT",
    );
}

#[tokio::test]
async fn simultaneous_runs_of_one_session_do_not_mix() {
    if !ready(&["clang++"]) {
        return;
    }

    let session = sanitize_session(&format!("test_block_{}", Uuid::new_v4()));
    let source = |n: u32| format!("#include <iostream>\nint main() {{ std::cout << {n}; }}\n");
    let (first, second) = (source(1), source(2));

    let (a, b) = tokio::join!(
        execute_native_block(&CPP, &first, &session),
        execute_native_block(&CPP, &second, &session)
    );

    assert_eq!((a.stdout.as_str(), b.stdout.as_str()), ("1", "2"));
}

#[test]
fn every_compile_failure_keeps_its_status_and_error_code() {
    let cases = [
        (
            CompileFailure::SecurityRejected("motivo".into()),
            ExecStatus::SecurityRejected,
            "SECURITY_REJECTED",
        ),
        (
            CompileFailure::Diagnostics {
                language: "C++",
                diagnostics: "detalhe".into(),
            },
            ExecStatus::CompileError,
            "COMPILE_ERROR",
        ),
        (
            CompileFailure::ResourceLimit {
                language: "C++",
                diagnostics: String::new(),
            },
            ExecStatus::SecurityRejected,
            "COMPILATION_RESOURCE_LIMIT",
        ),
        (
            CompileFailure::Timeout { limit_secs: 12 },
            ExecStatus::SecurityRejected,
            "COMPILATION_TIMEOUT",
        ),
        (
            CompileFailure::Invocation {
                program: "clang++".into(),
                detail: "x".into(),
            },
            ExecStatus::Internal,
            "COMPILER_INVOCATION_FAILED",
        ),
        (
            CompileFailure::Workspace("x".into()),
            ExecStatus::Internal,
            "FILE_WRITE_FAILED",
        ),
    ];

    for (failed, status, code) in cases {
        assert_rejected(&compile_failure_response("C++", failed), status, code);
    }
}
