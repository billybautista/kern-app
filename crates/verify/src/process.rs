//! Process-group supervisor for verification commands.
//!
//! The leader is collected with `try_wait` only after an anchor process has
//! joined the same group. The anchor ignores `SIGINT` and is reaped by this
//! supervisor, so the group id cannot be recycled between the leader exiting
//! and `SIGKILL` reaching descendants. Signals are not sent once the anchor
//! has been collected.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kern_core::{EnvPolicy, Redactor};
use nix::errno::Errno;
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::{Pid, getpgid};
use std::os::unix::fs::OpenOptionsExt;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;

use crate::evidence::prepare_private_dir;
use crate::types::{CancelToken, ProcessTracker};

/// Stays in the command's process group until this supervisor reaps it.
const ANCHOR_SCRIPT: &str = "trap '' INT TERM; while :; do sleep 3600; done";

#[derive(Debug)]
pub(crate) enum WaitEnd {
    Exited { code: Option<i32> },
    TimedOut { code: Option<i32> },
    Cancelled { code: Option<i32> },
}

pub(crate) struct SpawnRequest<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a BTreeMap<String, String>,
    pub host_env: &'a BTreeMap<String, String>,
    pub redactor: &'a Redactor,
    pub log_path: &'a Path,
    pub capture_stdout: bool,
    pub tracker: Option<&'a Arc<dyn ProcessTracker>>,
    pub sandbox_profile: Option<&'a str>,
}

pub(crate) struct SupervisedProcess {
    leader_pid: u32,
    pgid: u32,
    anchor_pid: u32,
    leader: Child,
    anchor: Child,
    leader_reaped: bool,
    anchor_reaped: bool,
    exit_code: Option<i32>,
    stdout_task: Option<JoinHandle<()>>,
    stderr_task: Option<JoinHandle<()>>,
    stdout_buf: Option<Arc<Mutex<Vec<u8>>>>,
    io_finished: bool,
    closed: bool,
    /// Dropped with the process, after its group is gone.
    _tracked: Option<TrackedGroup>,
}

/// Tells the tracker that the group is gone when the process that owns it ends.
struct TrackedGroup {
    tracker: Arc<dyn ProcessTracker>,
    pgid: u32,
}

impl Drop for TrackedGroup {
    fn drop(&mut self) {
        self.tracker.stopped(self.pgid);
    }
}

impl SupervisedProcess {
    pub(crate) async fn spawn(request: SpawnRequest<'_>) -> io::Result<Self> {
        let log_file = create_private_file(request.log_path)?;
        let log = Arc::new(Mutex::new(log_file));
        let stdout_buf = request
            .capture_stdout
            .then(|| Arc::new(Mutex::new(Vec::new())));

        let resolved = isolated_env(request.host_env, request.env);
        let mut leader_cmd = match request.sandbox_profile {
            Some(profile) => {
                if !cfg!(target_os = "macos") {
                    return Err(io::Error::other("filesystem sandbox requires macOS"));
                }
                let mut command = Command::new("/usr/bin/sandbox-exec");
                command.args(["-p", profile, request.program]);
                command
            }
            None => Command::new(request.program),
        };
        leader_cmd
            .args(request.args)
            .current_dir(request.cwd)
            .env_clear()
            .envs(&resolved)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(false);
        let mut leader = leader_cmd.spawn()?;
        let leader_pid = leader.id().ok_or_else(|| {
            io::Error::other(format!("spawned process '{}' had no pid", request.program))
        })?;
        let pgid = leader_pid;
        let tracked = request.tracker.map(|tracker| {
            tracker.started(pgid, request.program);
            TrackedGroup {
                tracker: Arc::clone(tracker),
                pgid,
            }
        });

        let anchor = match spawn_anchor(leader_pid).await {
            Ok(anchor) => anchor,
            Err(err) => {
                signal_group(pgid, Signal::SIGKILL);
                let _ = leader.wait().await;
                return Err(err);
            }
        };
        let anchor_pid = match anchor.id() {
            Some(pid) => pid,
            None => {
                signal_group(pgid, Signal::SIGKILL);
                let _ = leader.wait().await;
                return Err(io::Error::other("anchor process had no pid"));
            }
        };
        if let Err(err) = confirm_group(anchor_pid, leader_pid) {
            signal_group(pgid, Signal::SIGKILL);
            signal_pid(anchor_pid, Signal::SIGKILL);
            let _ = leader.wait().await;
            return Err(err);
        }

        let stdout = leader.stdout.take();
        let stderr = leader.stderr.take();
        let stdout_task = Some(spawn_drain(
            stdout,
            request.redactor.clone(),
            Arc::clone(&log),
            stdout_buf.clone(),
            !request.capture_stdout,
        ));
        let stderr_task = Some(spawn_drain(
            stderr,
            request.redactor.clone(),
            log,
            None,
            true,
        ));

        Ok(Self {
            leader_pid,
            pgid,
            anchor_pid,
            leader,
            anchor,
            leader_reaped: false,
            anchor_reaped: false,
            exit_code: None,
            stdout_task,
            stderr_task,
            stdout_buf,
            io_finished: false,
            closed: false,
            _tracked: tracked,
        })
    }

