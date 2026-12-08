//! One work queue for every feature of `kernd`.
//!
//! Two kinds of slot: an **agent** slot covers a provider turn of any role, a
//! **heavy** slot covers a command that compiles or installs. Slots come from
//! the RAM of the machine. Who goes first is a pure function; the queue only
//! holds the requests in memory, because the persisted step and task state
//! already lets a feature ask again after a restart.
//!
//! A heavy request may also name the ports it will listen on. Two requests that
//! share a port never run at once, however many slots are free.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_runner::{RunnerCommand, TaskWaitOutcome, wait_for_task_resolution};

const GIB: u64 = 1024 * 1024 * 1024;
/// Waiting this long is worth one step less of remaining work.
pub const WAIT_PER_STEP: Duration = Duration::from_secs(30);
/// A feature that has no workflow yet (the Setter) counts as this much work.
const UNKNOWN_REMAINING: u32 = 10;

pub const PARALLELISM_VARS: [&str; 4] = [
    "CARGO_BUILD_JOBS",
    "MAKEFLAGS",
    "GOMAXPROCS",
    "VITEST_MAX_WORKERS",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkKind {
    Agent,
    Heavy,
}

impl WorkKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Heavy => "heavy",
        }
    }
}

/// Most agents and heavy jobs a user can allow at once.
pub const MAX_AGENTS: usize = 8;
pub const MAX_HEAVY: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkLimits {
    pub agents: usize,
    pub heavy: usize,
}

impl WorkLimits {
    pub fn new(agents: usize, heavy: usize) -> Self {
        Self {
            agents: agents.max(1),
            heavy: heavy.max(1),
        }
    }

    /// 16 GB gives 2 agents and 1 heavy job.
    pub fn from_ram_bytes(ram: u64) -> Self {
        let agents = usize::try_from(ram / (8 * GIB)).unwrap_or(4).clamp(1, 4);
        let heavy = usize::try_from(ram / (32 * GIB)).unwrap_or(3).clamp(1, 3);
        Self { agents, heavy }
    }

    /// Reads the RAM of the machine. Without an answer it assumes 16 GB.
    pub fn detect() -> Self {
        static RAM: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        Self::from_ram_bytes(*RAM.get_or_init(|| total_ram_bytes().unwrap_or(16 * GIB)))
    }

    fn of(self, kind: WorkKind) -> usize {
        match kind {
            WorkKind::Agent => self.agents,
            WorkKind::Heavy => self.heavy,
        }
    }
}

fn total_ram_bytes() -> Option<u64> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

/// Limits on the processes the tools of an agent session start, so that the
/// agent slots together do not use more cores than the machine has.
///
/// A variable the user already set for `kernd` is theirs: it is left alone.
pub fn parallelism_env(
    cores: usize,
    agent_slots: usize,
    user_set: impl Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    let jobs = (cores / agent_slots.max(1)).max(1);
    [
        ("CARGO_BUILD_JOBS", jobs.to_string()),
        ("MAKEFLAGS", format!("-j{jobs}")),
        ("GOMAXPROCS", jobs.to_string()),
        ("VITEST_MAX_WORKERS", jobs.to_string()),
    ]
    .into_iter()
    .filter(|(name, _)| !user_set(name))
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

/// One request in line, as the decision function sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub id: u64,
    pub kind: WorkKind,
    /// Steps and tasks the feature still has to run.
    pub remaining: u32,
    pub waited: Duration,
    /// Ports the work listens on.
    pub ports: Vec<u16>,
}

/// Lower goes first: remaining work, less one step per `WAIT_PER_STEP` waited.
fn priority(waiting: &Waiting) -> i128 {
    let per_step = WAIT_PER_STEP.as_millis().max(1) as i128;
    i128::from(waiting.remaining) * per_step - waiting.waited.as_millis() as i128
}

