//! The one running instance of the services of a feature.
//!
//! The first suite that needs the services starts them and the next ones reuse
//! them: functional tests, browser tests and QA. A session keeps a heavy slot and
//! its ports while it lives. It restarts when the code is not the one it was
//! started from, and it closes on pause, on cancel, when no test is left and
//! after a time without use.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use git::GitCli;
use tokio::sync::{Mutex as AsyncMutex, OwnedMappedMutexGuard, OwnedMutexGuard, mpsc};
use tokio::time::Instant;
use verify::{ProcessTracker, RunContext, ServiceSession, ServiceSpec, SessionFailure};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::feature_runner::RunnerCommand;
use crate::port_leases::PortLeases;
use crate::work_queue::{Halt, WorkPermit, acquire_heavy_with_ports};

/// A session nobody uses for this long closes and gives its slot back.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

struct Live {
    id: u64,
    services: ServiceSession,
    specs: Vec<ServiceSpec>,
    /// Code the services were started from. `None` when it could not be read.
    version: Option<String>,
    last_used: Instant,
}

#[derive(Default)]
struct State {
    // Dropped before `slot`: the port is free before another feature may take it.
    live: Option<Live>,
    slot: Option<WorkPermit>,
    /// A test step is running, even if no suite is using the services right now.
    in_step: bool,
    started: u64,
}

impl State {
    async fn close(&mut self) {
        if let Some(live) = self.live.take() {
            live.services.close().await;
        }
        self.in_step = false;
        self.slot = None;
    }
}

/// Handle to the session of one feature. Clones share it.
#[derive(Clone)]
pub struct TestSession {
    state: Arc<AsyncMutex<State>>,
    idle_timeout: Duration,
    processes: Option<Arc<dyn ProcessTracker>>,
    leases: PortLeases,
}

impl Default for TestSession {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_TIMEOUT, None, PortLeases::default())
    }
}

impl std::fmt::Debug for TestSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TestSession")
    }
}

/// The services, up and running the current code, for one suite. They cannot
/// close while it exists.
pub(crate) struct ReadyServices(OwnedMappedMutexGuard<State, Live>);

impl ReadyServices {
    fn new(state: OwnedMutexGuard<State>, live: Live) -> Self {
        Self(OwnedMutexGuard::map(state, |state| state.live.insert(live)))
    }

    pub(crate) fn get(&mut self) -> &mut ServiceSession {
        &mut self.0.services
    }
}

impl Drop for ReadyServices {
    fn drop(&mut self) {
        self.0.last_used = Instant::now();
    }
}

impl TestSession {
    fn new(
        idle_timeout: Duration,
        processes: Option<Arc<dyn ProcessTracker>>,
        leases: PortLeases,
    ) -> Self {
        Self {
            state: Arc::default(),
            idle_timeout,
            processes,
            leases,
        }
    }

    /// The ports the services of every feature of this `kernd` listen on.
    pub(crate) fn leases(&self) -> &PortLeases {
        &self.leases
    }

    /// Who records the processes of this feature, for the next `kernd` to stop them.
    pub(crate) fn processes(&self) -> Option<Arc<dyn ProcessTracker>> {
        self.processes.clone()
    }

    /// Leaves `specs` running the code of `version`. Reuses what is up when it is
    /// the same code and the same services and they still answer.
    pub(crate) async fn ready(
        &self,
        specs: &[ServiceSpec],
        version: Option<String>,
        ctx: &RunContext,
    ) -> Result<ReadyServices, SessionFailure> {
        let mut state = Arc::clone(&self.state).lock_owned().await;
        if let Some(mut live) = state.live.take() {
            if version.is_some()
                && live.version == version
                && live.specs == specs
                && live.services.recheck(ctx).await.is_ok()
            {
                return Ok(ReadyServices::new(state, live));
            }
            live.services.close().await;
        }
        let services = ServiceSession::start(specs, ctx).await?;
        state.started += 1;
        let id = state.started;
        self.close_when_idle(id);
        Ok(ReadyServices::new(
            state,
            Live {
                id,
                services,
                specs: specs.to_vec(),
                version,
                last_used: Instant::now(),
            },
        ))
    }

