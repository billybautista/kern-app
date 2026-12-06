//! Keeps the machine awake while a running feature has an agent turn.
//!
//! On macOS the supervised child is `/usr/bin/caffeinate -i -w <kernd pid>`.
//! Tests inject a launcher. Every child is stopped and waited by its own PID.

use std::collections::{HashMap, HashSet};
use std::io;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use engine::AgentTurnObserver;

const STOP_WAIT: Duration = Duration::from_secs(5);

/// A child this supervisor started and must reap itself.
pub trait SleepAssertionChild: Send {
    fn id(&self) -> u32;
    fn stop_and_wait(&mut self);
}

/// Spawns the single sleep-assertion process.
pub trait SleepAssertionLauncher: Send + Sync {
    fn spawn(&self, kernd_pid: u32) -> io::Result<Box<dyn SleepAssertionChild>>;
}

enum Job {
    Apply { enable: bool, done: Sender<()> },
    Shutdown { done: Sender<()> },
}

struct SupervisorState {
    turns: HashMap<String, u32>,
    running: HashSet<String>,
    known_status: HashSet<String>,
}

struct Worker {
    launcher: Arc<dyn SleepAssertionLauncher>,
    kernd_pid: u32,
    child: Option<Box<dyn SleepAssertionChild>>,
}

impl Worker {
    fn apply(&mut self, enable: bool) {
        if enable {
            if self.child.is_none()
                && let Ok(child) = self.launcher.spawn(self.kernd_pid)
            {
                self.child = Some(child);
            }
        } else if let Some(mut child) = self.child.take() {
            child.stop_and_wait();
        }
    }
}

/// One sleep-assertion child for every running feature that has an agent turn.
pub struct EnergySupervisor {
    state: Mutex<SupervisorState>,
    jobs: Mutex<Sender<Job>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for EnergySupervisor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EnergySupervisor")
            .finish_non_exhaustive()
    }
}

impl EnergySupervisor {
    pub fn new(kernd_pid: u32, launcher: Arc<dyn SleepAssertionLauncher>) -> Arc<Self> {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("kern-energy".to_owned())
            .spawn(move || {
                worker_loop(
                    rx,
                    Worker {
                        launcher,
                        kernd_pid,
                        child: None,
                    },
                )
            })
            .ok();
        Arc::new(Self {
            state: Mutex::new(SupervisorState {
                turns: HashMap::new(),
                running: HashSet::new(),
                known_status: HashSet::new(),
            }),
            jobs: Mutex::new(tx),
            worker: Mutex::new(worker),
        })
    }

    pub fn system(kernd_pid: u32) -> Arc<Self> {
        Self::new(kernd_pid, Arc::new(CaffeinateLauncher))
    }

    /// Records whether `feature_id` is in `running`, then reaps or spawns.
    pub fn note_feature_running(&self, feature_id: &str, running: bool) {
        {
            let mut state = lock_state(&self.state);
            state.known_status.insert(feature_id.to_owned());
            if running {
                state.running.insert(feature_id.to_owned());
            } else {
                state.running.remove(feature_id);
            }
        }
        self.apply_current();
    }

    pub fn shutdown(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        let sent = lock_mutex(&self.jobs)
            .send(Job::Shutdown { done: done_tx })
            .is_ok();
        if sent {
            let _ = done_rx.recv_timeout(STOP_WAIT);
        }
    }

    fn adjust_turn(&self, feature_id: &str, delta: i32) {
        {
            let mut state = lock_state(&self.state);
            if delta > 0 && !state.known_status.contains(feature_id) {
                state.known_status.insert(feature_id.to_owned());
                state.running.insert(feature_id.to_owned());
            }
            let entry = state.turns.entry(feature_id.to_owned()).or_insert(0);
            if delta > 0 {
                *entry = entry.saturating_add(delta as u32);
            } else {
                *entry = entry.saturating_sub(delta.unsigned_abs());
            }
            if *entry == 0 {
                state.turns.remove(feature_id);
            }
        }
        self.apply_current();
    }

    fn apply_current(&self) {
        let enable = {
            let state = lock_state(&self.state);
            state
                .turns
                .iter()
                .any(|(id, count)| *count > 0 && state.running.contains(id))
        };
        let (done_tx, done_rx) = mpsc::channel();
        self.submit(Job::Apply {
            enable,
            done: done_tx,
        });
        let _ = done_rx.recv_timeout(STOP_WAIT);
    }

    fn submit(&self, job: Job) {
        let tx = lock_mutex(&self.jobs);
        let _ = tx.send(job);
    }
}

impl Drop for EnergySupervisor {
    fn drop(&mut self) {
        self.shutdown();
        if let Some(handle) = lock_mutex(&self.worker).take() {
            let _ = handle.join();
        }
    }
}

impl AgentTurnObserver for EnergySupervisor {
    fn agent_turn_started(&self, feature_id: &str) {
        self.adjust_turn(feature_id, 1);
    }

    fn agent_turn_finished(&self, feature_id: &str) {
        self.adjust_turn(feature_id, -1);
    }
}

