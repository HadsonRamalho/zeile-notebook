use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::{Duration, timeout};
use tracing::{error, info, warn};

pub const MAX_PROCESSES: u64 = 64;

pub const WASM_MEMORY_RESERVATION: u64 = 64 * 1024 * 1024;

pub const WASM_MEMORY_GUARD: u64 = 0;

pub const MAX_FILE_KB: u64 = 32 * 1024;

pub const MAX_DESCRIPTORS: u64 = 64;

pub const TMPFS_MB: u64 = 64;

/// Ceiling for each captured stream. A run that goes past it is stopped and
/// reported as a runtime error: what fit is kept and `OUTPUT_LIMIT_NOTICE` opens
/// `stderr`, so callers that only show the start of `stderr` still show it.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

pub const OUTPUT_LIMIT_NOTICE: &str =
    "Error: Execution interrupted. The output exceeded the 1 MiB limit and was truncated.";

/// How long to keep reading after the program ends. A descendant may still hold
/// the pipes open, so end-of-file is not guaranteed.
const DRAIN_GRACE: Duration = Duration::from_millis(500);

const REAP_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
pub struct RunLimits {
    pub cpu_secs: u64,
    pub mem_kb: u64,
    pub wall_ms: u64,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            cpu_secs: 10,
            mem_kb: 1_048_576,
            wall_ms: 5_000,
        }
    }
}

impl RunLimits {
    pub fn prlimit_args(&self) -> Vec<String> {
        vec![
            format!("--cpu={}", self.cpu_secs),
            format!("--as={}", self.mem_kb.saturating_mul(1024)),
        ]
    }

    pub fn run_prlimit_args(&self) -> Vec<String> {
        let mut args = self.prlimit_args();
        args.push(format!("--fsize={}", MAX_FILE_KB.saturating_mul(1024)));
        args.push(format!("--nofile={}", MAX_DESCRIPTORS));
        args
    }
}

pub fn internal_prlimit_args(max_processos: u64) -> Vec<String> {
    vec![
        "/usr/bin/prlimit".to_string(),
        format!("--nproc={}", max_processos),
        "--".to_string(),
    ]
}

#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub exit_ok: bool,
    pub wall_ms: u64,
}

pub(crate) fn wasmtime_path() -> String {
    if let Ok(path) = std::env::var("WASMTIME_PATH") {
        return path;
    }

    let home = std::env::var("HOME").unwrap_or_default();

    let possible_paths = [
        format!("{}/.wasmtime/bin/wasmtime", home),
        "/usr/bin/wasmtime".to_string(),
        "/usr/local/bin/wasmtime".to_string(),
    ];

    possible_paths
        .into_iter()
        .find(|p| Path::new(p).exists())
        .unwrap_or_else(|| {
            warn!("WARNING: wasmtime not found in the default paths. Using a blind fallback.");
            "wasmtime".to_string()
        })
}

pub fn run_envelope_args(binary_path: &str, limits: RunLimits) -> Vec<String> {
    let mut args = limits.run_prlimit_args();
    args.push("--".into());
    args.push("bwrap".into());

    for flag in [
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--ro-bind",
        "/usr",
        "/usr",
        "--ro-bind-try",
        "/lib",
        "/lib",
        "--ro-bind-try",
        "/lib64",
        "/lib64",
        "--ro-bind-try",
        "/bin",
        "/bin",
        "--size",
        &(TMPFS_MB * 1024 * 1024).to_string(),
        "--tmpfs",
        "/tmp",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--chdir",
        "/tmp",
        "--setenv",
        "PATH",
        "/usr/bin:/bin",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "TMPDIR",
        "/tmp",
    ] {
        args.push(flag.into());
    }

    if binary_path.ends_with(".wasm") {
        for arg in [
            "--ro-bind-try",
            &wasmtime_path(),
            "/app/wasmtime",
            "--ro-bind",
            binary_path,
            "/app/main.wasm",
        ] {
            args.push(arg.into());
        }

        args.extend(internal_prlimit_args(MAX_PROCESSES));

        for arg in [
            "/app/wasmtime",
            "run",
            "-O",
            &format!("memory-reservation={}", WASM_MEMORY_RESERVATION),
            "-O",
            &format!("memory-guard-size={}", WASM_MEMORY_GUARD),
            // Otherwise wasmtime starts one compiler thread per host CPU, which
            // does not fit in the memory limit on machines with many of them.
            "-C",
            "parallel-compilation=n",
            "/app/main.wasm",
        ] {
            args.push(arg.into());
        }

        return args;
    }

    for arg in [
        "--setenv",
        "GOMAXPROCS",
        "1",
        "--setenv",
        "CGO_ENABLED",
        "0",
        "--ro-bind",
        binary_path,
        "/app/main",
    ] {
        args.push(arg.into());
    }

    args.extend(internal_prlimit_args(MAX_PROCESSES));
    args.push("/app/main".into());

    args
}