/// Which requests get a slot now. `waiting` is in arrival order, which breaks ties.
/// A request whose port is in use keeps its place and lets the next one go.
pub fn pick_grants(
    limits: WorkLimits,
    running_agents: usize,
    running_heavy: usize,
    busy_ports: &BTreeSet<u16>,
    waiting: &[Waiting],
) -> Vec<u64> {
    let mut granted = Vec::new();
    let mut busy_ports = busy_ports.clone();
    for (kind, running) in [
        (WorkKind::Agent, running_agents),
        (WorkKind::Heavy, running_heavy),
    ] {
        let mut free = limits.of(kind).saturating_sub(running);
        let mut candidates: Vec<(usize, &Waiting)> = waiting
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind == kind)
            .collect();
        candidates.sort_by_key(|(arrival, item)| (priority(item), *arrival));
        for (_, item) in candidates {
            if free == 0 {
                break;
            }
            if item.ports.iter().any(|port| busy_ports.contains(port)) {
                continue;
            }
            busy_ports.extend(&item.ports);
            granted.push(item.id);
            free -= 1;
        }
    }
    granted
}

struct Entry {
    id: u64,
    kind: WorkKind,
    feature_id: String,
    remaining: u32,
    ports: Vec<u16>,
    since: Instant,
    grant: Option<oneshot::Sender<()>>,
}

struct State {
    limits: WorkLimits,
    running_agents: usize,
    running_heavy: usize,
    /// Ports of the work that runs.
    busy_ports: BTreeSet<u16>,
    waiting: Vec<Entry>,
    next_id: u64,
}

impl State {
    fn running_mut(&mut self, kind: WorkKind) -> &mut usize {
        match kind {
            WorkKind::Agent => &mut self.running_agents,
            WorkKind::Heavy => &mut self.running_heavy,
        }
    }

    fn release(&mut self, kind: WorkKind, ports: &[u16]) {
        let running = self.running_mut(kind);
        *running = running.saturating_sub(1);
        for port in ports {
            self.busy_ports.remove(port);
        }
        self.dispatch();
    }

    /// Hands out every slot that is free to the requests that should get it.
    fn dispatch(&mut self) {
        let now = Instant::now();
        let waiting: Vec<Waiting> = self
            .waiting
            .iter()
            .map(|entry| Waiting {
                id: entry.id,
                kind: entry.kind,
                remaining: entry.remaining,
                waited: now.saturating_duration_since(entry.since),
                ports: entry.ports.clone(),
            })
            .collect();
        for id in pick_grants(
            self.limits,
            self.running_agents,
            self.running_heavy,
            &self.busy_ports,
            &waiting,
        ) {
            let Some(index) = self.waiting.iter().position(|entry| entry.id == id) else {
                continue;
            };
            let entry = self.waiting.remove(index);
            *self.running_mut(entry.kind) += 1;
            self.busy_ports.extend(&entry.ports);
            if let Some(grant) = entry.grant {
                // The receiver is gone when the request was dropped: its
                // ticket gives the slot back.
                let _ = grant.send(());
            }
        }
    }
}

#[derive(Clone)]
pub struct WorkQueue {
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for WorkQueue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("WorkQueue")
    }
}

impl WorkQueue {
    pub fn new(limits: WorkLimits) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                limits,
                running_agents: 0,
                running_heavy: 0,
                busy_ports: BTreeSet::new(),
                waiting: Vec::new(),
                next_id: 0,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn limits(&self) -> WorkLimits {
        self.lock().limits
    }

    /// Changes how many slots there are. Raising hands slots out at once;
    /// lowering never interrupts what runs: the extra slots close as they are released.
    pub fn set_limits(&self, limits: WorkLimits) {
        let mut state = self.lock();
        state.limits = limits;
        state.dispatch();
    }

    /// Asks for a slot. The request is in line from this call on; it leaves
    /// the line when the ticket is dropped.
    pub fn enqueue(&self, kind: WorkKind, feature_id: &str, remaining: u32) -> Ticket {
        self.enqueue_with_ports(kind, feature_id, remaining, &[])
    }

