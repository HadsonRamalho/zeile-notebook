use std::path::{Path, PathBuf};

/// Compiler named by `variable`, or `default` when it is absent or empty.
pub fn configured(variable: &str, default: &str) -> String {
    std::env::var(variable)
        .ok()
        .filter(|path| !path.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Resolves a compiler with the server's `PATH`. The sandbox only knows
/// `/usr/bin:/bin`, so a bare name installed elsewhere would not be found there.
pub fn locate(program: &str) -> String {
    locate_in(
        program,
        std::env::var_os("PATH").unwrap_or_default().as_os_str(),
    )
}

pub fn locate_in(program: &str, search_path: &std::ffi::OsStr) -> String {
    if Path::new(program).components().count() > 1 {
        return std::path::absolute(program)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| program.to_string());
    }

    std::env::split_paths(search_path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_absolute() && candidate.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| program.to_string())
}

/// Go and Zig find their standard library relative to the real binary, so
/// symlinks are followed. C++ must not use this: `clang++` picks the language
/// from the name it was invoked with.
pub fn locate_real(program: &str) -> String {
    let located = locate(program);

    std::fs::canonicalize(&located)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or(located)
}

pub fn go_compiler() -> String {
    locate_real(&configured("GO_PATH", "go"))
}

pub fn cpp_compiler() -> String {
    locate(&configured("CPP_PATH", "clang++"))
}

pub fn zig_compiler() -> String {
    locate_real(&configured("ZIG_PATH", "zig"))
}

/// `GOROOT` of a Go binary living outside `/usr`, which the sandbox already mounts.
pub fn go_root(go: &str) -> Option<String> {
    if go.starts_with("/usr/") {
        return None;
    }

    let bin: PathBuf = Path::new(go).parent()?.to_path_buf();
    let root = bin.parent()?;

    (bin.file_name()? == "bin" && root.join("src/runtime").is_dir())
        .then(|| root.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_name_is_resolved_with_the_given_path() {
        let dir = std::env::temp_dir().join(format!("zeile_locate_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("directory");
        let compiler = dir.join("some-compiler");
        std::fs::write(&compiler, "").expect("file");

        let found = locate_in("some-compiler", dir.as_os_str());
        let missing = locate_in("other-compiler", dir.as_os_str());

        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(found, compiler.to_string_lossy());
        assert_eq!(missing, "other-compiler");
    }

    #[test]
    fn an_absolute_path_is_kept() {
        assert_eq!(locate("/usr/local/zig/zig"), "/usr/local/zig/zig");
    }

    #[test]
    fn go_under_usr_needs_no_extra_mount() {
        assert_eq!(go_root("/usr/local/go/bin/go"), None);
    }
}
