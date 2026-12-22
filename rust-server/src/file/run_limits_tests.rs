use super::{RunLimits, RunOutcome, run_safe_bin};
use crate::test_toolchain;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

const MIB: usize = 1024 * 1024;

fn limits(wall_ms: u64) -> RunLimits {
    RunLimits {
        wall_ms,
        ..RunLimits::default()
    }
}

struct TempPath(PathBuf);

impl TempPath {
    fn new(suffix: &str) -> Self {
        Self(std::env::temp_dir().join(format!("zeile-{}{suffix}", uuid::Uuid::new_v4())))
    }

    fn as_str(&self) -> &str {
        self.0.to_str().expect("temporary path should be UTF-8")
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

/// Runs a shell script as the sandboxed program. The outer timeout turns a run
/// that never returns into a failure instead of a hung suite.
async fn run_script(body: &str, stdin: Option<&str>, limits: RunLimits) -> RunOutcome {
    let script = TempPath::new(".sh");
    std::fs::write(&script.0, format!("#!/bin/sh\n{body}\n")).expect("write script");
    std::fs::set_permissions(&script.0, std::fs::Permissions::from_mode(0o755))
        .expect("mark script as executable");

    tokio::time::timeout(
        Duration::from_millis(limits.wall_ms) + Duration::from_secs(5),
        run_safe_bin(script.as_str(), stdin, limits),
    )
    .await
    .expect("the run must return within its time limit")
}

#[tokio::test]
async fn a_regular_program_keeps_its_streams_and_exit_status() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let ok = run_script(
        "read line; echo \"got $line\"; echo note >&2",
        Some("7\n"),
        limits(5_000),
    )
    .await;
    assert_eq!(ok.stdout, "got 7\n");
    assert_eq!(ok.stderr, "note\n");
    assert!(ok.exit_ok && !ok.timed_out);

    let failed = run_script("echo partial; exit 3", None, limits(5_000)).await;
    assert_eq!(failed.stdout, "partial\n");
    assert_eq!(failed.stderr, "");
    assert!(!failed.exit_ok && !failed.timed_out);
}

#[tokio::test]
async fn endless_output_stops_at_the_limit_with_a_notice() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    for redirect in ["", ">&2"] {
        let out = run_script(
            &format!("while :; do echo 0123456789012345678901234567890123456789 {redirect}; done"),
            None,
            limits(10_000),
        )
        .await;

        assert!(!out.timed_out, "the limit must act before the timeout");
        assert!(!out.exit_ok);
        assert!(out.stdout.len() <= MIB, "stdout: {}", out.stdout.len());
        assert!(
            out.stderr.len() <= MIB + 200,
            "stderr: {}",
            out.stderr.len()
        );
        assert!(out.stdout.len() + out.stderr.len() >= MIB);
        assert!(
            out.stderr
                .starts_with("Error: Execution interrupted. The output exceeded"),
            "{}",
            &out.stderr[..out.stderr.len().min(200)]
        );
    }
}

#[tokio::test]
async fn output_exactly_at_the_limit_is_not_truncated() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let out = run_script(
        "head -c 1048576 /dev/zero | tr '\\0' a; head -c 1048576 /dev/zero | tr '\\0' b >&2",
        None,
        limits(10_000),
    )
    .await;

    assert!(out.exit_ok);
    assert_eq!(out.stdout.len(), MIB);
    assert_eq!(out.stderr.len(), MIB);
    assert!(out.stderr.bytes().all(|b| b == b'b'));
}

#[tokio::test]
async fn one_byte_past_the_limit_is_truncated() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let out = run_script(
        "head -c 1048577 /dev/zero | tr '\\0' a",
        None,
        limits(10_000),
    )
    .await;

    assert_eq!(out.stdout.len(), MIB);
    assert!(!out.exit_ok && !out.timed_out);
}

#[tokio::test]
async fn unread_input_respects_the_time_limit() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let input = "x".repeat(200_000);
    let out = run_script("sleep 60", Some(&input), limits(1_000)).await;

    assert!(out.timed_out);
    assert!(!out.exit_ok);
    assert!((1_000..4_000).contains(&out.wall_ms), "{}", out.wall_ms);
}

#[tokio::test]
async fn large_input_is_read_whole_and_echoed_back() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    for size in [200_000, 900_000] {
        let input: String = (0..size)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect();
        let out = run_script("cat", Some(&input), limits(10_000)).await;

        assert!(out.exit_ok, "{}", out.stderr);
        assert!(out.stdout == input, "the echo of {size} bytes differs");
    }
}

#[tokio::test]
async fn closing_the_input_early_is_not_an_error() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let input = "y".repeat(200_000);
    let out = run_script(
        "exec 0<&-; sleep 0.3; echo done",
        Some(&input),
        limits(5_000),
    )
    .await;

    assert_eq!(out.stdout, "done\n");
    assert!(out.exit_ok && !out.timed_out);
}