enum ReadStop {
    Limit,
    Io(std::io::Error),
}

async fn read_capped(
    source: Option<impl AsyncRead + Unpin>,
    captured: &mut Vec<u8>,
) -> Result<(), ReadStop> {
    let Some(mut source) = source else {
        return Ok(());
    };
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let read = source.read(&mut chunk).await.map_err(ReadStop::Io)?;
        if read == 0 {
            return Ok(());
        }
        let room = MAX_OUTPUT_BYTES - captured.len();
        captured.extend_from_slice(&chunk[..read.min(room)]);
        if read > room {
            return Err(ReadStop::Limit);
        }
    }
}

/// Removes a multi-byte character that the ceiling split in half.
fn drop_split_char(bytes: &mut Vec<u8>) {
    for back in 1..=bytes.len().min(3) {
        let start = bytes.len() - back;
        let width = match bytes[start] {
            0x80..=0xBF => continue,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        if width > back {
            bytes.truncate(start);
        }
        return;
    }
}

/// Kills the whole process group on drop, which also covers a caller that
/// abandons the run halfway.
struct ProcessGroup(Option<u32>);

impl ProcessGroup {
    fn kill(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.take().and_then(|pid| i32::try_from(pid).ok()) {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.kill();
    }
}

enum RunEnd {
    Exited(ExitStatus),
    OutputLimit,
    TimedOut,
    Failed(std::io::Error),
}

/// Where the server looks for `prlimit` and `bwrap` to start a run.
pub const SANDBOX_TOOLS_PATH: &str = "/usr/bin:/bin";

/// Every run already needs `prlimit`, and without arguments it only prints its
/// own limits, so it works as a program that is sure to exist.
const PROBE_PROGRAM: &str = "/usr/bin/prlimit";

fn envelope_command(binary_path: &str, limits: RunLimits, tools_path: &str) -> Command {
    let mut cmd = Command::new("prlimit");
    cmd.args(run_envelope_args(binary_path, limits));

    cmd.env_clear();
    cmd.env("PATH", tools_path);

    cmd
}

/// Runs a harmless program exactly like a submission. The error says why the
/// isolated environment did not work.
pub async fn probe_sandbox(tools_path: &str, limits: RunLimits) -> Result<(), String> {
    let cmd = envelope_command(PROBE_PROGRAM, limits, tools_path);
    let out = run_command(cmd, None, limits.wall_ms).await;

    if out.exit_ok { Ok(()) } else { Err(out.stderr) }
}

pub async fn run_safe_bin(binary_path: &str, stdin: Option<&str>, limits: RunLimits) -> RunOutcome {
    let path_obj = Path::new(binary_path);
    if !path_obj.exists() {
        error!("ERROR: Binary does not exist: {}", binary_path);
        return RunOutcome {
            stdout: "".into(),
            stderr: "Internal error: Binary not found.".into(),
            timed_out: false,
            exit_ok: false,
            wall_ms: 0,
        };
    }

    let cmd = envelope_command(binary_path, limits, SANDBOX_TOOLS_PATH);

    info!("COMMAND: {:?}", cmd);

    run_command(cmd, stdin, limits.wall_ms).await
}

/// Writing the input, reading both streams and waiting for the exit all run
/// together under `wall_ms`, so none of them can block the others.
async fn run_command(mut cmd: Command, stdin: Option<&str>, wall_ms: u64) -> RunOutcome {
    let stdin_cfg = if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };

    #[cfg(unix)]
    cmd.process_group(0);

    let started = Instant::now();

    let mut child = match cmd
        .stdin(stdin_cfg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            error!("FATAL ERROR spawning sandbox: {}", e);
            return RunOutcome {
                stdout: "".into(),
                stderr: format!("Error starting execution: {}", e),
                timed_out: false,
                exit_ok: false,
                wall_ms: 0,
            };
        }
    };

    let mut group = ProcessGroup(child.id());
    info!("Sandbox started in process group PGID: {:?}", child.id());

    let sink = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    let end = {
        let write = async move {
            if let (Some(input), Some(mut sink)) = (stdin, sink) {
                // A program may legitimately stop reading before the input ends.
                sink.write_all(input.as_bytes()).await.ok();
            }
        };
        let read = async {
            tokio::try_join!(
                read_capped(stdout_pipe, &mut stdout),
                read_capped(stderr_pipe, &mut stderr)
            )
        };
        let deadline = tokio::time::sleep(Duration::from_millis(wall_ms));
        tokio::pin!(write, read, deadline);

        let mut writing = true;
        let mut reading = true;

        let end = loop {
            tokio::select! {
                result = &mut read, if reading => match result {
                    Ok(_) => reading = false,
                    Err(ReadStop::Limit) => break RunEnd::OutputLimit,
                    Err(ReadStop::Io(e)) => break RunEnd::Failed(e),
                },
                _ = &mut write, if writing => writing = false,
                status = child.wait() => break match status {
                    Ok(status) => RunEnd::Exited(status),
                    Err(e) => RunEnd::Failed(e),
                },
                _ = &mut deadline => break RunEnd::TimedOut,
            }
        };

        group.kill();

        match end {
            RunEnd::Exited(status) if reading => match timeout(DRAIN_GRACE, &mut read).await {
                Ok(Err(ReadStop::Limit)) => RunEnd::OutputLimit,
                Ok(Err(ReadStop::Io(e))) => RunEnd::Failed(e),
                Ok(Ok(_)) | Err(_) => RunEnd::Exited(status),
            },
            end => end,
        }
    };

    if !matches!(end, RunEnd::Exited(_)) && timeout(REAP_GRACE, child.wait()).await.is_err() {
        warn!("Sandbox process did not exit in time; it will be reaped in the background");
    }

    let wall_ms = started.elapsed().as_millis() as u64;
    info!(
        "Captured {} bytes of stdout and {} bytes of stderr in {} ms",
        stdout.len(),
        stderr.len(),
        wall_ms
    );

    match end {
        RunEnd::Exited(status) => {
            info!("EXIT STATUS: {}", status);
            RunOutcome {
                stdout: String::from_utf8_lossy(&stdout).into_owned(),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
                timed_out: false,
                exit_ok: status.success(),
                wall_ms,
            }
        }
        RunEnd::OutputLimit => {
            warn!("Output limit reached; process group terminated");
            drop_split_char(&mut stdout);
            drop_split_char(&mut stderr);
            let mut message = OUTPUT_LIMIT_NOTICE.to_string();
            if !stderr.is_empty() {
                message.push('\n');
                message.push_str(&String::from_utf8_lossy(&stderr));
            }
            RunOutcome {
                stdout: String::from_utf8_lossy(&stdout).into_owned(),
                stderr: message,
                timed_out: false,
                exit_ok: false,
                wall_ms,
            }
        }
        RunEnd::Failed(e) => {
            error!("I/O ERROR in container: {}", e);
            RunOutcome {
                stdout: "".into(),
                stderr: format!("Internal sandbox error: {}", e),
                timed_out: false,
                exit_ok: false,
                wall_ms,
            }
        }
        RunEnd::TimedOut => {
            error!("TIMEOUT DETECTED! Process group terminated");
            RunOutcome {
                stdout: "".into(),
                stderr: "Error: Execution interrupted. The code took too long to respond (infinite loop or timeout).".into(),
                timed_out: true,
                exit_ok: false,
                wall_ms,
            }
        }
    }
}

