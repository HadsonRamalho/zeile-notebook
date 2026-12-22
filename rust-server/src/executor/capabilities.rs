use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::Instant;
use utoipa::ToSchema;

use super::rust_search_path;
use super::toolchain::{cpp_compiler, go_compiler, locate, locate_in, zig_compiler};
use crate::file::{RunLimits, SANDBOX_TOOLS_PATH, probe_sandbox, wasmtime_path};

const PROBE_LIMITS: RunLimits = RunLimits {
    cpu_secs: 2,
    mem_kb: 512 * 1024,
    wall_ms: 5_000,
};

const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a report with something missing is kept before checking again.
const RETRY_AFTER: Duration = Duration::from_secs(60);

const LOGGED_REASON_CHARS: usize = 300;

/// `program` as resolved by `toolchain`, which returns the bare name when it
/// finds nothing.
fn installed(program: &str) -> bool {
    Path::new(program).is_absolute() && Path::new(program).is_file()
}

async fn sandbox_works(tools_path: &str, limits: RunLimits) -> bool {
    let Err(reason) = probe_sandbox(tools_path, limits).await else {
        return true;
    };

    let reason: String = reason.trim().chars().take(LOGGED_REASON_CHARS).collect();
    tracing::warn!("sandbox unavailable, server languages are disabled: {reason}");

    false
}

