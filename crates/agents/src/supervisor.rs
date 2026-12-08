//! Unix process-group supervisor with strict [`EnvPolicy`] isolation, PID tracking,
//! timeouts and graceful `SIGINT` -> `SIGKILL` process-tree cancellation.
//!
//! Uses only safe Rust (`Command::process_group(0)` and `nix::sys::signal::killpg`)
//! and never kills processes by name or pattern.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kern_core::EnvPolicy;
use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::watch;

use crate::error::AgentError;
use crate::process_ledger::ProcessLedger;

/// Default grace period between `SIGINT` and `SIGKILL` during process-group cancellation.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(2);

/// How stdin/stdout/stderr should be configured for a supervised child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdioConfig {
    Null,
    Piped,
}

impl From<StdioConfig> for Stdio {
    fn from(value: StdioConfig) -> Self {
        match value {
            StdioConfig::Null => Stdio::null(),
            StdioConfig::Piped => Stdio::piped(),
        }
    }
}

/// Specification for launching a supervised child process.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub sandbox_profile: Option<String>,
    pub env_policy: EnvPolicy,
    pub env_overrides: BTreeMap<String, String>,
    /// Optional explicit host environment (defaults to `std::env::vars()` when `None`).
    pub host_env: Option<BTreeMap<String, String>>,
    pub stdin: StdioConfig,
    pub stdout: StdioConfig,
    pub stderr: StdioConfig,
}

impl SpawnSpec {
    pub fn new(program: impl Into<String>, working_dir: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            working_dir: working_dir.into(),
            sandbox_profile: None,
            env_policy: EnvPolicy::minimal(),
            env_overrides: BTreeMap::new(),
            host_env: None,
            stdin: StdioConfig::Null,
            stdout: StdioConfig::Piped,
            stderr: StdioConfig::Piped,
        }
    }

    /// Resolves the exact environment map that will be passed to the child after `env_clear()`.
    pub fn resolved_env(&self) -> BTreeMap<String, String> {
        let host = match &self.host_env {
            Some(map) => map.clone(),
            None => std::env::vars().collect(),
        };
        self.env_policy.resolve(&host, &self.env_overrides)
    }
}

/// Thread-safe registry of currently active supervised process PIDs/PGIDs.
#[derive(Debug, Clone, Default)]
pub struct ProcessRegistry {
    active_pids: Arc<Mutex<BTreeSet<u32>>>,
}

impl ProcessRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_pids(&self) -> Vec<u32> {
        let guard = match self.active_pids.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.iter().copied().collect()
    }

    pub fn contains(&self, pid: u32) -> bool {
        let guard = match self.active_pids.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.contains(&pid)
    }

    pub fn len(&self) -> usize {
        let guard = match self.active_pids.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn insert(&self, pid: u32) {
        let mut guard = match self.active_pids.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.insert(pid);
    }

    fn remove(&self, pid: u32) {
        let mut guard = match self.active_pids.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.remove(&pid);
        if let Some(ledger) = ProcessLedger::global() {
            ledger.forget(pid);
        }
    }
}

/// Cloneable cancellation trigger for an active [`SupervisedChild`] or turn.
#[derive(Debug, Clone)]
pub struct CancelHandle {
    tx: watch::Sender<bool>,
}

impl Default for CancelHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelHandle {
    /// Creates a standalone cancellation handle.
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx }
    }

    /// Signals the supervised process to cancel (`SIGINT` -> grace -> `SIGKILL` to the group).
    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolves as soon as [`Self::cancel`] has been called (or immediately if already cancelled).
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow_and_update() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow_and_update() {
                return;
            }
        }
    }
}

/// Output collected by [`ProcessSupervisor::run_to_output`].
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Callback invoked immediately before [`ProcessSupervisor::spawn`] launches a child process.
pub type SpawnObserver = Arc<dyn Fn(&SpawnSpec) + Send + Sync>;

/// Supervisor that spawns isolated child process groups and enforces timeouts and cancellation.
#[derive(Clone)]
pub struct ProcessSupervisor {
    registry: ProcessRegistry,
    grace_period: Duration,
    spawn_observer: Option<SpawnObserver>,
}

impl fmt::Debug for ProcessSupervisor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessSupervisor")
            .field("registry", &self.registry)
            .field("grace_period", &self.grace_period)
            .field("has_spawn_observer", &self.spawn_observer.is_some())
            .finish()
    }
}

impl Default for ProcessSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessSupervisor {
    pub fn new() -> Self {
        Self {
            registry: ProcessRegistry::new(),
            grace_period: DEFAULT_CANCEL_GRACE,
            spawn_observer: None,
        }
    }