#[tokio::test]
async fn a_background_descendant_does_not_hold_the_run() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let out = run_script("sleep 60 & echo done", None, limits(10_000)).await;

    assert_eq!(out.stdout, "done\n");
    assert!(out.exit_ok && !out.timed_out);
    assert!(out.wall_ms < 5_000, "{}", out.wall_ms);
}

#[tokio::test]
async fn the_execution_slot_returns_after_a_program_ignores_its_input() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let holder = {
        let permit = slots.clone().acquire_owned().await.expect("first slot");
        tokio::spawn(async move {
            let _permit = permit;
            let input = "z".repeat(200_000);
            run_script("sleep 60", Some(&input), limits(500)).await
        })
    };

    let _permit = tokio::time::timeout(Duration::from_secs(4), slots.acquire())
        .await
        .expect("the slot must be released")
        .expect("open semaphore");
    assert!(holder.await.expect("first run").timed_out);

    let next = run_script("echo next", None, limits(5_000)).await;
    assert_eq!(next.stdout, "next\n");
}

#[tokio::test]
async fn truncated_multi_byte_output_stays_valid_text() {
    if !test_toolchain::ready(test_toolchain::SANDBOX) {
        return;
    }

    let out = run_script(
        "printf a; while :; do printf 'ééééééééééééééééé'; done",
        None,
        limits(10_000),
    )
    .await;

    assert_eq!(out.stdout.len(), MIB - 1);
    assert!(!out.stdout.contains('\u{FFFD}'));
    assert!(out.stdout.ends_with('é'));
}

mod without_the_sandbox {
    use super::super::{OUTPUT_LIMIT_NOTICE, drop_split_char, run_command};
    use super::{MIB, TempPath};
    use std::time::{Duration, Instant};
    use tokio::process::Command;

    fn shell(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        cmd
    }

    fn is_running(pid: &str) -> bool {
        // The state follows the parenthesised name; a zombie is already dead.
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| !rest.trim_start().starts_with('Z'))
        })
    }

    async fn assert_all_gone(pids: &TempPath) {
        let pids = std::fs::read_to_string(&pids.0).expect("pid list");
        assert_eq!(pids.lines().count(), 2, "{pids}");
        let deadline = Instant::now() + Duration::from_secs(3);
        while pids.lines().any(is_running) {
            assert!(Instant::now() < deadline, "process still running: {pids}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn two_sleepers(pids: &TempPath) -> Command {
        shell(&format!(
            "sleep 60 & printf '%s\\n%s\\n' $$ $! > {}; wait",
            pids.as_str()
        ))
    }

    #[tokio::test]
    async fn the_output_limit_applies() {
        let out = run_command(shell("while :; do echo 0123456789; done"), None, 10_000).await;

        assert_eq!(out.stdout.len(), MIB);
        assert_eq!(out.stderr, OUTPUT_LIMIT_NOTICE);
        assert!(!out.exit_ok && !out.timed_out);
    }

    #[tokio::test]
    async fn input_and_output_larger_than_the_pipe_do_not_block_each_other() {
        let input = "w".repeat(900_000);
        let out = run_command(shell("cat"), Some(&input), 10_000).await;

        assert!(out.exit_ok);
        assert!(out.stdout == input);
    }

    #[tokio::test]
    async fn a_descendant_in_another_session_does_not_hold_the_run() {
        let out = run_command(shell("setsid sleep 5 & echo done"), None, 20_000).await;

        assert_eq!(out.stdout, "done\n");
        assert!(out.exit_ok);
        assert!(out.wall_ms < 4_000, "{}", out.wall_ms);
    }

    #[tokio::test]
    async fn the_group_ends_on_timeout() {
        let pids = TempPath::new(".pids");
        let input = "v".repeat(200_000);
        let out = run_command(two_sleepers(&pids), Some(&input), 1_000).await;

        assert!(out.timed_out);
        assert_all_gone(&pids).await;
    }

    #[tokio::test]
    async fn the_group_ends_when_the_caller_gives_up() {
        let pids = TempPath::new(".pids");
        let run = run_command(two_sleepers(&pids), None, 60_000);

        assert!(
            tokio::time::timeout(Duration::from_secs(1), run)
                .await
                .is_err()
        );
        assert_all_gone(&pids).await;
    }

    #[test]
    fn only_a_split_character_is_dropped() {
        for (bytes, expected) in [
            (&b"abc"[..], &b"abc"[..]),
            ("aé".as_bytes(), "aé".as_bytes()),
            (b"a\xC3", b"a"),
            (b"a\xE2\x82", b"a"),
            (b"a\xF0\x9F\x98", b"a"),
            ("a😀".as_bytes(), "a😀".as_bytes()),
            (b"", b""),
            (b"\x80\x80\x80\x80", b"\x80\x80\x80\x80"),
        ] {
            let mut captured = bytes.to_vec();
            drop_split_char(&mut captured);
            assert_eq!(captured, expected);
        }
    }
}