    /// Same as [`Self::enqueue`], for work that listens on `ports`.
    pub fn enqueue_with_ports(
        &self,
        kind: WorkKind,
        feature_id: &str,
        remaining: u32,
        ports: &[u16],
    ) -> Ticket {
        let (grant, granted) = oneshot::channel();
        let mut state = self.lock();
        let id = state.next_id;
        state.next_id += 1;
        state.waiting.push(Entry {
            id,
            kind,
            feature_id: feature_id.to_owned(),
            remaining,
            ports: ports.to_vec(),
            since: Instant::now(),
            grant: Some(grant),
        });
        state.dispatch();
        drop(state);
        Ticket {
            queue: self.clone(),
            id,
            kind,
            ports: ports.to_vec(),
            granted,
            settled: false,
        }
    }

    /// What the feature is waiting for, if it is in line.
    pub fn waiting_for(&self, feature_id: &str) -> Option<WorkKind> {
        self.lock()
            .waiting
            .iter()
            .find(|entry| entry.feature_id == feature_id)
            .map(|entry| entry.kind)
    }

    pub fn running(&self, kind: WorkKind) -> usize {
        let mut state = self.lock();
        *state.running_mut(kind)
    }

    pub fn waiting_len(&self) -> usize {
        self.lock().waiting.len()
    }
}

/// A request in line. Dropping it before it becomes a permit leaves the line,
/// or gives the slot back when it was already granted.
pub struct Ticket {
    queue: WorkQueue,
    id: u64,
    kind: WorkKind,
    ports: Vec<u16>,
    granted: oneshot::Receiver<()>,
    /// The slot belongs to a permit.
    settled: bool,
}

impl Ticket {
    pub fn is_ready(&self) -> bool {
        !self
            .queue
            .lock()
            .waiting
            .iter()
            .any(|entry| entry.id == self.id)
    }

    pub async fn wait(mut self) -> Result<WorkPermit, EngineError> {
        if (&mut self.granted).await.is_err() {
            return Err(EngineError::InvalidState(
                "la cola de trabajo cerró el pedido".to_owned(),
            ));
        }
        self.settled = true;
        Ok(WorkPermit(Arc::new(HeldSlot {
            queue: self.queue.clone(),
            kind: self.kind,
            ports: std::mem::take(&mut self.ports),
        })))
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let mut state = self.queue.lock();
        if let Some(index) = state.waiting.iter().position(|entry| entry.id == self.id) {
            state.waiting.remove(index);
            return;
        }
        state.release(self.kind, &self.ports);
    }
}

#[derive(Debug)]
struct HeldSlot {
    queue: WorkQueue,
    kind: WorkKind,
    ports: Vec<u16>,
}

impl Drop for HeldSlot {
    fn drop(&mut self) {
        self.queue.lock().release(self.kind, &self.ports);
    }
}

/// A slot in use. It goes back to the queue when its last clone is dropped.
#[derive(Debug, Clone)]
pub struct WorkPermit(Arc<HeldSlot>);

impl WorkPermit {
    pub(crate) fn covers(&self, ports: &[u16]) -> bool {
        ports.iter().all(|port| self.0.ports.contains(port))
    }
}

pub(crate) enum SlotOutcome {
    Granted(WorkPermit),
    Paused,
    Cancelled,
}

/// Steps and tasks the feature still has, for the order in line.
async fn remaining_work(shared: &EngineShared, feature_id: &str) -> u32 {
    let Ok(Some(record)) = shared.store.get_feature_workflow(feature_id).await else {
        return UNKNOWN_REMAINING;
    };
    let Ok(workflow) = serde_json::from_str::<crate::workflow_model::Workflow>(&record.model_json)
    else {
        return UNKNOWN_REMAINING;
    };
    let steps = shared
        .store
        .list_feature_steps(feature_id)
        .await
        .unwrap_or_default();
    let done_steps = workflow
        .steps
        .iter()
        .filter(|step| {
            steps.iter().any(|row| {
                row.step_id == step.id
                    && row.execution_key.is_empty()
                    && row.status == store::StepStatus::Done
            })
        })
        .count();
    let open_tasks = shared
        .store
        .list_feature_tasks(feature_id)
        .await
        .unwrap_or_default()
        .iter()
        .filter(|task| task.status != store::FeatureTaskStatus::Done)
        .count();
    let remaining = workflow.steps.len().saturating_sub(done_steps) + open_tasks;
    u32::try_from(remaining).unwrap_or(u32::MAX).max(1)
}