    pub fn with_grace_period(grace_period: Duration) -> Self {
        Self {
            registry: ProcessRegistry::new(),
            grace_period,
            spawn_observer: None,
        }
    }

    /// Installs a spy observer invoked with each [`SpawnSpec`] right before spawning.
    pub fn with_spawn_observer(mut self, observer: SpawnObserver) -> Self {
        self.spawn_observer = Some(observer);
        self
    }

    pub fn registry(&self) -> ProcessRegistry {
        self.registry.clone()
    }

    pub fn grace_period(&self) -> Duration {
        self.grace_period
    }

    /// Spawns a child process in its own Unix process group with a strictly filtered environment.
    pub fn spawn(&self, spec: SpawnSpec) -> Result<SupervisedChild, AgentError> {
        if let Some(observer) = &self.spawn_observer {
            observer(&spec);
        }
        let resolved_env = spec.resolved_env();
        let mut cmd = if let Some(profile) = &spec.sandbox_profile {
            if !cfg!(target_os = "macos") {
                return Err(AgentError::InvalidRequest(
                    "filesystem sandbox requires macOS".to_owned(),
                ));
            }
            let mut command = Command::new(crate::filesystem_sandbox::SANDBOX_EXEC);
            command.args(["-p", profile, &spec.program]);
            command
        } else {
            Command::new(&spec.program)
        };
        cmd.args(&spec.args)
            .current_dir(&spec.working_dir)
            .env_clear()
            .envs(&resolved_env)
            .stdin(Stdio::from(spec.stdin))
            .stdout(Stdio::from(spec.stdout))
            .stderr(Stdio::from(spec.stderr));

        #[cfg(unix)]
        cmd.process_group(0);

        let child = cmd.spawn().map_err(|source| AgentError::ProcessSpawn {
            program: spec.program.clone(),
            source,
        })?;

        let pid = child.id().ok_or_else(|| AgentError::ProcessFailed {
            message: format!("spawned process '{}' had no PID", spec.program),
            exit_code: None,
        })?;

        self.registry.insert(pid);
        if let Some(ledger) = ProcessLedger::global() {
            ledger.record(pid, &spec.program);
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);

        Ok(SupervisedChild {
            pid,
            pgid: pid,
            child,
            registry: self.registry.clone(),
            grace_period: self.grace_period,
            cancel_tx,
            cancel_rx,
            reaped: false,
        })
    }

    /// Spawns a child, collects its stdout/stderr, and enforces `timeout`.
    pub async fn run_to_output(
        &self,
        spec: SpawnSpec,
        timeout: Duration,
    ) -> Result<ProcessOutput, AgentError> {
        let mut child = self.spawn(spec)?;
        let stdout_pipe = child.take_stdout();
        let stderr_pipe = child.take_stderr();

        let stdout_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut out) = stdout_pipe {
                let _ = out.read_to_end(&mut buf).await;
            }
            buf
        });
        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut err) = stderr_pipe {
                let _ = err.read_to_end(&mut buf).await;
            }
            buf
        });

        let status = child.wait_with_timeout(timeout).await?;
        let stdout = stdout_task.await.unwrap_or_default();
        let stderr = stderr_task.await.unwrap_or_default();

        Ok(ProcessOutput {
            status,
            stdout,
            stderr,
        })
    }
}

/// Handle to a running child process owned by [`ProcessSupervisor`].
///
/// Dropping a `SupervisedChild` before reaping immediately terminates its
/// process group with `SIGKILL` and removes its PID from the registry.
pub struct SupervisedChild {
    pid: u32,
    pgid: u32,
    child: Child,
    registry: ProcessRegistry,
    grace_period: Duration,
    cancel_tx: watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    reaped: bool,
}

impl SupervisedChild {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn pgid(&self) -> u32 {
        self.pgid
    }

    pub fn cancel_handle(&self) -> CancelHandle {
        CancelHandle {
            tx: self.cancel_tx.clone(),
        }
    }

