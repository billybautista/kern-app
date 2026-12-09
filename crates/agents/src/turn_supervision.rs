//! Common supervision of one agent turn: how long it has been working, how long
//! it has been silent, and the interruption of a turn that stopped giving signs
//! of life.
//!
//! The clock runs in its own task, so it keeps ticking while the consumer is
//! busy. Deadlines use the monotonic clock; the wall clock only dates the turn.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kern_core::Clock;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout};

use crate::contract::{AgentProvider, AgentRequestResponse, SessionHandle, TurnInput, TurnStream};
use crate::error::{AgentError, ErrorClass};
use crate::events::AgentEvent;
use crate::registry::SystemClock;

/// Silence after which the user is told.
pub const IDLE_WARN_AFTER: Duration = Duration::from_secs(120);
/// Silence after which the turn is interrupted, unless the workspace says otherwise.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(600);

const INTERRUPT_LIMIT: Duration = Duration::from_secs(2);
const CLOSE_LIMIT: Duration = Duration::from_secs(10);
/// How long an abandoned turn has to end by itself before it is interrupted.
const ABANDON_GRACE: Duration = Duration::from_millis(500);
const INTERRUPT_GRACE: Duration = Duration::from_secs(5);

/// Thresholds of the silence of a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdlePolicy {
    pub warn_after: Duration,
    pub timeout: Duration,
    /// How often the counters are published.
    pub tick: Duration,
}

impl IdlePolicy {
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            warn_after: IDLE_WARN_AFTER,
            timeout,
            tick: Duration::from_secs(1),
        }
    }
}

impl Default for IdlePolicy {
    fn default() -> Self {
        Self::with_timeout(DEFAULT_IDLE_TIMEOUT)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    Running,
    Idle,
    Finished,
}

/// The clock of a turn at one instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnClock {
    pub turn_id: String,
    pub started_at_ms: i64,
    pub last_event_at_ms: i64,
    pub elapsed_seconds: u64,
    pub idle_seconds: u64,
    pub state: TurnState,
}

/// Told about the clock of a supervised turn. Must return quickly.
pub trait TurnMonitor: Send + Sync {
    /// At the start, on every tick, when activity returns and once at the end.
    fn activity(&self, clock: &TurnClock);
    /// Once per period of silence.
    fn idle(&self, clock: &TurnClock);
}

/// What a caller asks of the supervision of one turn.
pub struct Supervision {
    /// Identifies one attempt: a retry is another turn.
    pub turn_id: String,
    pub policy: IdlePolicy,
    pub monitor: Option<Arc<dyn TurnMonitor>>,
    /// Held until the turn is over and cleaned up.
    pub lease: Option<Box<dyn Send + Sync>>,
}

impl Supervision {
    pub fn new(turn_id: impl Into<String>, policy: IdlePolicy) -> Self {
        Self {
            turn_id: turn_id.into(),
            policy,
            monitor: None,
            lease: None,
        }
    }
}

/// A turn in flight whose silence is bounded. Dropping it before the end
/// interrupts the turn and releases its lease once it is cleaned up.
pub struct SupervisedTurn {
    events: mpsc::UnboundedReceiver<Result<AgentEvent, AgentError>>,
    answered: mpsc::UnboundedSender<String>,
    provider: Arc<dyn AgentProvider>,
    session: SessionHandle,
    turn_id: String,
    timed_out: Arc<AtomicBool>,
    pump: JoinHandle<()>,
}