fn worker_loop(rx: Receiver<Job>, mut worker: Worker) {
    while let Ok(job) = rx.recv() {
        match job {
            Job::Apply { enable, done } => {
                worker.apply(enable);
                let _ = done.send(());
            }
            Job::Shutdown { done } => {
                worker.apply(false);
                let _ = done.send(());
                break;
            }
        }
    }
    worker.apply(false);
}

fn lock_state(mutex: &Mutex<SupervisorState>) -> std::sync::MutexGuard<'_, SupervisorState> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn lock_mutex<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Production launcher: `caffeinate -i -w <pid>` on macOS, nothing elsewhere.
#[derive(Debug, Default)]
pub struct CaffeinateLauncher;

impl SleepAssertionLauncher for CaffeinateLauncher {
    fn spawn(&self, kernd_pid: u32) -> io::Result<Box<dyn SleepAssertionChild>> {
        if !cfg!(target_os = "macos") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "caffeinate is only supervised on macOS",
            ));
        }
        let child = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &kernd_pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Box::new(ProcessChild {
            child,
            reaped: false,
        }))
    }
}

struct ProcessChild {
    child: Child,
    reaped: bool,
}

impl SleepAssertionChild for ProcessChild {
    fn id(&self) -> u32 {
        self.child.id()
    }

    fn stop_and_wait(&mut self) {
        if self.reaped {
            return;
        }
        let pid = self.child.id();
        if let Ok(raw) = i32::try_from(pid) {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(raw),
                nix::sys::signal::Signal::SIGTERM,
            );
        }
        let _ = self.child.wait();
        self.reaped = true;
    }
}

impl Drop for ProcessChild {
    fn drop(&mut self) {
        self.stop_and_wait();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    struct RecordingLauncher {
        spawned: Mutex<Vec<u32>>,
        waited: Mutex<Vec<u32>>,
        live: AtomicUsize,
    }

    impl RecordingLauncher {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                spawned: Mutex::new(Vec::new()),
                waited: Mutex::new(Vec::new()),
                live: AtomicUsize::new(0),
            })
        }
    }

    struct TrackedChild {
        child: Child,
        record: Arc<RecordingLauncher>,
        reaped: bool,
    }

    impl SleepAssertionChild for TrackedChild {
        fn id(&self) -> u32 {
            self.child.id()
        }

        fn stop_and_wait(&mut self) {
            if self.reaped {
                return;
            }
            let pid = self.child.id();
            if let Ok(raw) = i32::try_from(pid) {
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(raw),
                    nix::sys::signal::Signal::SIGTERM,
                );
            }
            let _ = self.child.wait();
            self.reaped = true;
            self.record.live.fetch_sub(1, AtomicOrdering::SeqCst);
            self.record.waited.lock().expect("waited").push(pid);
        }
    }

    impl Drop for TrackedChild {
        fn drop(&mut self) {
            self.stop_and_wait();
        }
    }

    struct SharedLauncher(Arc<RecordingLauncher>);

    impl SleepAssertionLauncher for SharedLauncher {
        fn spawn(&self, _kernd_pid: u32) -> io::Result<Box<dyn SleepAssertionChild>> {
            let child = Command::new("sleep")
                .arg("300")
                .stdin(Stdio::null())
                .spawn()?;
            let pid = child.id();
            self.0.spawned.lock().expect("spawned").push(pid);
            self.0.live.fetch_add(1, AtomicOrdering::SeqCst);
            Ok(Box::new(TrackedChild {
                child,
                record: Arc::clone(&self.0),
                reaped: false,
            }))
        }
    }

    #[test]
    fn f14a_ac6_one_child_tracks_running_turns_and_every_pid_is_waited() {
        let record = RecordingLauncher::new();
        let energy = EnergySupervisor::new(42, Arc::new(SharedLauncher(Arc::clone(&record))));
        energy.note_feature_running("feat-a", true);
        energy.note_feature_running("feat-b", true);
        assert_eq!(record.live.load(AtomicOrdering::SeqCst), 0);

        let left = Arc::clone(&energy);
        let right = Arc::clone(&energy);
        let first = std::thread::spawn(move || left.agent_turn_started("feat-a"));
        let second = std::thread::spawn(move || right.agent_turn_started("feat-b"));
        first.join().expect("turn a");
        second.join().expect("turn b");
        assert_eq!(record.spawned.lock().expect("spawned").len(), 1);
        assert_eq!(record.live.load(AtomicOrdering::SeqCst), 1);

        energy.agent_turn_finished("feat-a");
        assert_eq!(record.live.load(AtomicOrdering::SeqCst), 1);

        energy.note_feature_running("feat-b", false);
        assert_eq!(record.live.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(record.waited.lock().expect("waited").len(), 1);

        energy.note_feature_running("feat-b", true);
        energy.agent_turn_started("feat-b");
        assert_eq!(record.spawned.lock().expect("spawned").len(), 2);
        assert_eq!(record.live.load(AtomicOrdering::SeqCst), 1);

        energy.note_feature_running("feat-a", false);
        energy.agent_turn_finished("feat-b");
        energy.shutdown();
        let spawned = record.spawned.lock().expect("spawned").clone();
        let waited = record.waited.lock().expect("waited").clone();
        assert_eq!(spawned, waited);
        assert_eq!(record.live.load(AtomicOrdering::SeqCst), 0);
        drop(energy);
    }
}
