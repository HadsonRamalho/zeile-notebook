//! Single gate for tests that need an external tool: without the tool they are
//! skipped on a developer machine and fail wherever `ZEILE_REQUIRE_TOOLCHAINS`
//! is set, so CI can never report a skipped test as a pass.

use std::process::Command;

pub(crate) const REQUIRE_VAR: &str = "ZEILE_REQUIRE_TOOLCHAINS";
pub(crate) const DATABASE_VAR: &str = "TEST_MIGRATION_DATABASE_URL";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    Bwrap,
    Prlimit,
    Shell,
    Cargo,
    WasmTarget,
    Wasmtime,
    Go,
    Clang,
    Zig,
}

pub(crate) const SANDBOX: &[Tool] = &[Tool::Bwrap, Tool::Prlimit];
pub(crate) const RUST_BUILD: &[Tool] = &[Tool::Bwrap, Tool::Prlimit, Tool::Cargo, Tool::WasmTarget];
pub(crate) const RUST: &[Tool] = &[
    Tool::Bwrap,
    Tool::Prlimit,
    Tool::Cargo,
    Tool::WasmTarget,
    Tool::Wasmtime,
];
pub(crate) const GO: &[Tool] = &[Tool::Bwrap, Tool::Prlimit, Tool::Go];
pub(crate) const CPP: &[Tool] = &[Tool::Bwrap, Tool::Prlimit, Tool::Clang];
pub(crate) const ZIG: &[Tool] = &[Tool::Bwrap, Tool::Prlimit, Tool::Zig];

impl Tool {
    fn present(self) -> bool {
        match self {
            Tool::Bwrap => on_path("bwrap"),
            Tool::Prlimit => on_path("prlimit"),
            Tool::Shell => on_path("sh"),
            Tool::Cargo => on_path("cargo"),
            Tool::WasmTarget => stdout_of("rustup", &["target", "list", "--installed"])
                .is_some_and(|targets| targets.contains("wasm32-wasip1")),
            Tool::Wasmtime => on_path(&crate::file::wasmtime_path()),
            Tool::Go => on_path(&compiler("GO_PATH", "go")),
            Tool::Clang => on_path(&cpp_compiler()),
            Tool::Zig => stdout_of(&compiler("ZIG_PATH", "zig"), &["version"])
                .is_some_and(|version| version.trim().starts_with("0.15")),
        }
    }
}

fn compiler(var: &str, default: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| default.to_string())
}

pub(crate) fn cpp_compiler() -> String {
    compiler("CPP_PATH", "clang++")
}

fn on_path(binary: &str) -> bool {
    Command::new("sh")
        .args(["-c", "command -v \"$1\"", "sh", binary])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn stdout_of(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

fn required_by(value: Option<&str>) -> bool {
    !matches!(
        value.map(str::trim),
        None | Some("" | "0" | "false" | "off" | "no")
    )
}

fn decide(missing: &str, required: bool) -> Result<bool, String> {
    if missing.is_empty() {
        return Ok(true);
    }

    if required {
        return Err(format!(
            "{REQUIRE_VAR} is set but this is missing: {missing}"
        ));
    }

    Ok(false)
}

fn check(missing: &str) -> bool {
    let required = required_by(std::env::var(REQUIRE_VAR).ok().as_deref());

    let ready = decide(missing, required).unwrap_or_else(|message| panic!("{message}"));

    if !ready {
        eprintln!("{missing} missing; test skipped");
    }

    ready
}

/// Returns whether the test can run. The caller returns early on `false`.
pub(crate) fn ready(tools: &[Tool]) -> bool {
    let missing: Vec<String> = tools
        .iter()
        .filter(|tool| !tool.present())
        .map(|tool| format!("{tool:?}"))
        .collect();

    check(&missing.join(", "))
}

pub(crate) fn database_url() -> Option<String> {
    let url = std::env::var(DATABASE_VAR)
        .ok()
        .filter(|url| !url.trim().is_empty());

    check(if url.is_some() { "" } else { DATABASE_VAR }).then_some(url)?
}

#[test]
fn a_missing_tool_only_skips_when_toolchains_are_optional() {
    assert_eq!(decide("Go", false), Ok(false));

    let error = decide("Go", true).expect_err("a missing tool must fail when required");
    assert!(error.contains("Go"), "{error}");
}

#[test]
fn a_present_tool_never_skips() {
    assert_eq!(decide("", false), Ok(true));
    assert_eq!(decide("", true), Ok(true));
}

#[test]
fn the_variable_only_requires_toolchains_when_it_is_on() {
    for off in [None, Some(""), Some("0"), Some("false"), Some(" off ")] {
        assert!(!required_by(off), "{off:?}");
    }

    for on in [Some("1"), Some("true")] {
        assert!(required_by(on), "{on:?}");
    }
}

#[test]
fn every_execution_language_is_available_when_toolchains_are_required() {
    for language in [RUST, GO, CPP, ZIG] {
        ready(language);
    }
}