pub(crate) async fn publish_queue_change(shared: &EngineShared, feature_id: &str) {
    if let Ok(feature) = shared.store.get_feature(feature_id).await {
        shared.events.publish(FeatureNotification::FeatureUpdated(
            crate::setter::feature_to_summary(&feature),
        ));
    }
}

/// Waits for a slot. Pause and Cancel work while the feature is in line, and
/// the clients are told when it starts and stops waiting.
pub(crate) async fn acquire_slot(
    shared: &EngineShared,
    kind: WorkKind,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<SlotOutcome, EngineError> {
    wait_in_line(shared, kind, feature_id, &[], cmd_rx, true).await
}

async fn wait_in_line(
    shared: &EngineShared,
    kind: WorkKind,
    feature_id: &str,
    ports: &[u16],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    stop_on_pause: bool,
) -> Result<SlotOutcome, EngineError> {
    // The services the feature left running for its next test already hold a heavy
    // slot. Asking for another one would make the feature wait for itself.
    if kind == WorkKind::Heavy
        && let Some(permit) = shared.test_sessions.of(feature_id).slot(ports).await
    {
        return Ok(SlotOutcome::Granted(permit));
    }
    let remaining = remaining_work(shared, feature_id).await;
    let ticket = shared
        .work_queue
        .enqueue_with_ports(kind, feature_id, remaining, ports);
    if ticket.is_ready() {
        return Ok(SlotOutcome::Granted(ticket.wait().await?));
    }
    if kind == WorkKind::Agent {
        // Services nobody is using must not hold a slot while their feature waits:
        // the one it waits for may need that slot.
        shared.test_sessions.of(feature_id).close().await;
    }
    publish_queue_change(shared, feature_id).await;
    let outcome = {
        let wait = ticket.wait();
        tokio::pin!(wait);
        loop {
            tokio::select! {
                permit = &mut wait => break SlotOutcome::Granted(permit?),
                command = cmd_rx.recv() => match command {
                    Some(RunnerCommand::Cancel) | None => break SlotOutcome::Cancelled,
                    Some(RunnerCommand::Pause) if stop_on_pause => break SlotOutcome::Paused,
                    Some(
                        RunnerCommand::Pause
                        | RunnerCommand::Resume
                        | RunnerCommand::TaskResolved { .. }
                        | RunnerCommand::BriefMessage { .. },
                    ) => {}
                },
            }
        }
    };
    publish_queue_change(shared, feature_id).await;
    Ok(outcome)
}

/// The feature was paused or cancelled while it waited for a heavy slot.
pub(crate) enum Halt {
    Paused,
    Cancelled,
}

/// Waits for a heavy slot. The slot covers the command only: ask the user
/// before taking it, and let it go before asking.
pub(crate) async fn acquire_heavy(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Result<WorkPermit, Halt>, EngineError> {
    acquire_heavy_with_ports(shared, feature_id, &[], cmd_rx).await
}

/// Same as [`acquire_heavy`], for work that listens on `ports`.
pub(crate) async fn acquire_heavy_with_ports(
    shared: &EngineShared,
    feature_id: &str,
    ports: &[u16],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Result<WorkPermit, Halt>, EngineError> {
    Ok(
        match wait_in_line(shared, WorkKind::Heavy, feature_id, ports, cmd_rx, true).await? {
            SlotOutcome::Granted(permit) => Ok(permit),
            SlotOutcome::Paused => Err(Halt::Paused),
            SlotOutcome::Cancelled => Err(Halt::Cancelled),
        },
    )
}

/// Runs `work` while holding a heavy slot.
pub(crate) async fn run_heavy<F: std::future::Future>(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    work: F,
) -> Result<Result<F::Output, Halt>, EngineError> {
    Ok(match acquire_heavy(shared, feature_id, cmd_rx).await? {
        Ok(_permit) => Ok(work.await),
        Err(halt) => Err(halt),
    })
}

/// Runs the heavy work that closes a finished agent turn. `None` when the
/// feature was cancelled in line.
///
/// A pause does not stop it: the turn already wrote its changes, so leaving it
/// half closed would make the write uncertain. The pause is in the database,
/// and the runner obeys it before it starts anything else.
pub(crate) async fn run_heavy_after_turn<F: std::future::Future>(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    work: F,
) -> Result<Option<F::Output>, EngineError> {
    Ok(
        match wait_in_line(shared, WorkKind::Heavy, feature_id, &[], cmd_rx, false).await? {
            SlotOutcome::Granted(_permit) => Some(work.await),
            SlotOutcome::Paused | SlotOutcome::Cancelled => None,
        },
    )
}

/// The agent slot of one provider turn. It is let go while the turn waits for
/// the user and taken again before the turn goes on.
pub(crate) struct AgentSlot {
    feature_id: String,
    permit: Mutex<Option<WorkPermit>>,
}

pub(crate) enum SlotWait {
    Ready,
    Paused,
    Cancelled,
}

impl AgentSlot {
    pub(crate) fn held(feature_id: &str, permit: WorkPermit) -> Self {
        Self {
            feature_id: feature_id.to_owned(),
            permit: Mutex::new(Some(permit)),
        }
    }

    fn permit(&self) -> MutexGuard<'_, Option<WorkPermit>> {
        match self.permit.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub(crate) fn release(&self) {
        self.permit().take();
    }

    pub(crate) async fn reacquire(
        &self,
        shared: &EngineShared,
        cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    ) -> Result<SlotWait, EngineError> {
        if self.permit().is_some() {
            return Ok(SlotWait::Ready);
        }
        Ok(
            match acquire_slot(shared, WorkKind::Agent, &self.feature_id, cmd_rx).await? {
                SlotOutcome::Granted(permit) => {
                    *self.permit() = Some(permit);
                    SlotWait::Ready
                }
                SlotOutcome::Paused => SlotWait::Paused,
                SlotOutcome::Cancelled => SlotWait::Cancelled,
            },
        )
    }
}

/// Waits for the user to answer a task. A turn that holds an agent slot lets
/// it go meanwhile, because nobody is working.
pub(crate) async fn wait_for_user(
    shared: &EngineShared,
    task_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    slot: Option<&AgentSlot>,
) -> Result<TaskWaitOutcome, EngineError> {
    let Some(slot) = slot else {
        return wait_for_task_resolution(shared, task_id, cmd_rx).await;
    };
    let answered =
        shared.store.get_human_task(task_id).await?.status != kern_core::HumanTaskStatus::Pending;
    if !answered {
        slot.release();
    }
    let outcome = wait_for_task_resolution(shared, task_id, cmd_rx).await?;
    if matches!(outcome, TaskWaitOutcome::Resolved(_)) {
        match slot.reacquire(shared, cmd_rx).await? {
            SlotWait::Ready => {}
            SlotWait::Paused => return Ok(TaskWaitOutcome::Paused),
            SlotWait::Cancelled => return Ok(TaskWaitOutcome::Cancelled),
        }
    }
    Ok(outcome)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn waiting(id: u64, kind: WorkKind, remaining: u32, waited_secs: u64) -> Waiting {
        Waiting {
            id,
            kind,
            remaining,
            waited: Duration::from_secs(waited_secs),
            ports: Vec::new(),
        }
    }

    #[test]
    fn ac_4_slots_come_from_the_ram_of_the_machine() {
        let limits = |gib: u64| WorkLimits::from_ram_bytes(gib * GIB);
        assert_eq!(
            limits(16),
            WorkLimits {
                agents: 2,
                heavy: 1
            }
        );
        assert_eq!(
            limits(8),
            WorkLimits {
                agents: 1,
                heavy: 1
            }
        );
        assert_eq!(
            limits(4),
            WorkLimits {
                agents: 1,
                heavy: 1
            }
        );
        assert_eq!(
            limits(32),
            WorkLimits {
                agents: 4,
                heavy: 1
            }
        );
        assert_eq!(
            limits(64),
            WorkLimits {
                agents: 4,
                heavy: 2
            }
        );
        assert_eq!(
            limits(512),
            WorkLimits {
                agents: 4,
                heavy: 3
            }
        );
    }

    #[test]
    fn ac_5_the_feature_with_the_least_remaining_work_goes_first() {
        let line = [
            waiting(1, WorkKind::Agent, 9, 0),
            waiting(2, WorkKind::Agent, 2, 0),
            waiting(3, WorkKind::Agent, 5, 0),
        ];
        let limits = WorkLimits::new(2, 1);
        assert_eq!(
            pick_grants(limits, 0, 0, &BTreeSet::new(), &line),
            vec![2, 3]
        );
        assert_eq!(pick_grants(limits, 1, 0, &BTreeSet::new(), &line), vec![2]);
        assert!(pick_grants(limits, 2, 0, &BTreeSet::new(), &line).is_empty());
    }

    #[test]
    fn ac_5_a_feature_that_waited_long_enough_goes_ahead() {
        let limits = WorkLimits::new(1, 1);
        let slow = Duration::from_secs(WAIT_PER_STEP.as_secs() * 8);
        let line = |waited: Duration| {
            [
                Waiting {
                    id: 1,
                    kind: WorkKind::Agent,
                    remaining: 9,
                    waited,
                    ports: Vec::new(),
                },
                waiting(2, WorkKind::Agent, 2, 0),
            ]
            .to_vec()
        };
        assert_eq!(
            pick_grants(limits, 0, 0, &BTreeSet::new(), &line(Duration::ZERO)),
            vec![2]
        );
        assert_eq!(
            pick_grants(limits, 0, 0, &BTreeSet::new(), &line(slow)),
            vec![1]
        );
    }

    #[test]
    fn ac_5_equal_priority_goes_in_arrival_order_and_kinds_do_not_compete() {
        let limits = WorkLimits::new(1, 1);
        let line = [
            waiting(7, WorkKind::Agent, 3, 0),
            waiting(8, WorkKind::Heavy, 3, 0),
            waiting(9, WorkKind::Agent, 3, 0),
            waiting(10, WorkKind::Heavy, 1, 0),
        ];
        assert_eq!(
            pick_grants(limits, 0, 0, &BTreeSet::new(), &line),
            vec![7, 10]
        );
    }

    #[test]
    fn ac_6_the_parallelism_limits_split_the_cores_between_agents() {
        let env = parallelism_env(10, 2, |_| false);
        assert_eq!(env["CARGO_BUILD_JOBS"], "5");
        assert_eq!(env["MAKEFLAGS"], "-j5");
        assert_eq!(env["GOMAXPROCS"], "5");
        assert_eq!(env["VITEST_MAX_WORKERS"], "5");
        assert_eq!(parallelism_env(1, 4, |_| false)["CARGO_BUILD_JOBS"], "1");
        let kept = parallelism_env(8, 2, |name| name == "GOMAXPROCS");
        assert!(!kept.contains_key("GOMAXPROCS") && kept.len() == 3);
    }

    #[tokio::test]
    async fn ac_4_the_queue_never_gives_more_slots_than_it_has_and_hands_them_on() {
        let queue = WorkQueue::new(WorkLimits::new(2, 1));
        let first = queue.enqueue(WorkKind::Agent, "a", 1).wait().await.unwrap();
        let second = queue.enqueue(WorkKind::Agent, "b", 1).wait().await.unwrap();
        let third = queue.enqueue(WorkKind::Agent, "c", 1);
        assert!(!third.is_ready());
        assert_eq!(queue.waiting_for("c"), Some(WorkKind::Agent));
        assert_eq!(queue.running(WorkKind::Agent), 2);
        drop(first);
        let third = third.wait().await.unwrap();
        assert_eq!(queue.running(WorkKind::Agent), 2);
        assert_eq!(queue.waiting_for("c"), None);
        drop((second, third));
        assert_eq!(queue.running(WorkKind::Agent), 0);
    }

    #[tokio::test]
    async fn ac_4_a_request_dropped_while_waiting_leaves_no_slot_taken() {
        let queue = WorkQueue::new(WorkLimits::new(1, 1));
        let holder = queue.enqueue(WorkKind::Heavy, "a", 1).wait().await.unwrap();
        let waiting = queue.enqueue(WorkKind::Heavy, "b", 1);
        let future = tokio::spawn(waiting.wait());
        tokio::task::yield_now().await;
        future.abort();
        assert!(future.await.unwrap_err().is_cancelled());
        assert_eq!(queue.waiting_len(), 0);
        drop(holder);
        assert_eq!(queue.running(WorkKind::Heavy), 0);
    }

    #[tokio::test]
    async fn ac_4_a_granted_request_that_is_dropped_gives_the_slot_back() {
        let queue = WorkQueue::new(WorkLimits::new(1, 1));
        let holder = queue.enqueue(WorkKind::Agent, "a", 1).wait().await.unwrap();
        let next = queue.enqueue(WorkKind::Agent, "b", 1);
        drop(holder);
        // Granted by the release, but nobody took it.
        assert_eq!(queue.running(WorkKind::Agent), 1);
        drop(next);
        assert_eq!(queue.running(WorkKind::Agent), 0);
        assert!(queue.enqueue(WorkKind::Agent, "c", 1).is_ready());
    }

    #[tokio::test]
    async fn ac_5_raising_the_limits_hands_slots_out_at_once_and_lowering_interrupts_nothing() {
        let queue = WorkQueue::new(WorkLimits::new(2, 1));
        let first = queue.enqueue(WorkKind::Agent, "a", 1).wait().await.unwrap();
        let second = queue.enqueue(WorkKind::Agent, "b", 1).wait().await.unwrap();

        queue.set_limits(WorkLimits::new(1, 1));
        assert_eq!(queue.running(WorkKind::Agent), 2, "what runs keeps running");
        let third = queue.enqueue(WorkKind::Agent, "c", 1);
        assert!(!third.is_ready());
        drop(first);
        assert!(
            !third.is_ready(),
            "one is still running and the limit is now one"
        );

        queue.set_limits(WorkLimits::new(2, 1));
        assert!(third.is_ready(), "raising dispatches at once");
        let third = third.wait().await.unwrap();
        assert_eq!(queue.running(WorkKind::Agent), 2);
        drop((second, third));
        assert_eq!(queue.running(WorkKind::Agent), 0);
    }

    #[test]
    fn two_requests_with_the_same_port_never_run_at_once() {
        let heavy = |id: u64, ports: &[u16]| Waiting {
            ports: ports.to_vec(),
            ..waiting(id, WorkKind::Heavy, 3, 0)
        };
        let limits = WorkLimits::new(1, 2);
        let line = [
            heavy(1, &[3000, 4000]),
            heavy(2, &[4000]),
            heavy(3, &[5000]),
        ];
        assert_eq!(
            pick_grants(limits, 0, 0, &BTreeSet::new(), &line),
            vec![1, 3],
            "the second slot goes to whoever does not need the port"
        );
        assert!(pick_grants(limits, 0, 1, &BTreeSet::from([4000]), &line[..2]).is_empty());
    }

    #[tokio::test]
    async fn a_port_is_free_again_when_the_last_holder_lets_the_slot_go() {
        let queue = WorkQueue::new(WorkLimits::new(1, 2));
        let holder = queue
            .enqueue_with_ports(WorkKind::Heavy, "a", 1, &[3000])
            .wait()
            .await
            .unwrap();
        let next = queue.enqueue_with_ports(WorkKind::Heavy, "b", 1, &[3000]);
        assert!(!next.is_ready());
        let shared = holder.clone();
        drop(holder);
        assert!(!next.is_ready());
        assert_eq!(queue.running(WorkKind::Heavy), 1);
        drop(shared);
        assert!(next.is_ready());
        // Granted but never taken: the port goes back with the slot.
        drop(next);
        assert!(
            queue
                .enqueue_with_ports(WorkKind::Heavy, "c", 1, &[3000])
                .is_ready()
        );
    }
}