    #[cfg(test)]
    pub(crate) fn leader_pid(&self) -> u32 {
        self.leader_pid
    }

    pub(crate) fn pgid(&self) -> u32 {
        self.pgid
    }

    #[cfg(test)]
    fn anchor_pid(&self) -> u32 {
        self.anchor_pid
    }

    pub(crate) fn take_stdout(&self) -> Vec<u8> {
        let Some(buf) = &self.stdout_buf else {
            return Vec::new();
        };
        match buf.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// `Some` once the leader has exited. The anchor still holds the group.
    pub(crate) fn poll_leader(&mut self) -> Option<Option<i32>> {
        self.reap_leader();
        if self.leader_reaped {
            Some(self.exit_code)
        } else {
            None
        }
    }

    pub(crate) async fn wait(
        &mut self,
        timeout: Duration,
        cancel: &CancelToken,
        grace: Duration,
    ) -> WaitEnd {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_cancelled() {
                self.close(Some(grace)).await;
                return WaitEnd::Cancelled {
                    code: self.exit_code,
                };
            }
            if Instant::now() >= deadline {
                self.close(Some(grace)).await;
                return WaitEnd::TimedOut {
                    code: self.exit_code,
                };
            }
            if self.poll_leader().is_some() {
                self.close(None).await;
                return WaitEnd::Exited {
                    code: self.exit_code,
                };
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {}
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    }

    /// `grace` sends `SIGINT` first. `None` goes straight to `SIGKILL`.
    pub(crate) async fn close(&mut self, grace: Option<Duration>) {
        if self.closed {
            self.finish_io().await;
            return;
        }
        if let Some(grace) = grace
            && self.group_is_held()
        {
            signal_group(self.pgid, Signal::SIGINT);
            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                self.reap_leader();
                if self.leader_reaped && !self.others_alive() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        self.force_kill().await;
        self.finish_io().await;
        self.closed = true;
    }

    fn group_is_held(&self) -> bool {
        (!self.anchor_reaped && pid_alive(self.anchor_pid))
            || (!self.leader_reaped && pid_alive(self.leader_pid))
    }

    async fn force_kill(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && (!self.leader_reaped || !self.anchor_reaped) {
            if self.group_is_held() {
                signal_group(self.pgid, Signal::SIGKILL);
            }
            self.reap_leader();
            self.reap_anchor();
            if self.leader_reaped && self.anchor_reaped {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.reap_leader();
        self.reap_anchor();
    }

    fn reap_leader(&mut self) {
        if self.leader_reaped {
            return;
        }
        match self.leader.try_wait() {
            Ok(Some(status)) => {
                self.leader_reaped = true;
                self.exit_code = status.code();
            }
            Ok(None) => {}
            Err(_) => {
                self.leader_reaped = true;
            }
        }
    }

    fn reap_anchor(&mut self) {
        if self.anchor_reaped {
            return;
        }
        match self.anchor.try_wait() {
            Ok(Some(_)) | Err(_) => self.anchor_reaped = true,
            Ok(None) => {}
        }
    }

    fn others_alive(&self) -> bool {
        match pids_in_group(self.pgid) {
            Ok(pids) => pids
                .into_iter()
                .any(|pid| pid != self.leader_pid && pid != self.anchor_pid),
            Err(()) => true,
        }
    }

    async fn finish_io(&mut self) {
        if self.io_finished {
            return;
        }
        self.io_finished = true;
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            let stdout_done = self
                .stdout_task
                .as_ref()
                .is_none_or(tokio::task::JoinHandle::is_finished);
            let stderr_done = self
                .stderr_task
                .as_ref()
                .is_none_or(tokio::task::JoinHandle::is_finished);
            if stdout_done && stderr_done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        for task in [self.stdout_task.take(), self.stderr_task.take()]
            .into_iter()
            .flatten()
        {
            if !task.is_finished() {
                task.abort();
            }
            let _ = task.await;
        }
    }
}

impl Drop for SupervisedProcess {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline && (!self.leader_reaped || !self.anchor_reaped) {
            if self.group_is_held() {
                signal_group(self.pgid, Signal::SIGKILL);
            }
            self.reap_leader();
            self.reap_anchor();
            if self.leader_reaped && self.anchor_reaped {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(task) = self.stdout_task.take() {
            task.abort();
        }
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
        self.closed = true;
    }
}

pub(crate) fn isolated_env(
    host_env: &BTreeMap<String, String>,
    allowed: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut policy = EnvPolicy::minimal();
    for name in allowed.keys() {
        policy.allow(name.clone());
    }
    policy.resolve(host_env, allowed)
}

async fn spawn_anchor(leader_pid: u32) -> io::Result<Child> {
    // The anchor joins the leader's group before exec. setpgid from the parent
    // fails with EACCES once the child has called exec.
    let pgid = i32::try_from(leader_pid).map_err(|_| io::Error::other("pid out of range"))?;
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", ANCHOR_SCRIPT])
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(pgid)
        .kill_on_drop(false);
    cmd.spawn()
}

fn confirm_group(anchor_pid: u32, leader_pid: u32) -> io::Result<()> {
    let anchor = pid_of(anchor_pid)?;
    let leader = pid_of(leader_pid)?;
    match getpgid(Some(anchor)) {
        Ok(pgid) if pgid == leader => Ok(()),
        Ok(pgid) => Err(io::Error::other(format!(
            "anchor joined group {} instead of {}",
            pgid.as_raw(),
            leader.as_raw()
        ))),
        Err(err) => Err(io::Error::other(format!("getpgid: {err}"))),
    }
}

fn pid_of(pid: u32) -> io::Result<Pid> {
    let raw = i32::try_from(pid).map_err(|_| io::Error::other("pid out of range"))?;
    if raw <= 0 {
        return Err(io::Error::other("pid out of range"));
    }
    Ok(Pid::from_raw(raw))
}

fn pid_alive(pid: u32) -> bool {
    let Ok(raw) = pid_of(pid) else {
        return false;
    };
    match kill(raw, None) {
        Ok(()) => true,
        Err(Errno::ESRCH) => false,
        Err(_) => true,
    }
}

fn signal_pid(pid: u32, signal: Signal) {
    let Ok(raw) = pid_of(pid) else {
        return;
    };
    match kill(raw, signal) {
        Ok(()) | Err(Errno::ESRCH) => {}
        Err(err) => {
            tracing::debug!(pid, ?signal, %err, "kill failed");
        }
    }
}

fn signal_group(pgid: u32, signal: Signal) {
    let Ok(raw) = pid_of(pgid) else {
        return;
    };
    match killpg(raw, signal) {
        Ok(()) | Err(Errno::ESRCH) => {}
        Err(err) => {
            tracing::debug!(pgid, ?signal, %err, "killpg failed");
        }
    }
}

fn pids_in_group(pgid: u32) -> Result<Vec<u32>, ()> {
    let output = std::process::Command::new("/usr/bin/pgrep")
        .args(["-g", &pgid.to_string()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| ())?;
    if output.status.code() == Some(1) {
        return Ok(Vec::new());
    }
    if !output.status.success() {
        return Err(());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut pids = Vec::new();
    for line in text.lines() {
        if let Ok(pid) = line.trim().parse::<u32>() {
            pids.push(pid);
        }
    }
    Ok(pids)
}

fn create_private_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        prepare_private_dir(parent)?;
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

fn spawn_drain<R>(
    pipe: Option<R>,
    redactor: Redactor,
    log: Arc<Mutex<File>>,
    memory: Option<Arc<Mutex<Vec<u8>>>>,
    redact: bool,
) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let Some(mut pipe) = pipe else {
            return;
        };
        let mut pending = Vec::new();
        let mut stream = redact.then(|| redactor.stream());
        let mut buf = [0u8; 4096];
        loop {
            match pipe.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Some(memory) = &memory {
                        let mut guard = match memory.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.extend_from_slice(&buf[..n]);
                    }
                    if let Some(stream) = stream.as_mut() {
                        pending.extend_from_slice(&buf[..n]);
                        let decoded = take_decodable(&mut pending);
                        if !decoded.is_empty() {
                            let safe = stream.push(&decoded);
                            write_log(&log, safe.as_bytes());
                        }
                    }
                }
            }
        }
        if let Some(mut stream) = stream {
            if !pending.is_empty() {
                let lossy = String::from_utf8_lossy(&pending);
                let safe = stream.push(&lossy);
                write_log(&log, safe.as_bytes());
            }
            let tail = stream.finish();
            write_log(&log, tail.as_bytes());
        }
    })
}

/// Removes from `pending` every byte that can be decoded now and returns it as text.
/// Invalid sequences become U+FFFD so one bad byte never stalls the log; only an
/// incomplete sequence at the very end stays buffered for the next read.
fn take_decodable(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut consumed = 0;
    loop {
        match std::str::from_utf8(&pending[consumed..]) {
            Ok(text) => {
                out.push_str(text);
                consumed = pending.len();
                break;
            }
            Err(err) => {
                let valid = err.valid_up_to();
                if let Ok(text) = std::str::from_utf8(&pending[consumed..consumed + valid]) {
                    out.push_str(text);
                }
                match err.error_len() {
                    Some(bad) => {
                        out.push(char::REPLACEMENT_CHARACTER);
                        consumed += valid + bad;
                    }
                    None => {
                        consumed += valid;
                        break;
                    }
                }
            }
        }
    }
    pending.drain(..consumed);
    out
}

fn write_log(log: &Mutex<File>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let mut guard = match log.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let _ = guard.write_all(bytes);
    let _ = guard.flush();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::time::Duration;

    use kern_core::{Redactor, RedactorBuilder};

    use super::*;

    fn alive(pid: u32) -> bool {
        pid_alive(pid)
    }

    async fn wait_until_dead(pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while alive(pid) {
            assert!(Instant::now() < deadline, "pid {pid} is still alive");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn grandchild_script(dir: &Path) -> (String, std::path::PathBuf) {
        let file = dir.join("grandchild.pid");
        let script = format!(
            "trap '' INT; (trap '' INT; sleep 60) & echo $! > '{}'; wait",
            file.display()
        );
        (script, file)
    }

    async fn read_pid(path: &Path) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(text) = std::fs::read_to_string(path)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "missing pid file {}",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn spawn_shell(dir: &Path, script: &str, log_name: &str) -> SupervisedProcess {
        let args = vec!["-c".to_owned(), script.to_owned()];
        let env = BTreeMap::new();
        let host = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
        let redactor = Redactor::new();
        let log = dir.join(log_name);
        SupervisedProcess::spawn(SpawnRequest {
            program: "/bin/sh",
            args: &args,
            cwd: dir,
            env: &env,
            host_env: &host,
            redactor: &redactor,
            log_path: &log,
            capture_stdout: false,
            tracker: None,
            sandbox_profile: None,
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn anchor_joins_the_leader_group_and_both_are_reaped() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = spawn_shell(dir.path(), "exit 0", "exit.log").await;
        let anchor = child.anchor_pid();
        assert_eq!(child.pgid(), child.leader_pid());
        let end = child
            .wait(
                Duration::from_secs(3),
                &CancelToken::new(),
                Duration::from_millis(100),
            )
            .await;
        assert!(matches!(end, WaitEnd::Exited { code: Some(0) }));
        assert!(!alive(anchor));
        assert!(!alive(child.leader_pid()));
    }

    #[tokio::test]
    async fn natural_exit_kills_descendants_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("grandchild.pid");
        let script = format!(
            "trap '' INT; (trap '' INT; sleep 60) & echo $! > '{}'; exit 0",
            file.display()
        );
        let started = Instant::now();
        let mut child = spawn_shell(dir.path(), &script, "natural.log").await;
        let leader = child.leader_pid();
        let anchor = child.anchor_pid();
        let grandchild = read_pid(&file).await;
        let end = child
            .wait(
                Duration::from_secs(5),
                &CancelToken::new(),
                Duration::from_millis(100),
            )
            .await;
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "wait fell through to the timeout"
        );
        assert!(matches!(end, WaitEnd::Exited { code: Some(0) }), "{end:?}");
        wait_until_dead(grandchild).await;
        assert!(!alive(leader));
        assert!(!alive(anchor));
    }

    #[tokio::test]
    async fn timeout_kills_sigint_ignoring_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let (script, file) = grandchild_script(dir.path()).await;
        let mut child = spawn_shell(dir.path(), &script, "timeout.log").await;
        let leader = child.leader_pid();
        let grandchild = read_pid(&file).await;
        let end = child
            .wait(
                Duration::from_millis(200),
                &CancelToken::new(),
                Duration::from_millis(100),
            )
            .await;
        assert!(matches!(end, WaitEnd::TimedOut { .. }), "{end:?}");
        wait_until_dead(leader).await;
        wait_until_dead(grandchild).await;
    }

    #[test]
    fn take_decodable_replaces_invalid_bytes_and_keeps_incomplete_tail() {
        let mut pending = b"\xff\xfeok \xe2\x82".to_vec();
        let text = take_decodable(&mut pending);
        assert_eq!(text, "\u{FFFD}\u{FFFD}ok ");
        // The first two bytes of `€` wait for the next read.
        assert_eq!(pending, b"\xe2\x82");
        pending.extend_from_slice(b"\xac!");
        assert_eq!(take_decodable(&mut pending), "€!");
        assert!(pending.is_empty());
    }

    #[tokio::test]
    async fn drain_keeps_logging_and_redacting_after_invalid_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let secret = ["kern", "-drain-", "secret-", "7731"].concat();
        let redactor = RedactorBuilder::new().add_secret(&secret).build();
        let path = dir.path().join("drain.log");
        let log = Arc::new(Mutex::new(create_private_file(&path).unwrap()));
        let mut input = b"\xff\xfe start\n".to_vec();
        input.extend_from_slice(format!("token={secret}\n").as_bytes());
        input.extend_from_slice(b"after the bad bytes\n");
        spawn_drain(
            Some(std::io::Cursor::new(input)),
            redactor,
            Arc::clone(&log),
            None,
            true,
        )
        .await
        .unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("\u{FFFD}\u{FFFD} start"), "{written}");
        assert!(written.contains("after the bad bytes"), "{written}");
        assert!(!written.contains(&secret), "secret leaked: {written}");
    }

    #[tokio::test]
    async fn cancel_kills_sigint_ignoring_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let (script, file) = grandchild_script(dir.path()).await;
        let mut child = spawn_shell(dir.path(), &script, "cancel.log").await;
        let leader = child.leader_pid();
        let grandchild = read_pid(&file).await;
        let cancel = CancelToken::new();
        cancel.cancel();
        let end = child
            .wait(Duration::from_secs(5), &cancel, Duration::from_millis(100))
            .await;
        assert!(matches!(end, WaitEnd::Cancelled { .. }), "{end:?}");
        wait_until_dead(leader).await;
        wait_until_dead(grandchild).await;
    }

    #[tokio::test]
    async fn drop_kills_sigint_ignoring_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let (script, file) = grandchild_script(dir.path()).await;
        let child = spawn_shell(dir.path(), &script, "drop.log").await;
        let leader = child.leader_pid();
        let anchor = child.anchor_pid();
        let grandchild = read_pid(&file).await;
        drop(child);
        wait_until_dead(leader).await;
        wait_until_dead(anchor).await;
        wait_until_dead(grandchild).await;
    }