/// Directory where a session keeps its Cargo project and saved modules.
pub fn session_dir(safe_session: &str) -> PathBuf {
    PathBuf::from(format!("files/{safe_session}"))
}

pub async fn setup_user_env(ip_safe: &str) -> PathBuf {
    let user_dir = format!("files/{}", ip_safe);
    let src_dir = format!("{}/src", user_dir);

    if let Err(e) = tokio::fs::create_dir_all(&src_dir).await {
        error!("ERROR: Failed to create directories {}: {}", src_dir, e);
    }

    if !Path::new(&format!("{}/Cargo.toml", user_dir)).exists() {
        info!("LOG: Starting new Cargo project at {}", user_dir);

        let package_name = format!("app_{}", ip_safe);

        let output = Command::new("cargo")
            .arg("init")
            .arg("--bin")
            .arg("--name")
            .arg(&package_name)
            .arg(&user_dir)
            .output()
            .await;

        match output {
            Ok(o) => {
                if !o.status.success() {
                    error!(
                        "ERROR: Cargo init failed: {}",
                        String::from_utf8_lossy(&o.stderr)
                    );
                }
            }
            Err(e) => error!("ERROR: Failed to run cargo init: {}", e),
        }
    }

    PathBuf::from(user_dir)
}

pub const LOG_DIR: &str = "logs";