    /// Resolves as soon as cancellation is triggered via [`Self::cancel_handle`].
    pub async fn cancelled(&self) {
        self.cancel_handle().cancelled().await;
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// Waits for the process to exit normally or returns [`AgentError::Cancelled`]
    /// if cancelled via [`CancelHandle`].
    pub async fn wait(&mut self) -> Result<ExitStatus, AgentError> {
        if *self.cancel_rx.borrow() {
            self.terminate_group().await;
            return Err(AgentError::Cancelled);
        }

        let mut cancel_rx = self.cancel_rx.clone();
        tokio::select! {
            res = self.child.wait() => {
                self.reaped = true;
                self.registry.remove(self.pid);
                res.map_err(AgentError::from)
            }
            changed = cancel_rx.changed() => {
                if changed.is_ok() && *cancel_rx.borrow() {
                    self.terminate_group().await;
                    Err(AgentError::Cancelled)
                } else {
                    let res = self.child.wait().await;
                    self.reaped = true;
                    self.registry.remove(self.pid);
                    res.map_err(AgentError::from)
                }
            }
        }
    }

    /// Waits for the process to exit within `timeout`, cancelling the full
    /// process group on timeout or cancellation.
    pub async fn wait_with_timeout(&mut self, timeout: Duration) -> Result<ExitStatus, AgentError> {
        match tokio::time::timeout(timeout, self.wait()).await {
            Ok(result) => result,
            Err(_) => {
                self.terminate_group().await;
                Err(AgentError::Timeout(timeout))
            }
        }
    }

    /// Explicitly cancels the full process group (`SIGINT` -> grace -> `SIGKILL`)
    /// and reaps the direct child.
    pub async fn cancel(&mut self) {
        let _ = self.cancel_tx.send(true);
        self.terminate_group().await;
    }

    /// Sends `SIGINT` to the entire process group, waits up to `grace_period`,
    /// escalates to `SIGKILL` on the process group if any process survives,
    /// then reaps the direct child and unregisters the PID.
    async fn terminate_group(&mut self) {
        if self.reaped {
            // Even if the leader was already reaped, ensure no orphaned descendants remain.
            send_group_signal(self.pgid, Signal::SIGKILL);
            self.registry.remove(self.pid);
            return;
        }

        // Send SIGINT to the process group BEFORE reaping so the PGID cannot be reused.
        send_group_signal(self.pgid, Signal::SIGINT);

        let deadline = Instant::now() + self.grace_period;
        let leader_exited = matches!(
            tokio::time::timeout(self.grace_period, self.child.wait()).await,
            Ok(Ok(_))
        );

        if leader_exited {
            self.reaped = true;
            // The leader exited on SIGINT, but descendants may have ignored SIGINT.
            // Wait up to the remaining grace period for the group to drain, then SIGKILL.
            while group_has_processes(self.pgid) {
                let now = Instant::now();
                if now >= deadline {
                    send_group_signal(self.pgid, Signal::SIGKILL);
                    break;
                }
                let step = (deadline - now).min(Duration::from_millis(20));
                tokio::time::sleep(step).await;
            }
            self.registry.remove(self.pid);
            return;
        }

        // Grace period elapsed and leader is still running: SIGKILL the entire group first,
        // then reap the direct child.
        send_group_signal(self.pgid, Signal::SIGKILL);
        let _ = self.child.wait().await;
        self.reaped = true;
        self.registry.remove(self.pid);
    }
}

impl Drop for SupervisedChild {
    fn drop(&mut self) {
        if !self.reaped {
            send_group_signal(self.pgid, Signal::SIGKILL);
            let _ = self.child.start_kill();
            let _ = self.child.try_wait();
            self.reaped = true;
        }
        self.registry.remove(self.pid);
    }
}

#[cfg(unix)]
fn send_group_signal(pgid: u32, signal: Signal) {
    if let Ok(raw) = i32::try_from(pgid)
        && raw > 0
    {
        match killpg(Pid::from_raw(raw), signal) {
            Ok(()) | Err(Errno::ESRCH) => {}
            Err(err) => {
                tracing::debug!(pgid, ?signal, error = %err, "killpg returned error");
            }
        }
    }
}

#[cfg(unix)]
fn group_has_processes(pgid: u32) -> bool {
    if let Ok(raw) = i32::try_from(pgid)
        && raw > 0
    {
        return !matches!(killpg(Pid::from_raw(raw), None), Err(Errno::ESRCH));
    }
    false
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use nix::sys::signal::kill;

    use super::*;

    fn process_exists(pid: u32) -> bool {
        let raw = i32::try_from(pid).unwrap();
        !matches!(kill(Pid::from_raw(raw), None), Err(Errno::ESRCH))
    }

    async fn wait_for_file_pid(path: &std::path::Path, timeout: Duration) -> u32 {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(content) = std::fs::read_to_string(path)
                && let Ok(pid) = content.trim().parse::<u32>()
            {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for child PID in {}",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn wait_until_dead(pid: u32, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while process_exists(pid) {
            assert!(
                Instant::now() < deadline,
                "process {pid} is still alive after cancellation"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn supervisor_cancels_full_process_tree_including_sigint_ignoring_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let grandchild_pid_file = dir.path().join("grandchild.pid");

        let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(200));
        let registry = supervisor.registry();

        // Both the parent shell and its background grandchild trap SIGINT,
        // so only SIGKILL to the process group can terminate the tree.
        let script = format!(
            "trap '' INT; (trap '' INT; sleep 60) & gc=$!; echo $gc > '{}'; wait",
            grandchild_pid_file.display()
        );
        let mut spec = SpawnSpec::new("/bin/sh", dir.path());
        spec.args = vec!["-c".to_owned(), script];

        let mut child = supervisor.spawn(spec).unwrap();
        let parent_pid = child.pid();
        assert!(registry.contains(parent_pid));
        assert_eq!(registry.len(), 1);

        let grandchild_pid = wait_for_file_pid(&grandchild_pid_file, Duration::from_secs(5)).await;
        assert!(process_exists(grandchild_pid));

        child.cancel().await;

        wait_until_dead(parent_pid, Duration::from_secs(3)).await;
        wait_until_dead(grandchild_pid, Duration::from_secs(3)).await;
        assert!(!registry.contains(parent_pid));
        assert!(registry.is_empty());
    }

    #[tokio::test]
    async fn supervisor_enforces_timeout_and_cleans_up_process_tree_and_registry() {
        let dir = tempfile::tempdir().unwrap();
        let grandchild_pid_file = dir.path().join("timeout_grandchild.pid");

        let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(150));
        let registry = supervisor.registry();

        let script = format!(
            "trap '' INT; (trap '' INT; sleep 60) & gc=$!; echo $gc > '{}'; wait",
            grandchild_pid_file.display()
        );
        let mut spec = SpawnSpec::new("/bin/sh", dir.path());
        spec.args = vec!["-c".to_owned(), script];

        let mut child = supervisor.spawn(spec).unwrap();
        let parent_pid = child.pid();
        assert!(registry.contains(parent_pid));

        let grandchild_pid = wait_for_file_pid(&grandchild_pid_file, Duration::from_secs(5)).await;

        let err = child
            .wait_with_timeout(Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(matches!(err, AgentError::Timeout(_)), "unexpected: {err:?}");

        wait_until_dead(parent_pid, Duration::from_secs(3)).await;
        wait_until_dead(grandchild_pid, Duration::from_secs(3)).await;
        assert!(registry.is_empty());
    }

    #[tokio::test]
    async fn supervisor_does_not_inherit_host_environment_and_applies_env_policy() {
        let dir = tempfile::tempdir().unwrap();
        let supervisor = ProcessSupervisor::new();

        let daemon_token = ["kernd_", "secret_", "token_7712"].concat();
        let aws_secret = ["aws_", "secret_", "key_4410"].concat();

        let mut host_env = BTreeMap::new();
        host_env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
        host_env.insert("KERND_TOKEN".to_owned(), daemon_token.clone());
        host_env.insert("AWS_SECRET_ACCESS_KEY".to_owned(), aws_secret.clone());
        host_env.insert("ALLOWED_CUSTOM".to_owned(), "from-host".to_owned());
        host_env.insert("UNLISTED_HOST_VAR".to_owned(), "should-not-leak".to_owned());

        let mut overrides = BTreeMap::new();
        overrides.insert("ALLOWED_CUSTOM".to_owned(), "from-override".to_owned());
        overrides.insert("KERND_TOKEN".to_owned(), "override-blocked".to_owned());
        overrides.insert("BLOCKED_OVERRIDE".to_owned(), "blocked".to_owned());

        let mut spec = SpawnSpec::new("/usr/bin/env", dir.path());
        spec.env_policy = EnvPolicy::with_allowed(["ALLOWED_CUSTOM"]);
        spec.host_env = Some(host_env);
        spec.env_overrides = overrides;

        let output = supervisor
            .run_to_output(spec, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(output.status.success());

        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("PATH=/usr/bin:/bin"), "stdout: {stdout}");
        assert!(
            stdout.contains("ALLOWED_CUSTOM=from-override"),
            "stdout: {stdout}"
        );
        assert!(!stdout.contains("KERND_TOKEN"), "stdout: {stdout}");
        assert!(!stdout.contains(&daemon_token), "stdout: {stdout}");
        assert!(
            !stdout.contains("AWS_SECRET_ACCESS_KEY"),
            "stdout: {stdout}"
        );
        assert!(!stdout.contains(&aws_secret), "stdout: {stdout}");
        assert!(!stdout.contains("UNLISTED_HOST_VAR"), "stdout: {stdout}");
        assert!(!stdout.contains("BLOCKED_OVERRIDE"), "stdout: {stdout}");
        assert!(supervisor.registry().is_empty());
    }
}
