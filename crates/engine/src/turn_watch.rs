//! Live activity of the agent turns of a feature: what clients are told, how long
//! silence is allowed, one turn at a time per unit of work, and which events are
//! kept.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, IdlePolicy, SessionHandle,
    SupervisedTurn, Supervision, TurnClock, TurnInput, TurnMonitor, TurnState,
};
use kern_core::format_rfc3339_ms;
use protocol::{
    FeatureEventKind, FeatureEventParams, TurnActivityParams, TurnIdleParams, TurnLiveState,
};
use tokio::sync::Mutex as AsyncMutex;

use crate::engine_handle::EngineShared;
use crate::events::{EngineEvents, FeatureNotification};

/// Durable events written together at most. A burst never holds the database long.
const BATCH_LIMIT: usize = 64;

/// What a turn works for: a chat, or a step of a feature.
#[derive(Debug, Clone, Default)]
pub struct TurnOwner {
    pub chat_id: Option<String>,
    pub feature_id: Option<String>,
    pub step_id: Option<String>,
}

fn timestamp(ms: i64) -> String {
    format_rfc3339_ms(ms).unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_owned())
}

pub fn turn_activity_params(clock: &TurnClock, owner: &TurnOwner) -> TurnActivityParams {
    TurnActivityParams {
        turn_id: clock.turn_id.clone(),
        chat_id: owner.chat_id.clone(),
        feature_id: owner.feature_id.clone(),
        step_id: owner.step_id.clone(),
        started_at: timestamp(clock.started_at_ms),
        last_event_at: timestamp(clock.last_event_at_ms),
        elapsed_seconds: clock.elapsed_seconds,
        idle_seconds: clock.idle_seconds,
        state: match clock.state {
            TurnState::Running => TurnLiveState::Running,
            TurnState::Idle => TurnLiveState::Idle,
            TurnState::Finished => TurnLiveState::Finished,
        },
    }
}

pub fn turn_idle_params(clock: &TurnClock, owner: &TurnOwner) -> TurnIdleParams {
    let activity = turn_activity_params(clock, owner);
    TurnIdleParams {
        turn_id: activity.turn_id,
        chat_id: activity.chat_id,
        feature_id: activity.feature_id,
        step_id: activity.step_id,
        started_at: activity.started_at,
        last_event_at: activity.last_event_at,
        elapsed_seconds: activity.elapsed_seconds,
        idle_seconds: activity.idle_seconds,
    }
}

struct FeatureTurnMonitor {
    events: Arc<dyn EngineEvents>,
    owner: TurnOwner,
}

impl TurnMonitor for FeatureTurnMonitor {
    fn activity(&self, clock: &TurnClock) {
        self.events
            .publish(FeatureNotification::TurnActivity(turn_activity_params(
                clock,
                &self.owner,
            )));
    }

    fn idle(&self, clock: &TurnClock) {
        self.events
            .publish(FeatureNotification::TurnIdle(turn_idle_params(
                clock,
                &self.owner,
            )));
    }
}

/// One gate per unit of work, so an attempt starts only after the previous one
/// released its processes.
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnGates(Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>);

impl TurnGates {
    async fn take(&self, key: String) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = match self.0.lock() {
                Ok(gates) => gates,
                Err(poisoned) => poisoned.into_inner(),
            };
            Arc::clone(gates.entry(key).or_default())
        };
        gate.lock_owned().await
    }
}

/// A supervised turn of a feature. Fragments go out live; everything else is
/// stored in order and published with its sequence number.
pub(crate) struct WatchedTurn {
    turn: SupervisedTurn,
    shared: EngineShared,
    feature_id: String,
    pending: Vec<serde_json::Value>,
}