    #[tokio::test]
    async fn child_env_is_isolated_and_split_secrets_are_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let secret = ["kern", "-verify-", "secret-", "split-9912"].concat();
        let (left, right) = secret.split_at(8);
        let redactor = RedactorBuilder::new().add_secret(&secret).build();
        let mut host = BTreeMap::new();
        host.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
        host.insert("HOME".to_owned(), "/tmp".to_owned());
        host.insert("UNLISTED_HOST_SECRET".to_owned(), secret.clone());
        let mut env = BTreeMap::new();
        env.insert("CHECK_TOKEN".to_owned(), "check-value".to_owned());
        let script = format!(
            "printf '%s' '{left}'; sleep 0.2; printf '%s\\n' '{right}'; printf '%s' '{left}' >&2; sleep 0.2; printf '%s\\n' '{right}' >&2; printf 'unlisted=%s\\n' \"$UNLISTED_HOST_SECRET\"; printf 'token=%s\\n' \"$CHECK_TOKEN\""
        );
        let args = vec!["-c".to_owned(), script];
        let log = dir.path().join("env.log");
        let mut child = SupervisedProcess::spawn(SpawnRequest {
            program: "/bin/sh",
            args: &args,
            cwd: dir.path(),
            env: &env,
            host_env: &host,
            redactor: &redactor,
            log_path: &log,
            capture_stdout: false,
            tracker: None,
            sandbox_profile: None,
        })
        .await
        .unwrap();
        let end = child
            .wait(
                Duration::from_secs(5),
                &CancelToken::new(),
                Duration::from_millis(100),
            )
            .await;
        assert!(matches!(end, WaitEnd::Exited { code: Some(0) }), "{end:?}");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains(&secret), "{text}");
        assert!(!text.contains("UNLISTED_HOST_SECRET="), "{text}");
        assert!(
            text.contains("unlisted=\n") || text.contains("unlisted="),
            "{text}"
        );
        assert!(text.contains("token=check-value"), "{text}");
        assert!(text.contains("[REDACTED]"), "{text}");
    }

    #[test]
    fn isolated_env_drops_unlisted_host_values() {
        let mut host = BTreeMap::new();
        host.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
        host.insert("UNLISTED_HOST_SECRET".to_owned(), "nope".to_owned());
        let allowed = BTreeMap::from([("CHECK_TOKEN".to_owned(), "from-caller".to_owned())]);
        let resolved = isolated_env(&host, &allowed);
        assert_eq!(
            resolved.get("PATH").map(String::as_str),
            Some("/usr/bin:/bin")
        );
        assert_eq!(
            resolved.get("CHECK_TOKEN").map(String::as_str),
            Some("from-caller")
        );
        assert!(!resolved.contains_key("UNLISTED_HOST_SECRET"));
    }
}