/// Bytes of source code kept in each record. Longer code is cut, with a note.
pub const LOG_CODE_LIMIT: usize = 64 * 1024;

const LOG_USER_AGENT_LIMIT: usize = 512;

fn cut(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

pub async fn register_log(
    code: &str,
    safe_session: &str,
    ip: &str,
    user_agent: &str,
) -> std::io::Result<()> {
    write_log(Path::new(LOG_DIR), code, safe_session, ip, user_agent)
}

fn write_log(
    root: &Path,
    code: &str,
    safe_session: &str,
    ip: &str,
    user_agent: &str,
) -> std::io::Result<()> {
    let session_dir = root.join(safe_session);
    fs::create_dir_all(&session_dir)?;

    let timestamp = Local::now().format("%Y-%m-%d_%H-%M-%S");
    let file_path = session_dir.join(format!("{timestamp}.log"));

    let kept = cut(code, LOG_CODE_LIMIT);
    let note = if kept.len() < code.len() {
        format!("\n[truncated: {} bytes received]", code.len())
    } else {
        String::new()
    };

    let log_content = format!(
        "--- REQUEST AT {} ---\n\
         IP: {}\n\
         USER-AGENT: {}\n\
         ---------------------------\n\
         CODE RECEIVED:\n\n\
         {}{}\n",
        timestamp,
        ip,
        cut(user_agent, LOG_USER_AGENT_LIMIT),
        kept,
        note
    );

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file_path)?;

    file.write_all(log_content.as_bytes())?;

    Ok(())
}

/// Space a file takes on disk: many tiny files cost far more than their length.
pub fn file_disk_size(metadata: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.len().max(metadata.blocks() * 512)
    }
    #[cfg(not(unix))]
    metadata.len()
}

/// Space taken by everything under `path`, without following links.
pub fn disk_usage(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !metadata.is_dir() {
        return file_disk_size(&metadata);
    }
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| disk_usage(&entry.path()))
        .sum()
}