impl WatchedTurn {
    /// `unit` tells apart the sessions of a step that may run side by side.
    pub(crate) async fn start(
        shared: &EngineShared,
        feature_id: &str,
        step_id: &str,
        unit: &str,
        provider: Arc<dyn AgentProvider>,
        session: &SessionHandle,
        input: TurnInput,
    ) -> Result<Self, AgentError> {
        let lease = shared
            .turn_gates
            .take(format!("{feature_id}/{step_id}/{unit}"))
            .await;
        let supervision = Supervision {
            turn_id: ulid::Ulid::generate().to_string(),
            policy: shared.idle_policy_of_feature(feature_id).await,
            monitor: Some(Arc::new(FeatureTurnMonitor {
                events: Arc::clone(&shared.events),
                owner: TurnOwner {
                    chat_id: None,
                    feature_id: Some(feature_id.to_owned()),
                    step_id: Some(step_id.to_owned()),
                },
            })),
            lease: Some(Box::new(lease)),
        };
        Ok(Self {
            turn: SupervisedTurn::start(provider, session, input, supervision).await?,
            shared: shared.clone(),
            feature_id: feature_id.to_owned(),
            pending: Vec::new(),
        })
    }

    /// Cancel safe. Pass what it returns to [`Self::record`].
    pub(crate) async fn next(&mut self) -> Option<Result<AgentEvent, AgentError>> {
        self.turn.next().await
    }

    pub(crate) async fn record(&mut self, event: &AgentEvent) {
        let Ok(payload) = serde_json::to_value(event) else {
            return;
        };
        let payload = self.shared.redactor.redact_json(&payload);
        if matches!(
            event,
            AgentEvent::MessageDelta { .. }
                | AgentEvent::ReasoningDelta { .. }
                | AgentEvent::CommandOutputDelta { .. }
        ) {
            self.flush().await;
            self.publish(None, payload);
            return;
        }
        self.pending.push(payload);
        let waits = matches!(
            event,
            AgentEvent::Request { .. }
                | AgentEvent::TurnCompleted { .. }
                | AgentEvent::TurnFailed { .. }
        );
        if waits || !self.turn.has_ready() || self.pending.len() >= BATCH_LIMIT {
            self.flush().await;
        }
    }

    /// Call when the stream ends without a terminal event.
    pub(crate) async fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let payloads = std::mem::take(&mut self.pending);
        let rows: Vec<(String, String)> = payloads
            .iter()
            .map(|payload| ("agent_event".to_owned(), payload.to_string()))
            .collect();
        let stored = match self
            .shared
            .store
            .append_feature_events(&self.feature_id, &rows)
            .await
        {
            Ok(stored) => stored,
            Err(err) => {
                tracing::warn!(feature_id = %self.feature_id, error = %err, "agent events were not stored");
                Vec::new()
            }
        };
        let mut sequences = stored.into_iter().map(|row| row.seq);
        for payload in payloads {
            self.publish(sequences.next(), payload);
        }
    }

    fn publish(&self, seq: Option<i64>, payload: serde_json::Value) {
        self.shared
            .events
            .publish(FeatureNotification::FeatureEvent(FeatureEventParams {
                feature_id: self.feature_id.clone(),
                seq,
                kind: FeatureEventKind::AgentEvent,
                turn_id: Some(self.turn.turn_id().to_owned()),
                payload,
            }));
    }

    pub(crate) async fn respond(&self, response: AgentRequestResponse) -> Result<(), AgentError> {
        self.turn.respond(response).await
    }

    pub(crate) fn timed_out(&self) -> bool {
        self.turn.timed_out()
    }

    /// Gives up on the turn and waits until its resources are released.
    pub(crate) async fn stop(mut self) {
        self.flush().await;
        self.turn.stop().await;
    }
}

impl EngineShared {
    /// Silence allowed to a turn of this workspace. Read when the turn starts, so
    /// a change applies to the next one.
    pub(crate) async fn idle_policy_of_workspace(&self, workspace_id: &str) -> IdlePolicy {
        if let Some(policy) = self.idle_policy {
            return policy;
        }
        match self.store.get_workspace(workspace_id).await {
            Ok(found) => IdlePolicy::with_timeout(Duration::from_secs(u64::from(
                found.workspace.agent_idle_timeout_seconds,
            ))),
            Err(_) => IdlePolicy::default(),
        }
    }

    async fn idle_policy_of_feature(&self, feature_id: &str) -> IdlePolicy {
        match self.store.get_feature(feature_id).await {
            Ok(feature) => self.idle_policy_of_workspace(&feature.workspace_id).await,
            Err(_) => self.idle_policy.unwrap_or_default(),
        }
    }
}