    fn close_when_idle(&self, id: u64) {
        let state = Arc::downgrade(&self.state);
        let timeout = self.idle_timeout;
        tokio::spawn(async move {
            let mut wait = timeout;
            loop {
                tokio::time::sleep(wait).await;
                let Some(state) = state.upgrade() else {
                    return;
                };
                let mut state = state.lock().await;
                let Some(live) = state.live.as_ref().filter(|live| live.id == id) else {
                    return;
                };
                let unused = live.last_used.elapsed();
                if state.in_step || unused < timeout {
                    wait = timeout.saturating_sub(unused).max(timeout / 10);
                    continue;
                }
                state.close().await;
                return;
            }
        });
    }

    /// The slot the running services hold, if it also covers `ports`.
    pub(crate) async fn slot(&self, ports: &[u16]) -> Option<WorkPermit> {
        let state = self.state.lock().await;
        state.slot.clone().filter(|slot| slot.covers(ports))
    }

    pub(crate) async fn is_live(&self) -> bool {
        self.state.lock().await.live.is_some()
    }

    pub(crate) async fn close(&self) {
        self.state.lock().await.close().await;
    }

    /// Whether a step that listens on `ports` can run with what is already held.
    /// If not, whatever is up closes, so that the new slot is asked for with nothing held.
    async fn continue_step(&self, ports: &[u16]) -> bool {
        let mut state = self.state.lock().await;
        if state.live.is_some() && state.slot.as_ref().is_some_and(|slot| slot.covers(ports)) {
            state.in_step = true;
            return true;
        }
        state.close().await;
        false
    }

    async fn begin_step(&self, slot: WorkPermit) {
        let mut state = self.state.lock().await;
        state.slot = Some(slot);
        state.in_step = true;
    }

    /// The services stay up for the next test. Without services there is no reason
    /// to keep the slot.
    async fn finish_step(&self) {
        let mut state = self.state.lock().await;
        state.in_step = false;
        match &mut state.live {
            Some(live) => live.last_used = Instant::now(),
            None => state.slot = None,
        }
    }
}

/// The sessions of every feature of `kernd`.
#[derive(Clone)]
pub(crate) struct TestSessions {
    sessions: Arc<Mutex<HashMap<String, TestSession>>>,
    idle_timeout: Duration,
    processes: Option<Arc<dyn ProcessTracker>>,
    leases: PortLeases,
}

#[derive(Debug)]
struct LedgerTracker(agents::ProcessLedger);

impl ProcessTracker for LedgerTracker {
    fn started(&self, pgid: u32, label: &str) {
        self.0.record(pgid, label);
    }

    fn stopped(&self, pgid: u32) {
        self.0.forget(pgid);
    }
}

