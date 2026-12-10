//! One-shot shell commands with the same isolation, timeout and redaction as checks.
//!
//! The executor uses this for delegated developer commands and local setup. The
//! child environment is the minimal policy plus the names the caller authorized.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kern_core::Redactor;

use crate::error::VerifyError;
use crate::process::{SpawnRequest, SupervisedProcess, WaitEnd};
use crate::types::{CancelToken, DEFAULT_CANCEL_GRACE};

/// Captured output kept for the agent. The rest is dropped so a noisy command
/// cannot fill memory or the database.
const MAX_CAPTURED_OUTPUT: u64 = 256 * 1024;

static NEXT_RUN: AtomicU64 = AtomicU64::new(0);

pub struct ShellRequest<'a> {
    pub command: &'a str,
    pub cwd: &'a Path,
    pub allowed_env: &'a BTreeMap<String, String>,
    pub host_env: &'a BTreeMap<String, String>,
    pub redactor: &'a Redactor,
    pub timeout: Duration,
    pub sandbox_profile: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutput {
    pub exit_code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
    pub cancelled: bool,
}

/// Runs `command` through `/bin/sh -c` in `cwd` and returns redacted combined output.
///
/// The whole process group is stopped on exit, timeout and cancellation, so a
/// descendant that keeps the pipes open cannot hold the caller past the limit.
pub async fn run_shell(
    request: ShellRequest<'_>,
    cancel: &CancelToken,
) -> Result<ShellOutput, VerifyError> {
    if cancel.is_cancelled() {
        return Ok(ShellOutput {
            exit_code: None,
            output: String::new(),
            timed_out: false,
            cancelled: true,
        });
    }
    let scratch = ScratchDir::new();
    let log_path = scratch.0.join("output.log");
    let mut args = Vec::new();
    let program = if let Some(profile) = request.sandbox_profile {
        if !cfg!(target_os = "macos") {
            return Err(VerifyError::Io(std::io::Error::other(
                "filesystem sandbox requires macOS",
            )));
        }
        args.extend(["-p".to_owned(), profile.to_owned(), "/bin/sh".to_owned()]);
        "/usr/bin/sandbox-exec"
    } else {
        "/bin/sh"
    };
    args.extend(["-c".to_owned(), request.command.to_owned()]);
    let mut process = SupervisedProcess::spawn(SpawnRequest {
        program,
        args: &args,
        cwd: request.cwd,
        env: request.allowed_env,
        host_env: request.host_env,
        redactor: request.redactor,
        log_path: &log_path,
        capture_stdout: false,
        tracker: None,
        sandbox_profile: None,
    })
    .await
    .map_err(VerifyError::Io)?;
    let end = process
        .wait(request.timeout, cancel, DEFAULT_CANCEL_GRACE)
        .await;
    let output = read_capped(&log_path).map_err(VerifyError::Io)?;
    let (exit_code, timed_out, cancelled) = match end {
        WaitEnd::Exited { code } => (code, false, false),
        WaitEnd::TimedOut { .. } => (None, true, false),
        WaitEnd::Cancelled { .. } => (None, false, true),
    };
    Ok(ShellOutput {
        exit_code,
        output,
        timed_out,
        cancelled,
    })
}

/// Private directory for one run. The log inside is already redacted.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!(
            "kern-shell-{}-{}",
            std::process::id(),
            NEXT_RUN.fetch_add(1, Ordering::Relaxed)
        )))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_capped(path: &Path) -> std::io::Result<String> {
    let file = std::fs::File::open(path)?;
    let truncated = file.metadata()?.len() > MAX_CAPTURED_OUTPUT;
    let mut bytes = Vec::new();
    file.take(MAX_CAPTURED_OUTPUT).read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated {
        text.push_str("\n[salida truncada]");
    }
    Ok(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[tokio::test]
    async fn large_output_is_drained_without_blocking_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let output = run_shell(
            ShellRequest {
                command: "i=0; while [ \"$i\" -lt 80 ]; do printf '%01024d' 0; i=$((i+1)); done",
                cwd: dir.path(),
                allowed_env: &BTreeMap::new(),
                host_env: &BTreeMap::new(),
                redactor: &Redactor::new(),
                sandbox_profile: None,
                timeout: Duration::from_secs(8),
            },
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "elapsed {:?}",
            started.elapsed()
        );
        assert!(!output.timed_out);
        assert_eq!(output.exit_code, Some(0));
        assert!(output.output.len() > 60_000, "{}", output.output.len());
    }

    #[tokio::test]
    async fn timeout_is_kept_when_a_descendant_holds_the_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let host_env = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
        let started = Instant::now();
        let output = run_shell(
            ShellRequest {
                command: "echo before; sleep 30 & sleep 30; echo after",
                cwd: dir.path(),
                allowed_env: &BTreeMap::new(),
                host_env: &host_env,
                redactor: &Redactor::new(),
                sandbox_profile: None,
                timeout: Duration::from_millis(500),
            },
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "elapsed {:?}",
            started.elapsed()
        );
        assert!(output.timed_out);
        assert!(output.output.contains("before"), "{}", output.output);
    }
}