impl SupervisedTurn {
    pub async fn start(
        provider: Arc<dyn AgentProvider>,
        session: &SessionHandle,
        input: TurnInput,
        supervision: Supervision,
    ) -> Result<Self, AgentError> {
        let stream = provider.start_turn(session, input).await?;
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (answered_tx, answered_rx) = mpsc::unbounded_channel();
        let timed_out = Arc::new(AtomicBool::new(false));
        let now = Instant::now();
        let pump = Pump {
            seen_activity: stream.activity(),
            stream,
            events: events_tx,
            provider: Arc::clone(&provider),
            session: session.clone(),
            turn_id: supervision.turn_id.clone(),
            policy: supervision.policy,
            monitor: supervision.monitor,
            lease: supervision.lease,
            started: now,
            started_at_ms: SystemClock.now_ms(),
            last_event: now,
            waiting_on: HashSet::new(),
            warned: false,
            finished: false,
            timed_out: Arc::clone(&timed_out),
        };
        Ok(Self {
            events: events_rx,
            answered: answered_tx,
            provider,
            session: session.clone(),
            turn_id: supervision.turn_id,
            timed_out,
            pump: tokio::spawn(pump.run(answered_rx)),
        })
    }

    pub fn turn_id(&self) -> &str {
        &self.turn_id
    }

    /// Next redacted event. Cancel safe.
    pub async fn next(&mut self) -> Option<Result<AgentEvent, AgentError>> {
        self.events.recv().await
    }

    /// Whether another event is already waiting, to write bursts together.
    pub fn has_ready(&self) -> bool {
        !self.events.is_empty()
    }

    /// Answers a request of the agent. Until then its silence does not count.
    pub async fn respond(&self, response: AgentRequestResponse) -> Result<(), AgentError> {
        let request_id = response.request_id.clone();
        let sent = self
            .provider
            .respond_to_request(&self.session, response)
            .await;
        let _ = self.answered.send(request_id);
        sent
    }

    /// True once silence ended the turn. Its session is closed by then.
    pub fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::SeqCst)
    }

    /// Gives up on the turn and waits until its resources are released.
    pub async fn stop(self) {
        let Self { events, pump, .. } = self;
        drop(events);
        let _ = pump.await;
    }
}

struct Pump {
    stream: TurnStream,
    events: mpsc::UnboundedSender<Result<AgentEvent, AgentError>>,
    provider: Arc<dyn AgentProvider>,
    session: SessionHandle,
    turn_id: String,
    policy: IdlePolicy,
    monitor: Option<Arc<dyn TurnMonitor>>,
    lease: Option<Box<dyn Send + Sync>>,
    started: Instant,
    started_at_ms: i64,
    last_event: Instant,
    seen_activity: u64,
    /// Requests the agent made and nobody answered yet.
    waiting_on: HashSet<String>,
    warned: bool,
    finished: bool,
    timed_out: Arc<AtomicBool>,
}

enum Step {
    Answered(Option<String>),
    Abandoned,
    Event(Option<Result<AgentEvent, AgentError>>),
    Tick,
}

impl Pump {
    async fn run(mut self, mut answered: mpsc::UnboundedReceiver<String>) {
        self.publish();
        let mut next_tick = self.started + self.policy.tick;
        let mut answers_open = true;
        loop {
            // Biased: an end that already arrived wins over the idle deadline.
            let step = tokio::select! {
                biased;
                id = answered.recv(), if answers_open => Step::Answered(id),
                item = self.stream.next() => Step::Event(item),
                () = self.events.closed() => Step::Abandoned,
                () = sleep_until(next_tick) => Step::Tick,
            };
            match step {
                Step::Answered(Some(id)) => {
                    if self.waiting_on.remove(&id) && self.waiting_on.is_empty() {
                        self.touch();
                    }
                }
                Step::Answered(None) => answers_open = false,
                Step::Abandoned => return self.abandon().await,
                Step::Event(None) => return self.finish(),
                Step::Event(Some(item)) => {
                    self.seen_activity = self.stream.activity();
                    self.touch();
                    if let Ok(AgentEvent::Request { request_id, .. }) = &item {
                        self.waiting_on.insert(request_id.clone());
                    }
                    let terminal = matches!(
                        item,
                        Ok(AgentEvent::TurnCompleted { .. } | AgentEvent::TurnFailed { .. })
                            | Err(_)
                    );
                    if terminal {
                        // Released first: the consumer may start the next turn at once.
                        self.finish();
                        let _ = self.events.send(item);
                        return;
                    }
                    if self.events.send(item).is_err() {
                        return self.abandon().await;
                    }
                    if Instant::now() >= next_tick {
                        next_tick = Instant::now() + self.policy.tick;
                        self.publish();
                    }
                }
                Step::Tick => {
                    next_tick += self.policy.tick;
                    let activity = self.stream.activity();
                    if activity != self.seen_activity {
                        self.seen_activity = activity;
                        self.touch();
                    }
                    if self.waiting_on.is_empty() {
                        let silent = self.last_event.elapsed();
                        if silent >= self.policy.timeout {
                            return self.expire().await;
                        }
                        if !self.warned && silent >= self.policy.warn_after {
                            self.warned = true;
                            if let Some(monitor) = &self.monitor {
                                monitor.idle(&self.clock(TurnState::Idle));
                            }
                        }
                    }
                    self.publish();
                }
            }
        }
    }