impl TestSessions {
    pub(crate) fn new(idle_timeout: Duration, ledger: Option<agents::ProcessLedger>) -> Self {
        Self {
            sessions: Arc::default(),
            idle_timeout,
            processes: ledger
                .map(|ledger| Arc::new(LedgerTracker(ledger)) as Arc<dyn ProcessTracker>),
            leases: PortLeases::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, TestSession>> {
        match self.sessions.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The ports of the services of every feature.
    pub(crate) fn leases(&self) -> &PortLeases {
        &self.leases
    }

    pub(crate) fn of(&self, feature_id: &str) -> TestSession {
        self.lock()
            .entry(feature_id.to_owned())
            .or_insert_with(|| {
                TestSession::new(
                    self.idle_timeout,
                    self.processes.clone(),
                    self.leases.clone(),
                )
            })
            .clone()
    }

    /// Takes the session out of the list. The next runner of the feature starts its own.
    pub(crate) fn take(&self, feature_id: &str) -> Option<TestSession> {
        // The runner is over: its services are about to close and the ports are free.
        self.leases.release(feature_id);
        self.lock().remove(feature_id)
    }

    /// Closes the session of a feature whose runner ended.
    pub(crate) async fn forget(&self, feature_id: &str) {
        if let Some(session) = self.take(feature_id) {
            session.close().await;
        }
    }

    pub(crate) async fn close_all(&self) {
        let sessions: Vec<TestSession> = self.lock().drain().map(|(_, session)| session).collect();
        let mut closing = tokio::task::JoinSet::new();
        for session in sessions {
            closing.spawn(async move { session.close().await });
        }
        closing.join_all().await;
    }
}

/// Runs a test step while the feature holds a heavy slot and `ports`.
///
/// The slot stays with the services when the step leaves them up. A pause or a
/// cancel stops the step at once and closes the services.
pub(crate) async fn run_tests<F: std::future::Future>(
    shared: &EngineShared,
    feature_id: &str,
    ports: &[u16],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    work: F,
) -> Result<Result<F::Output, Halt>, EngineError> {
    let session = shared.test_sessions.of(feature_id);
    if !session.continue_step(ports).await {
        match acquire_heavy_with_ports(shared, feature_id, ports, cmd_rx).await? {
            Ok(slot) => session.begin_step(slot).await,
            Err(halt) => return Ok(Err(halt)),
        }
    }
    let mut work = Box::pin(work);
    let halt = loop {
        tokio::select! {
            output = &mut work => {
                session.finish_step().await;
                return Ok(Ok(output));
            }
            command = cmd_rx.recv() => match command {
                Some(RunnerCommand::Cancel) | None => break Halt::Cancelled,
                // A pause the user already took back may still be in the channel.
                Some(RunnerCommand::Pause)
                    if shared.store.get_feature(feature_id).await?.status == "paused" =>
                {
                    break Halt::Paused;
                }
                Some(
                    RunnerCommand::Pause
                    | RunnerCommand::Resume
                    | RunnerCommand::TaskResolved { .. }
                    | RunnerCommand::BriefMessage { .. },
                ) => {}
            },
        }
    };
    // The suite holds the session: it has to end before the services can close.
    drop(work);
    session.close().await;
    Ok(Err(halt))
}

/// One id for the code of every worktree, or `None` when it cannot be read: a
/// session without a known version is never reused.
pub(crate) async fn code_version(cli: &GitCli, worktrees: &[(String, PathBuf)]) -> Option<String> {
    let mut parts = Vec::with_capacity(worktrees.len());
    for (repo_id, worktree) in worktrees {
        parts.push(format!(
            "{repo_id}:{}",
            worktree_version(cli, worktree).await?
        ));
    }
    parts.sort();
    Some(parts.join(","))
}

async fn worktree_version(cli: &GitCli, worktree: &Path) -> Option<String> {
    match git::content_version(cli, worktree).await {
        Ok(version) => Some(version),
        Err(err) => {
            tracing::warn!(worktree = %worktree.display(), error = %err, "could not read the code version");
            None
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::work_queue::{WorkKind, WorkLimits, WorkQueue};

    #[tokio::test]
    async fn a_session_without_use_closes_and_gives_its_slot_and_port_back() {
        let dir = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let spec = ServiceSpec {
            id: "web".to_owned(),
            worktree: dir.path().to_path_buf(),
            start: format!("exec python3 -m http.server {port} --bind 127.0.0.1"),
            port,
            health_path: "/".to_owned(),
            env: Default::default(),
        };
        let ctx = RunContext::new(dir.path().join("evidence"), kern_core::Redactor::new());
        let queue = WorkQueue::new(WorkLimits::new(1, 1));
        let ticket = || queue.enqueue_with_ports(WorkKind::Heavy, "f", 1, &[port]);
        let session = TestSession::new(Duration::from_millis(200), None, PortLeases::default());

        session.begin_step(ticket().wait().await.unwrap()).await;
        let version = Some("v1".to_owned());
        drop(
            session
                .ready(std::slice::from_ref(&spec), version, &ctx)
                .await
                .unwrap(),
        );
        // A long step is not idle time, even between two suites.
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(session.is_live().await);
        session.finish_step().await;
        assert!(session.is_live().await, "the next test reuses it");

        let next = tokio::time::timeout(Duration::from_secs(20), ticket().wait())
            .await
            .unwrap()
            .unwrap();
        assert!(!session.is_live().await);
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
        drop(next);
    }
}
