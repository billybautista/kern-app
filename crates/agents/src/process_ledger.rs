//! Durable record of the process groups the supervisor launched, so the next
//! `kernd` can stop the ones the previous one left alive.
//!
//! A PID alone proves nothing after a restart: the system reuses them. Each
//! entry keeps the PID with the start time of that process, and a group is only
//! signalled when both still match. If the identity cannot be read or differs,
//! nothing is signalled.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde::{Deserialize, Serialize};

const PS: &str = "/bin/ps";
const TERM_GRACE: Duration = Duration::from_secs(2);

static GLOBAL: OnceLock<ProcessLedger> = OnceLock::new();

/// What identifies a process across a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Process group of the process: equal to `pid` for a group leader.
    pub pgid: u32,
    /// Start time as `ps` prints it, in the C locale.
    pub started_at: String,
}

impl ProcessIdentity {
    /// Reads the identity of a live process, or `None` if it cannot be read.
    pub fn read(pid: u32) -> Option<Self> {
        let output = Command::new(PS)
            .args(["-o", "pgid=", "-o", "lstart=", "-p", &pid.to_string()])
            .env("LC_ALL", "C")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8(output.stdout).ok()?;
        let text = text.trim();
        let (pgid, started_at) = text.split_once(char::is_whitespace)?;
        let started_at = started_at.split_whitespace().collect::<Vec<_>>().join(" ");
        if started_at.is_empty() {
            return None;
        }
        Some(Self {
            pid,
            pgid: pgid.parse().ok()?,
            started_at,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub group: ProcessIdentity,
    /// The `kernd` that launched the group, when its identity could be read.
    pub owner: Option<ProcessIdentity>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReapOutcome {
    /// The group was stopped.
    Stopped,
    /// Its launcher is still running: it is not an orphan.
    OwnerAlive,
    /// The process is gone.
    Gone,
    /// The process is not the one that was launched, or cannot be read. Not signalled.
    IdentityMismatch,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReapReport {
    pub entries: Vec<(u32, ReapOutcome)>,
}

impl ReapReport {
    pub fn stopped(&self) -> Vec<u32> {
        self.entries
            .iter()
            .filter(|(_, outcome)| *outcome == ReapOutcome::Stopped)
            .map(|(pid, _)| *pid)
            .collect()
    }
}

/// Directory with one small file per launched group.
#[derive(Debug, Clone)]
pub struct ProcessLedger {
    dir: PathBuf,
    owner: Option<ProcessIdentity>,
}

impl ProcessLedger {
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            owner: ProcessIdentity::read(std::process::id()),
        })
    }

    /// Makes this ledger the one every supervisor of the process writes to.
    /// Only the first call has effect.
    pub fn install_global(self) {
        let _ = GLOBAL.set(self);
    }

    pub(crate) fn global() -> Option<&'static ProcessLedger> {
        GLOBAL.get()
    }

    fn entry_path(&self, pid: u32) -> PathBuf {
        self.dir.join(format!("{pid}.json"))
    }

    /// Records a group leader that was just launched. A process that already
    /// exited has nothing left to track.
    pub fn record(&self, pid: u32, label: &str) {
        let Some(group) = ProcessIdentity::read(pid) else {
            return;
        };
        self.record_entry(&LedgerEntry {
            group,
            owner: self.owner.clone(),
            label: label.to_owned(),
        });
    }

    pub fn record_entry(&self, entry: &LedgerEntry) {
        let path = self.entry_path(entry.group.pid);
        let written = serde_json::to_vec(entry)
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomically(&path, &bytes));
        if let Err(err) = written {
            tracing::warn!(pid = entry.group.pid, error = %err, "could not record a launched process group");
        }
    }

    pub fn forget(&self, pid: u32) {
        let _ = fs::remove_file(self.entry_path(pid));
    }

    /// Stops every recorded group whose identity still matches and whose
    /// launcher is no longer running, then empties the ledger.
    ///
    /// Blocks while a group drains: call it from a blocking context.
    pub fn reap_orphans(&self) -> ReapReport {
        let mut report = ReapReport::default();
        let Ok(files) = fs::read_dir(&self.dir) else {
            return report;
        };
        for file in files.flatten() {
            let path = file.path();
            let Some(entry) = read_entry(&path) else {
                let _ = fs::remove_file(&path);
                continue;
            };
            let outcome = self.reap_entry(&entry);
            if outcome != ReapOutcome::OwnerAlive {
                let _ = fs::remove_file(&path);
            }
            report.entries.push((entry.group.pid, outcome));
        }
        report
    }

    fn reap_entry(&self, entry: &LedgerEntry) -> ReapOutcome {
        if let Some(owner) = &entry.owner
            && owner.pid != std::process::id()
            && ProcessIdentity::read(owner.pid).as_ref() == Some(owner)
        {
            return ReapOutcome::OwnerAlive;
        }
        let Some(current) = ProcessIdentity::read(entry.group.pid) else {
            return if group_alive(entry.group.pid) {
                ReapOutcome::IdentityMismatch
            } else {
                ReapOutcome::Gone
            };
        };
        if current != entry.group || current.pgid != current.pid {
            return ReapOutcome::IdentityMismatch;
        }
        stop_group(entry.group.pid);
        ReapOutcome::Stopped
    }
}

fn read_entry(path: &Path) -> Option<LedgerEntry> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

fn group_alive(pgid: u32) -> bool {
    i32::try_from(pgid)
        .ok()
        .filter(|raw| *raw > 0)
        .is_some_and(|raw| !matches!(killpg(Pid::from_raw(raw), None), Err(Errno::ESRCH)))
}

fn signal_group(pgid: u32, signal: Signal) {
    if let Some(raw) = i32::try_from(pgid).ok().filter(|raw| *raw > 0) {
        let _ = killpg(Pid::from_raw(raw), signal);
    }
}

fn stop_group(pgid: u32) {
    signal_group(pgid, Signal::SIGTERM);
    let deadline = Instant::now() + TERM_GRACE;
    while group_alive(pgid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    if group_alive(pgid) {
        signal_group(pgid, Signal::SIGKILL);
    }
}