async fn stdout_of(program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();

    match tokio::time::timeout(VERSION_TIMEOUT, output).await {
        Ok(Ok(output)) => String::from_utf8_lossy(&output.stdout).to_string(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LanguageCapability {
    pub language: String,
    pub available: bool,
    pub missing: Vec<String>,
}

impl LanguageCapability {
    fn new(language: &str, checks: &[(&str, bool)]) -> Self {
        let missing: Vec<String> = checks
            .iter()
            .filter(|(_, ok)| !ok)
            .map(|(name, _)| name.to_string())
            .collect();

        LanguageCapability {
            language: language.to_string(),
            available: missing.is_empty(),
            missing,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesReport {
    pub sandbox: bool,
    pub languages: Vec<LanguageCapability>,
}

impl CapabilitiesReport {
    fn complete(&self) -> bool {
        self.sandbox && self.languages.iter().all(|l| l.available)
    }
}

async fn detect() -> CapabilitiesReport {
    let zig = zig_compiler();
    let (sandbox, rust_targets, zig_version) = tokio::join!(
        sandbox_works(SANDBOX_TOOLS_PATH, PROBE_LIMITS),
        stdout_of("rustup", &["target", "list", "--installed"]),
        stdout_of(&zig, &["version"]),
    );

    // The project is created outside the sandbox and compiled inside it.
    let cargo =
        installed(&locate("cargo")) && installed(&locate_in("cargo", rust_search_path().as_ref()));

    let languages = vec![
        LanguageCapability::new(
            "rust",
            &[
                ("bwrap", sandbox),
                ("cargo", cargo),
                ("rustup", installed(&locate("rustup"))),
                (
                    "wasm32-wasip1 target",
                    rust_targets.contains("wasm32-wasip1"),
                ),
                ("wasmtime", Path::new(&wasmtime_path()).is_file()),
            ],
        ),
        LanguageCapability::new(
            "go",
            &[("bwrap", sandbox), ("go", installed(&go_compiler()))],
        ),
        LanguageCapability::new(
            "cpp",
            &[
                ("bwrap", sandbox),
                ("clang++ or g++", installed(&cpp_compiler())),
            ],
        ),
        LanguageCapability::new(
            "zig",
            &[
                ("bwrap", sandbox),
                ("zig 0.15.x", zig_version.trim().starts_with("0.15")),
            ],
        ),
    ];

    CapabilitiesReport { sandbox, languages }
}

struct CapabilityCache {
    last: Mutex<Option<(Instant, CapabilitiesReport)>>,
    retry_after: Duration,
}

impl CapabilityCache {
    const fn new(retry_after: Duration) -> Self {
        Self {
            last: Mutex::const_new(None),
            retry_after,
        }
    }

    /// The lock is held during `detect`, so there is one detection at a time and
    /// whoever waited reuses its result. It runs in its own task: a client that
    /// disconnects cannot cancel it and make the next request start over.
    async fn get<F>(
        &'static self,
        detect: impl FnOnce() -> F + Send + 'static,
    ) -> CapabilitiesReport
    where
        F: Future<Output = CapabilitiesReport> + Send,
    {
        let detection = tokio::spawn(async move {
            let mut last = self.last.lock().await;

            if let Some((at, report)) = last.as_ref()
                && (report.complete() || at.elapsed() < self.retry_after)
            {
                return report.clone();
            }

            let report = detect().await;
            *last = Some((Instant::now(), report.clone()));
            report
        });

        detection
            .await
            .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
    }
}

static CAPABILITIES: CapabilityCache = CapabilityCache::new(RETRY_AFTER);

pub async fn capabilities_report() -> CapabilitiesReport {
    CAPABILITIES.get(detect).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_language_with_every_check_passing_reports_no_missing_pieces() {
        let cap = LanguageCapability::new("go", &[("bwrap", true), ("go", true)]);

        assert!(cap.available);
        assert!(cap.missing.is_empty());
    }

    #[test]
    fn a_language_missing_a_check_names_it_and_reports_unavailable() {
        let cap = LanguageCapability::new("go", &[("bwrap", true), ("go", false)]);

        assert!(!cap.available);
        assert_eq!(cap.missing, vec!["go".to_string()]);
    }

    #[tokio::test]
    async fn detect_always_reports_the_four_execution_languages() {
        let report = detect().await;

        let names: Vec<&str> = report
            .languages
            .iter()
            .map(|l| l.language.as_str())
            .collect();

        assert_eq!(names, vec!["rust", "go", "cpp", "zig"]);
    }

    fn report(available: bool) -> CapabilitiesReport {
        CapabilitiesReport {
            sandbox: available,
            languages: vec![LanguageCapability::new("go", &[("bwrap", available)])],
        }
    }

    fn cache(retry_after: Duration) -> &'static CapabilityCache {
        Box::leak(Box::new(CapabilityCache::new(retry_after)))
    }

    async fn counted(
        cache: &'static CapabilityCache,
        runs: &Arc<AtomicUsize>,
        available: bool,
    ) -> CapabilitiesReport {
        let runs = runs.clone();

        cache
            .get(move || async move {
                runs.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(100)).await;
                report(available)
            })
            .await
    }

    #[tokio::test]
    async fn simultaneous_requests_share_one_detection() {
        let cache = cache(RETRY_AFTER);
        let runs = Arc::new(AtomicUsize::new(0));

        let reports =
            futures::future::join_all((0..20).map(|_| counted(cache, &runs, false))).await;

        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(reports.iter().all(|r| !r.sandbox));
    }

    #[tokio::test]
    async fn an_abandoned_request_does_not_restart_the_detection() {
        let cache = cache(RETRY_AFTER);
        let runs = Arc::new(AtomicUsize::new(0));

        let abandoned =
            tokio::time::timeout(Duration::from_millis(20), counted(cache, &runs, false)).await;
        assert!(abandoned.is_err());

        counted(cache, &runs, false).await;
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn only_an_unavailable_report_is_checked_again() {
        let cache = cache(Duration::ZERO);
        let runs = Arc::new(AtomicUsize::new(0));

        assert!(!counted(cache, &runs, false).await.sandbox);
        assert!(counted(cache, &runs, true).await.sandbox);
        assert!(counted(cache, &runs, false).await.sandbox);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[cfg(target_os = "linux")]
    mod with_programs {
        use super::*;
        use std::path::PathBuf;

        const CHILD_EXPECTS: &str = "ZEILE_TEST_CAPABILITIES_CHILD";
        const CHILD_RAN: &str = "capabilities child ran";

        struct TempDir(PathBuf);

        impl TempDir {
            fn new() -> Self {
                let dir = std::env::temp_dir().join(format!("zeile_cap_{}", uuid::Uuid::new_v4()));
                std::fs::create_dir_all(&dir).expect("directory");
                Self(dir)
            }

            /// Written by another process: a descriptor open for writing here
            /// could leak into a concurrent test and make the script "busy".
            fn script(&self, name: &str, body: &str) -> String {
                let path = self.0.join(name).to_string_lossy().to_string();
                let status = std::process::Command::new("sh")
                    .args(["-c", r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#, "sh"])
                    .args([&format!("#!/bin/sh\n{body}\n"), &path])
                    .status()
                    .expect("sh");
                assert!(status.success());
                path
            }

            /// Sandbox tools path where this directory comes first.
            fn tools_path(&self) -> String {
                format!("{}:{SANDBOX_TOOLS_PATH}", self.0.display())
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                std::fs::remove_dir_all(&self.0).ok();
            }
        }

        #[tokio::test]
        async fn a_sandbox_that_fails_is_unavailable_and_says_why() {
            if !crate::test_toolchain::ready(&[crate::test_toolchain::Tool::Prlimit]) {
                return;
            }

            let dir = TempDir::new();
            dir.script("bwrap", "echo 'bwrap: not permitted' >&2; exit 1");

            assert!(!sandbox_works(&dir.tools_path(), PROBE_LIMITS).await);

            let reason = probe_sandbox(&dir.tools_path(), PROBE_LIMITS).await;
            assert_eq!(reason, Err("bwrap: not permitted\n".to_string()));
        }

        #[tokio::test]
        async fn a_sandbox_that_hangs_is_unavailable_within_the_limit() {
            if !crate::test_toolchain::ready(&[crate::test_toolchain::Tool::Prlimit]) {
                return;
            }

            let dir = TempDir::new();
            dir.script("bwrap", "sleep 60");
            let limits = RunLimits {
                wall_ms: 500,
                ..PROBE_LIMITS
            };

            let started = Instant::now();
            assert!(!sandbox_works(&dir.tools_path(), limits).await);
            assert!(started.elapsed() >= Duration::from_millis(500));
            assert!(started.elapsed() < Duration::from_secs(10));
        }

        #[tokio::test]
        async fn a_working_sandbox_is_available() {
            if !crate::test_toolchain::ready(crate::test_toolchain::SANDBOX) {
                return;
            }

            let probe = probe_sandbox(SANDBOX_TOOLS_PATH, PROBE_LIMITS).await;
            assert_eq!(probe, Ok(()));
        }

        #[tokio::test]
        async fn child_checks_the_configured_programs() {
            let Ok(expected) = std::env::var(CHILD_EXPECTS) else {
                return;
            };

            let report = detect().await;

            for (language, piece) in [
                ("rust", "wasmtime"),
                ("go", "go"),
                ("cpp", "clang++ or g++"),
                ("zig", "zig 0.15.x"),
            ] {
                let capability = report.languages.iter().find(|l| l.language == language);
                let missing = &capability.expect("language").missing;
                let found = !missing.iter().any(|m| m == piece);

                assert_eq!(
                    found,
                    expected == "found",
                    "{piece} in {language}: {missing:?}"
                );
            }
            println!("{CHILD_RAN}");
        }

        /// Runs in processes of its own because the variables belong to the process.
        #[test]
        fn the_configured_programs_are_the_ones_checked() {
            let dir = TempDir::new();
            let present = dir.script("custom-tool", "echo 0.15.2");
            let absent = dir.0.join("absent-tool").to_string_lossy().to_string();

            // Present under the default names, so only the variables decide.
            for name in ["go", "clang++", "g++", "zig", "wasmtime"] {
                dir.script(name, "echo 0.15.2");
            }
            let server_path = std::env::var("PATH").unwrap_or_default();

            for (program, expected) in [(&present, "found"), (&absent, "missing")] {
                let output = std::process::Command::new(std::env::current_exe().expect("binary"))
                    .args([
                        "--exact",
                        "executor::capabilities::tests::with_programs::child_checks_the_configured_programs",
                        "--nocapture",
                    ])
                    .env("PATH", format!("{}:{server_path}", dir.0.display()))
                    .env("GO_PATH", program)
                    .env("CPP_PATH", program)
                    .env("ZIG_PATH", program)
                    .env("WASMTIME_PATH", program)
                    .env(CHILD_EXPECTS, expected)
                    .output()
                    .expect("child test");

                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(
                    output.status.success() && text.contains(CHILD_RAN),
                    "{expected}: {text}"
                );
            }
        }

        #[tokio::test]
        async fn every_language_is_available_where_the_tools_are_installed() {
            use crate::test_toolchain::{CPP, GO, RUST, ZIG, ready};

            if ![RUST, GO, CPP, ZIG].into_iter().all(ready) {
                return;
            }

            let report = detect().await;
            assert!(report.complete(), "{report:?}");
        }
    }
}