    fn touch(&mut self) {
        self.last_event = Instant::now();
        if self.warned {
            self.warned = false;
            self.publish();
        }
    }

    fn clock(&self, state: TurnState) -> TurnClock {
        let since_start = self.last_event.saturating_duration_since(self.started);
        let silent = if self.waiting_on.is_empty() {
            self.last_event.elapsed()
        } else {
            Duration::ZERO
        };
        TurnClock {
            turn_id: self.turn_id.clone(),
            started_at_ms: self.started_at_ms,
            last_event_at_ms: self
                .started_at_ms
                .saturating_add(i64::try_from(since_start.as_millis()).unwrap_or(i64::MAX)),
            elapsed_seconds: self.started.elapsed().as_secs(),
            idle_seconds: silent.as_secs(),
            state,
        }
    }

    fn publish(&self) {
        if let Some(monitor) = &self.monitor {
            let state = if self.warned {
                TurnState::Idle
            } else {
                TurnState::Running
            };
            monitor.activity(&self.clock(state));
        }
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.finished, true) {
            return;
        }
        self.lease = None;
        if let Some(monitor) = &self.monitor {
            monitor.activity(&self.clock(TurnState::Finished));
        }
    }

    /// Waits for the provider to close the stream, which it does once the turn
    /// left nothing running.
    async fn drained(&mut self, limit: Duration) -> bool {
        let stream = &mut self.stream;
        timeout(limit, async { while stream.next().await.is_some() {} })
            .await
            .is_ok()
    }

    async fn interrupt(&self) {
        let _ = timeout(INTERRUPT_LIMIT, self.provider.interrupt_turn(&self.session)).await;
    }

    async fn close(&self) {
        let _ = timeout(CLOSE_LIMIT, self.provider.close(self.session.clone())).await;
    }

    async fn expire(mut self) {
        self.timed_out.store(true, Ordering::SeqCst);
        self.interrupt().await;
        // A hung CLI ignores the interrupt: closing the session ends its processes.
        self.close().await;
        self.drained(CLOSE_LIMIT).await;
        self.finish();
        let _ = self.events.send(Ok(AgentEvent::TurnFailed {
            error_class: ErrorClass::Transient,
            message: format!(
                "turn timed out after {} s without activity",
                self.policy.timeout.as_secs()
            ),
            reset_at: None,
            exit_code: None,
        }));
    }

    async fn abandon(mut self) {
        if !self.drained(ABANDON_GRACE).await {
            self.interrupt().await;
            if !self.drained(INTERRUPT_GRACE).await {
                self.close().await;
                self.drained(CLOSE_LIMIT).await;
            }
        }
        self.finish();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Mutex;

    use kern_core::Redactor;

    use super::*;
    use crate::contract::{BoxFuture, ProviderCapabilities, ProviderStatus, SessionRequest};
    use crate::events::{AgentRequestKind, RedactedEventSender};

    /// Hands the test the sender of the turn and records what was called.
    #[derive(Default)]
    struct SpyProvider {
        sender: Mutex<Option<RedactedEventSender>>,
        calls: Mutex<Vec<&'static str>>,
    }

    impl SpyProvider {
        fn call(&self, name: &'static str) {
            self.calls.lock().unwrap().push(name);
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }

        async fn emit(&self, event: AgentEvent) {
            let mut sender = self.sender.lock().unwrap().take().unwrap();
            sender.send(event).await.unwrap();
            *self.sender.lock().unwrap() = Some(sender);
        }
    }

    impl AgentProvider for SpyProvider {
        fn id(&self) -> &str {
            "spy"
        }
        fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
            Box::pin(async { Err(AgentError::Cancelled) })
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::default()
        }
        fn open_session(
            &self,
            _request: SessionRequest,
        ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
            Box::pin(async { Err(AgentError::Cancelled) })
        }
        fn resume_session(
            &self,
            _session_id: String,
            _request: SessionRequest,
        ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
            Box::pin(async { Err(AgentError::Cancelled) })
        }
        fn start_turn(
            &self,
            session: &SessionHandle,
            _input: TurnInput,
        ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
            let session = session.id.clone();
            Box::pin(async move {
                let mut slot = self.sender.lock().unwrap();
                if slot.is_some() {
                    return Err(AgentError::TurnAlreadyActive(session));
                }
                let (sender, stream) = RedactedEventSender::channel(Redactor::new(), 16);
                *slot = Some(sender);
                Ok(stream)
            })
        }
        fn steer_turn(
            &self,
            _session: &SessionHandle,
            _message: String,
        ) -> BoxFuture<'_, Result<(), AgentError>> {
            Box::pin(async { Ok(()) })
        }
        fn interrupt_turn(
            &self,
            _session: &SessionHandle,
        ) -> BoxFuture<'_, Result<(), AgentError>> {
            self.call("interrupt");
            Box::pin(async { Ok(()) })
        }
        fn respond_to_request(
            &self,
            _session: &SessionHandle,
            _response: AgentRequestResponse,
        ) -> BoxFuture<'_, Result<(), AgentError>> {
            self.call("respond");
            Box::pin(async { Ok(()) })
        }
        fn close(&self, _session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
            self.call("close");
            self.sender.lock().unwrap().take();
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Default)]
    struct Recorder {
        activity: Mutex<Vec<TurnClock>>,
        idle: Mutex<Vec<TurnClock>>,
    }

    impl TurnMonitor for Recorder {
        fn activity(&self, clock: &TurnClock) {
            self.activity.lock().unwrap().push(clock.clone());
        }
        fn idle(&self, clock: &TurnClock) {
            self.idle.lock().unwrap().push(clock.clone());
        }
    }

    fn session() -> SessionHandle {
        SessionHandle {
            id: "s".to_owned(),
            provider: "spy".to_owned(),
        }
    }

    struct Lease(Arc<AtomicBool>);
    impl Drop for Lease {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    async fn start(
        provider: &Arc<SpyProvider>,
        recorder: &Arc<Recorder>,
    ) -> (SupervisedTurn, Arc<AtomicBool>) {
        let released = Arc::new(AtomicBool::new(false));
        let mut supervision = Supervision::new("turn-1", IdlePolicy::default());
        supervision.monitor = Some(Arc::clone(recorder) as Arc<dyn TurnMonitor>);
        supervision.lease = Some(Box::new(Lease(Arc::clone(&released))));
        let turn = SupervisedTurn::start(
            Arc::clone(provider) as Arc<dyn AgentProvider>,
            &session(),
            TurnInput::new("go"),
            supervision,
        )
        .await
        .unwrap();
        (turn, released)
    }

    async fn advance(seconds: u64) {
        // Lets the pump see each tick before the clock moves on.
        for _ in 0..seconds {
            tokio::time::advance(Duration::from_secs(1)).await;
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
        }
    }

    fn delta() -> AgentEvent {
        AgentEvent::MessageDelta {
            text: "still here. ".to_owned(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn silence_warns_once_per_period_and_then_ends_the_turn() {
        let provider = Arc::new(SpyProvider::default());
        let recorder = Arc::new(Recorder::default());
        let (mut turn, released) = start(&provider, &recorder).await;

        advance(119).await;
        assert!(recorder.idle.lock().unwrap().is_empty());
        advance(30).await;
        assert_eq!(recorder.idle.lock().unwrap().len(), 1);
        assert_eq!(recorder.idle.lock().unwrap()[0].idle_seconds, 120);

        // Activity withdraws the warning and starts a new period.
        provider.emit(delta()).await;
        assert!(matches!(
            turn.next().await,
            Some(Ok(AgentEvent::MessageDelta { .. }))
        ));
        let last = recorder.activity.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.state, TurnState::Running);

        advance(599).await;
        assert_eq!(recorder.idle.lock().unwrap().len(), 2);
        assert!(provider.calls().is_empty());
        advance(2).await;

        let Some(Ok(AgentEvent::TurnFailed { error_class, .. })) = turn.next().await else {
            panic!("expected the timeout failure");
        };
        assert_eq!(error_class, ErrorClass::Transient);
        assert!(turn.next().await.is_none(), "one terminal event only");
        assert_eq!(provider.calls(), ["interrupt", "close"]);
        assert!(turn.timed_out());
        assert!(released.load(Ordering::SeqCst));
        let finished = recorder
            .activity
            .lock()
            .unwrap()
            .iter()
            .filter(|clock| clock.state == TurnState::Finished)
            .count();
        assert_eq!(finished, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_end_that_arrives_with_the_deadline_is_the_only_end() {
        let provider = Arc::new(SpyProvider::default());
        let recorder = Arc::new(Recorder::default());
        let (mut turn, released) = start(&provider, &recorder).await;
        advance(599).await;

        // Both are ready at the next poll of the pump.
        provider
            .emit(AgentEvent::TurnCompleted {
                session_id: "s".to_owned(),
                final_text: "done".to_owned(),
                structured_output: None,
            })
            .await;
        advance(5).await;

        assert!(matches!(
            turn.next().await,
            Some(Ok(AgentEvent::TurnCompleted { .. }))
        ));
        assert!(turn.next().await.is_none());
        assert!(provider.calls().is_empty());
        assert!(!turn.timed_out());
        assert!(released.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn a_pending_request_does_not_count_as_silence() {
        let provider = Arc::new(SpyProvider::default());
        let recorder = Arc::new(Recorder::default());
        let (mut turn, _released) = start(&provider, &recorder).await;
        provider
            .emit(AgentEvent::Request {
                request_id: "r".to_owned(),
                kind: AgentRequestKind::Permission,
                title: "Run".to_owned(),
                details: None,
                payload: serde_json::Value::Null,
            })
            .await;
        assert!(turn.next().await.is_some());

        advance(900).await;
        assert!(recorder.idle.lock().unwrap().is_empty());

        turn.respond(AgentRequestResponse {
            request_id: "r".to_owned(),
            decision: crate::contract::AgentRequestDecision::Approve,
            text: None,
            payload: None,
        })
        .await
        .unwrap();
        advance(119).await;
        assert!(recorder.idle.lock().unwrap().is_empty());
        advance(2).await;
        assert_eq!(recorder.idle.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_turn_is_interrupted_before_its_lease_is_released() {
        let provider = Arc::new(SpyProvider::default());
        let recorder = Arc::new(Recorder::default());
        let (turn, released) = start(&provider, &recorder).await;
        let second = SupervisedTurn::start(
            Arc::clone(&provider) as Arc<dyn AgentProvider>,
            &session(),
            TurnInput::new("again"),
            Supervision::new("turn-2", IdlePolicy::default()),
        )
        .await;
        assert!(matches!(second, Err(AgentError::TurnAlreadyActive(_))));
        assert!(!released.load(Ordering::SeqCst));

        turn.stop().await;
        assert_eq!(provider.calls(), ["interrupt", "close"]);
        assert!(released.load(Ordering::SeqCst));
    }
}
