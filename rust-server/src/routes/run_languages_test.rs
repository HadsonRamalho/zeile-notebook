//! End-to-end behavior of the execution routes: what a user sees when a block
//! runs, does not compile, crashes, never ends, or is refused by the filter.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::routes::test_support::Owner;
use crate::test_toolchain::{self, Tool};

struct Language {
    route: &'static str,
    tools: &'static [Tool],
    hello: &'static str,
    invalid: &'static str,
    crash: &'static str,
    endless: &'static str,
    refused: &'static str,
}

const RUST: Language = Language {
    route: "/api/run",
    tools: test_toolchain::RUST,
    hello: "fn main() { println!(\"hello from the block\"); }",
    invalid: "fn main() { not_declared(); }",
    crash: "fn main() { panic!(\"boom\"); }",
    endless: "fn main() { loop { std::hint::black_box(0); } }",
    refused: "fn main() { unsafe {} }",
};

const GO: Language = Language {
    route: "/api/run/go",
    tools: test_toolchain::GO,
    hello: "package main\n\nimport \"fmt\"\n\nfunc main() { fmt.Println(\"hello from the block\") }\n",
    invalid: "package main\n\nfunc main() { notDeclared() }\n",
    crash: "package main\n\nfunc main() { panic(\"boom\") }\n",
    endless: "package main\n\nfunc main() { for {} }\n",
    refused: "package main\n\nimport \"os\"\n\nfunc main() { os.Exit(0) }\n",
};

const CPP: Language = Language {
    route: "/api/run/cpp",
    tools: test_toolchain::CPP,
    hello: "#include <iostream>\nint main() { std::cout << \"hello from the block\" << std::endl; }\n",
    invalid: "int main() { not_declared(); }\n",
    crash: "int main() { return 3; }\n",
    endless: "int main() { volatile int i = 0; while (true) { i = i + 1; } }\n",
    refused: "#include <unistd.h>\nint main() { return 0; }\n",
};

const ZIG: Language = Language {
    route: "/api/run/zig",
    tools: test_toolchain::ZIG,
    hello: "const std = @import(\"std\");\npub fn main() void { _ = std.fs.File.stdout().write(\"hello from the block\\n\") catch {}; }\n",
    invalid: "pub fn main() void { notDeclared(); }\n",
    crash: "pub fn main() !void { return error.Boom; }\n",
    endless: "pub fn main() void { var i: u32 = 0; const p: *volatile u32 = &i; while (true) { p.* +%= 1; } }\n",
    refused: "const std = @import(\"std\");\npub fn main() void { std.posix.exit(0); }\n",
};

async fn run(owner: &Owner, route: &str, code: &str) -> Value {
    let (status, body) = owner
        .request(
            "POST",
            route,
            json!({ "code": code, "notebookId": owner.notebook_id }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{route}: {body}");
    body
}

async fn behaves_like_a_language(language: Language) {
    if !test_toolchain::ready(language.tools) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let hello = run(&owner, language.route, language.hello).await;
    assert_eq!(hello["status"], "ok", "{hello}");
    assert_eq!(hello["errorCode"], Value::Null, "{hello}");
    assert_eq!(hello["stdout"], "hello from the block\n", "{hello}");

    for (code, status, error_code) in [
        (language.invalid, "compile_error", "COMPILE_ERROR"),
        (language.crash, "runtime_error", "RUNTIME_ERROR"),
        (language.endless, "timeout", "TIMEOUT"),
        (language.refused, "security_rejected", "SECURITY_REJECTED"),
    ] {
        let body = run(&owner, language.route, code).await;

        assert_eq!(body["status"], status, "{code}\n{body}");
        assert_eq!(body["errorCode"], error_code, "{code}\n{body}");
    }

    let invalid = run(&owner, language.route, language.invalid).await;
    let message = invalid["stderr"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    assert!(
        message.replace('_', "").contains("notdeclared"),
        "the compiler message must reach the user: {invalid}"
    );

    let again = run(&owner, language.route, language.hello).await;
    assert_eq!(
        again["stdout"], "hello from the block\n",
        "a failed run must not affect the next one: {again}"
    );
}

#[tokio::test]
async fn rust_blocks_run_and_report_each_outcome() {
    behaves_like_a_language(RUST).await;
}

#[tokio::test]
async fn go_blocks_run_and_report_each_outcome() {
    behaves_like_a_language(GO).await;
}

#[tokio::test]
async fn cpp_blocks_run_and_report_each_outcome() {
    behaves_like_a_language(CPP).await;
}

#[tokio::test]
async fn zig_blocks_run_and_report_each_outcome() {
    behaves_like_a_language(ZIG).await;
}

/// The code a new block starts with must run as it is.
async fn initial_code_runs(key: &str, language: Language, stdout: &str) {
    if !test_toolchain::ready(language.tools) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let initial_code: Value =
        serde_json::from_str(include_str!("../../../contracts/initial-code.json")).expect("json");
    let code = initial_code[key].as_str().expect("initial code");
    let body = run(&owner, language.route, code).await;

    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["stdout"], stdout, "{body}");
}

#[tokio::test]
async fn the_initial_rust_code_runs() {
    initial_code_runs("rust", RUST, "Olá mundo!\n").await;
}

#[tokio::test]
async fn the_initial_go_code_runs() {
    initial_code_runs("go", GO, "Hello, Go!\n").await;
}

#[tokio::test]
async fn the_initial_cpp_code_runs() {
    initial_code_runs("cpp", CPP, "Olá!\n").await;
}

#[tokio::test]
async fn the_initial_zig_code_runs() {
    initial_code_runs("zig", ZIG, "Hello, Zig!\n").await;
}

#[tokio::test]
async fn a_saved_rust_module_is_available_to_the_next_block() {
    if !test_toolchain::ready(test_toolchain::RUST) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let module = "//#[mod=greeting]\npub fn text() -> &'static str { \"from the module\" }\n";
    let saved = run(&owner, "/api/run", module).await;
    assert_eq!(saved["status"], "ok", "{saved}");

    let main = "mod greeting;\nfn main() { println!(\"{}\", greeting::text()); }";
    let body = run(&owner, "/api/run", main).await;
    assert_eq!(body["stdout"], "from the module\n", "{body}");

    let missing = run(&owner, "/api/run", "mod absent;\nfn main() {}").await;
    assert_eq!(missing["errorCode"], "MODULE_NOT_FOUND", "{missing}");
}

#[tokio::test]
async fn cpp_templates_past_the_depth_limit_report_the_resource_limit() {
    if !test_toolchain::ready(test_toolchain::CPP) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let code = "template <int N> struct Next { static const int value = Next<N + 1>::value; };\n\
                int main() { return Next<0>::value; }\n";
    let body = run(&owner, "/api/run/cpp", code).await;

    assert_eq!(body["status"], "security_rejected", "{body}");
    assert_eq!(body["errorCode"], "COMPILATION_RESOURCE_LIMIT", "{body}");
}

#[tokio::test]
async fn a_user_cannot_run_blocks_of_someone_elses_notebook() {
    let (Some(owner), Some(other)) = (Owner::create().await, Owner::create().await) else {
        return;
    };

    for language in [RUST, GO, CPP, ZIG] {
        let (_, body) = other
            .request(
                "POST",
                language.route,
                json!({ "code": language.hello, "notebookId": owner.notebook_id }),
            )
            .await;

        assert_eq!(body["errorCode"], "PERMISSION_DENIED", "{body}");
    }
}