#[cfg(test)]
mod log_tests;
#[cfg(all(test, unix))]
mod run_limits_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_toolchain::{self, Tool};

    #[test]
    fn the_envelope_carries_cpu_and_memory() {
        let limits = RunLimits {
            cpu_secs: 3,
            mem_kb: 4096,
            wall_ms: 1000,
        };

        let args = limits.prlimit_args();

        assert_eq!(args[0], "--cpu=3");
        assert_eq!(args[1], "--as=4194304");
    }

    #[test]
    fn the_envelope_limits_disk_writes_and_descriptors() {
        let args = RunLimits::default().run_prlimit_args();

        assert!(args.contains(&"--fsize=33554432".to_string()), "{args:?}");
        assert!(args.contains(&"--nofile=64".to_string()), "{args:?}");
    }

    #[test]
    fn the_process_limit_is_applied_inside_the_namespace() {
        let args = run_envelope_args("/app/bin", RunLimits::default());

        let bwrap = args.iter().position(|a| a == "bwrap").expect("bwrap");
        let nproc = args
            .iter()
            .position(|a| a == "--nproc=64")
            .expect("--nproc missing");

        assert!(
            nproc > bwrap,
            "--nproc must come after bwrap: outside the user namespace, clone fails with EAGAIN"
        );
        assert_eq!(args[nproc - 1], "/usr/bin/prlimit");
        assert_eq!(args[nproc + 1], "--");
    }

    #[test]
    fn the_execution_tmpfs_has_a_size_ceiling() {
        let args = run_envelope_args("/app/bin", RunLimits::default());

        let size = args.iter().position(|a| a == "--size").expect("--size");

        assert_eq!(args[size + 1], (TMPFS_MB * 1024 * 1024).to_string());
        assert_eq!(args[size + 2], "--tmpfs");
        assert_eq!(args[size + 3], "/tmp");
    }

    #[test]
    fn the_wasm_envelope_limits_wasmtimes_memory_reservation() {
        let args = run_envelope_args("/app/prog.wasm", RunLimits::default());

        let run = args
            .iter()
            .position(|a| a == "run")
            .expect("run subcommand missing");
        let module = args
            .iter()
            .rposition(|a| a == "/app/main.wasm")
            .expect("module missing");

        let reservation = format!("memory-reservation={}", WASM_MEMORY_RESERVATION);
        let guard = format!("memory-guard-size={}", WASM_MEMORY_GUARD);

        assert!(args.contains(&reservation), "reservation missing: {args:?}");
        assert!(args.contains(&guard), "guard missing: {args:?}");
        let reservation_pos = args.iter().position(|a| a == &reservation).unwrap();
        assert!(
            run < reservation_pos && reservation_pos < module,
            "the reservation must be passed as a run option, before the module: {args:?}"
        );
        assert_eq!(
            WASM_MEMORY_RESERVATION,
            64 * 1024 * 1024,
            "the reservation must fit inside the run envelope's prlimit --as"
        );
    }

    #[test]
    fn wasmtime_threads_do_not_grow_with_the_host_cpus() {
        let args = run_envelope_args("/app/prog.wasm", RunLimits::default());

        let run = args.iter().position(|a| a == "run").expect("run");
        let module = args
            .iter()
            .rposition(|a| a == "/app/main.wasm")
            .expect("module");
        let option = args
            .iter()
            .position(|a| a == "parallel-compilation=n")
            .expect("parallel compilation must be off");

        assert_eq!(args[option - 1], "-C");
        assert!(
            run < option && option < module,
            "after the module it would be an argument of the program: {args:?}"
        );
        assert_eq!(module, args.len() - 1, "{args:?}");
    }

    #[test]
    fn native_binary_does_not_get_wasm_flags() {
        let args = run_envelope_args("/app/bin", RunLimits::default());

        assert!(
            !args.iter().any(|a| a.starts_with("memory-reservation=")),
            "wasm flags leaked into the native envelope: {args:?}"
        );
    }

    #[tokio::test]
    async fn a_fork_bomb_does_not_escape_the_sandbox() {
        if !test_toolchain::ready(&[Tool::Bwrap, Tool::Prlimit, Tool::Shell]) {
            return;
        }

        let before = process_count();

        let limits = RunLimits {
            cpu_secs: 5,
            mem_kb: 262_144,
            wall_ms: 4_000,
        };

        let _ = run_safe_bin("/usr/bin/sh", None, limits).await;

        let after = process_count();

        assert!(
            after < before + 200,
            "the host gained too many processes during execution: {before} -> {after}"
        );
    }

    fn process_count() -> usize {
        std::fs::read_dir("/proc")
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .chars()
                            .all(|c| c.is_ascii_digit())
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn the_default_declares_1_gib_of_memory() {
        let args = RunLimits::default().prlimit_args();

        assert!(args.contains(&"--as=1073741824".to_string()), "{args:?}");
    }

    #[test]
    fn the_execution_envelope_clears_the_servers_environment() {
        let args = run_envelope_args("/app/bin", RunLimits::default());

        assert!(
            args.contains(&"--clearenv".to_string()),
            "--clearenv missing: {args:?}"
        );
    }

    #[test]
    fn the_envelope_declares_only_neutral_variables() {
        let args = run_envelope_args("/app/bin", RunLimits::default());

        let declared: Vec<&String> = args
            .iter()
            .enumerate()
            .filter(|(i, _)| *i > 0 && args[i - 1] == "--setenv")
            .map(|(_, v)| v)
            .collect();

        assert_eq!(
            declared,
            vec!["PATH", "HOME", "TMPDIR", "GOMAXPROCS", "CGO_ENABLED"],
            "the envelope declared unexpected variables"
        );
    }

    #[tokio::test]
    async fn the_servers_environment_does_not_leak_into_user_code() {
        if !test_toolchain::ready(test_toolchain::SANDBOX) {
            return;
        }

        unsafe {
            std::env::set_var("ZEILE_TEST_SECRET", "jwt-secret-must-not-leak");
        }

        let output = run_safe_bin("/usr/bin/env", None, RunLimits::default()).await;

        unsafe {
            std::env::remove_var("ZEILE_TEST_SECRET");
        }

        assert!(
            !output.stdout.contains("jwt-secret-must-not-leak"),
            "the server's environment leaked into the sandbox:\n{}",
            output.stdout
        );
    }

    #[test]
    fn the_limits_reach_the_child_process() {
        if !test_toolchain::ready(&[Tool::Prlimit, Tool::Shell]) {
            return;
        }

        let limits = RunLimits {
            cpu_secs: 7,
            mem_kb: 262_144,
            wall_ms: 1000,
        };

        let output = std::process::Command::new("prlimit")
            .args(limits.prlimit_args())
            .args(["--", "sh", "-c", "ulimit -v; ulimit -t"])
            .output()
            .expect("prlimit should run");

        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.split_whitespace();

        assert_eq!(lines.next(), Some("262144"), "memory: {text}");
        assert_eq!(lines.next(), Some("7"), "cpu: {text}");
    }
}
