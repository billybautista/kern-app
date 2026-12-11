use std::str::FromStr;

use kern_core::{
    ClockInterval, FeatureCommand, FeatureDomainEvent, FeatureState, FeatureStatus, IntervalAction,
    IntervalKind, Redactor, TransitionError, TransitionOutcome, format_rfc3339_ms,
    parse_rfc3339_ms, plan_orphan_recovery, transition as core_transition,
};
use sqlx::{Sqlite, Transaction};

use crate::db::{Store, new_ulid, now_epoch_ms, now_rfc3339};
use crate::error::StoreError;
use crate::features::{FeatureRow, TimeIntervalRow};
use crate::models::{Feature, FeatureEvent, TimeInterval};

#[derive(Debug, Clone)]
pub struct StateTransition {
    pub feature_id: String,
    pub new_status: String,
    pub new_step: Option<String>,
    pub event_kind: String,
    pub event_payload_json: String,
    pub next_interval_kind: Option<IntervalKind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionReceipt {
    pub feature: Feature,
    pub event: FeatureEvent,
    pub opened_interval: Option<TimeInterval>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainTransitionReceipt {
    pub feature: Feature,
    pub events: Vec<FeatureEvent>,
    pub opened_interval: Option<TimeInterval>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanRecoveryRecord {
    pub feature_id: String,
    pub closed_interval_id: String,
    pub closed_at: String,
    pub interrupted_interval_id: String,
    pub event: FeatureEvent,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum FailPoint {
    FeatureUpdate,
    EventInsert,
    CloseInterval,
}

pub(crate) fn map_transition_error(err: TransitionError) -> StoreError {
    match err {
        TransitionError::EmptyStep
        | TransitionError::EmptyTaskId
        | TransitionError::EmptyReason { .. }
        | TransitionError::UnknownStatus(_) => StoreError::InvalidData(err.to_string()),
        TransitionError::TerminalStatus { .. }
        | TransitionError::InvalidTransition { .. }
        | TransitionError::NoPendingHumanTasks
        | TransitionError::PendingHumanTasks { .. }
        | TransitionError::PendingHumanTasksOverflow => StoreError::InvalidState(err.to_string()),
    }
}

fn serialize_event_payload(
    event: &FeatureDomainEvent,
    redactor: Option<&Redactor>,
) -> Result<String, StoreError> {
    let value = serde_json::to_value(event)?;
    let safe_value = match redactor {
        Some(r) => r.redact_json(&value),
        None => value,
    };
    Ok(serde_json::to_string(&safe_value)?)
}

impl Store {
    /// Atomically updates feature state, appends a feature event, and closes
    /// any open time interval (optionally opening a new one) inside a single
    /// SQLite transaction.
    pub async fn record_state_transition(
        &self,
        transition: StateTransition,
    ) -> Result<TransitionReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        match apply_state_transition(
            &mut tx,
            &transition,
            #[cfg(test)]
            None,
        )
        .await
        {
            Ok(receipt) => {
                tx.commit().await?;
                Ok(receipt)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    /// Validates `command` against `kern_core::transition` and atomically persists
    /// the updated feature status/step, domain events, and interval transition
    /// inside a single SQLite transaction using the current UTC timestamp.
    pub async fn apply_feature_command(
        &self,
        feature_id: &str,
        command: FeatureCommand,
        redactor: Option<&Redactor>,
    ) -> Result<DomainTransitionReceipt, StoreError> {
        self.apply_feature_command_at(feature_id, command, now_epoch_ms(), redactor)
            .await
    }

    /// Deterministic variant of [`Self::apply_feature_command`] with an explicit
    /// UTC epoch-millisecond timestamp.
    pub async fn apply_feature_command_at(
        &self,
        feature_id: &str,
        command: FeatureCommand,
        now_ms: i64,
        redactor: Option<&Redactor>,
    ) -> Result<DomainTransitionReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        match apply_feature_command_tx(
            &mut tx,
            feature_id,
            command,
            now_ms,
            redactor,
            #[cfg(test)]
            None,
        )
        .await
        {
            Ok(receipt) => {
                tx.commit().await?;
                Ok(receipt)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    /// Updates `last_heartbeat_at` for every currently open `active` interval.
    /// Returns the number of intervals touched.
    pub async fn touch_active_heartbeats(&self, now_ms: i64) -> Result<u64, StoreError> {
        let now =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let res = sqlx::query(
            "UPDATE time_intervals
             SET last_heartbeat_at = ?
             WHERE kind = 'active' AND ended_at IS NULL",
        )
        .bind(&now)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected())
    }

    /// Converts every orphaned open `active` interval into an `interrupted` interval
    /// starting at `COALESCE(last_heartbeat_at, started_at)` and transitions its feature
    /// to `interrupted` atomically inside a single SQLite transaction.
    pub async fn recover_orphaned_active_intervals(
        &self,
        now_ms: i64,
    ) -> Result<Vec<OrphanRecoveryRecord>, StoreError> {
        let mut tx = self.begin_write().await?;

        let open_active_rows = sqlx::query_as::<_, TimeIntervalRow>(
            "SELECT id, feature_id, kind, started_at, ended_at, last_heartbeat_at
             FROM time_intervals
             WHERE kind = 'active' AND ended_at IS NULL
             ORDER BY started_at ASC, id ASC",
        )
        .fetch_all(&mut *tx)
        .await?;

        let mut records = Vec::with_capacity(open_active_rows.len());

        for row in open_active_rows {
            let started_at_ms = parse_rfc3339_ms(&row.started_at)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?;
            let last_heartbeat_at_ms = match row.last_heartbeat_at.as_deref() {
                Some(ts) => Some(
                    parse_rfc3339_ms(ts).map_err(|err| StoreError::InvalidData(err.to_string()))?,
                ),
                None => None,
            };

            let clock_interval = ClockInterval {
                id: row.id.clone(),
                kind: IntervalKind::Active,
                started_at_ms,
                ended_at_ms: None,
                last_heartbeat_at_ms,
            };
            let effective_recovered_at = now_ms.max(last_heartbeat_at_ms.unwrap_or(started_at_ms));
            let plan = plan_orphan_recovery(&clock_interval, effective_recovered_at)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?;

            let closed_at_str = format_rfc3339_ms(plan.closed_at_ms)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?;
            let recovered_at_str = format_rfc3339_ms(plan.recovered_at_ms)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?;

            let feature = load_feature_tx(&mut tx, &row.feature_id).await?;
            let current_status = FeatureStatus::from_str(&feature.status)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?;
            let pending_tasks = count_pending_human_tasks_tx(&mut tx, &row.feature_id).await?;

            // Validate via pure domain state machine.
            let state = FeatureState {
                status: current_status,
                current_step: feature.current_step.clone(),
                pending_human_tasks: pending_tasks,
            };
            let outcome = core_transition(
                &state,
                FeatureCommand::Interrupt {
                    reason: "daemon_restarted".to_owned(),
                },
            )
            .map_err(map_transition_error)?;

            // Close the orphaned active interval at its last heartbeat (or start).
            sqlx::query("UPDATE time_intervals SET ended_at = ? WHERE id = ?")
                .bind(&closed_at_str)
                .bind(&row.id)
                .execute(&mut *tx)
                .await?;

            // Open the interrupted interval from the exact close timestamp (no overlap, no gap).
            let interrupted_interval_id = new_ulid();
            sqlx::query(
                "INSERT INTO time_intervals (
                    id, feature_id, kind, started_at, ended_at, last_heartbeat_at
                 ) VALUES (?, ?, ?, ?, NULL, NULL)",
            )
            .bind(&interrupted_interval_id)
            .bind(&row.feature_id)
            .bind(IntervalKind::Interrupted.as_str())
            .bind(&closed_at_str)
            .execute(&mut *tx)
            .await?;

            // Update feature status to interrupted.
            sqlx::query("UPDATE features SET status = ?, updated_at = ? WHERE id = ?")
                .bind(outcome.next_state.status.as_str())
                .bind(&recovered_at_str)
                .bind(&row.feature_id)
                .execute(&mut *tx)
                .await?;

            // Append recovery event.
            let next_seq: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM feature_events WHERE feature_id = ?",
            )
            .bind(&row.feature_id)
            .fetch_one(&mut *tx)
            .await?;
            let event_id = new_ulid();
            let payload_json = serde_json::json!({
                "kind": "status_changed",
                "from": current_status.as_str(),
                "to": FeatureStatus::Interrupted.as_str(),
                "reason": "daemon_restarted",
                "closed_interval_id": row.id,
                "closed_at": closed_at_str,
                "interrupted_interval_id": interrupted_interval_id,
            })
            .to_string();
            sqlx::query(
                "INSERT INTO feature_events (id, feature_id, seq, kind, payload_json, created_at)
                 VALUES (?, ?, ?, 'status_changed', ?, ?)",
            )
            .bind(&event_id)
            .bind(&row.feature_id)
            .bind(next_seq)
            .bind(&payload_json)
            .bind(&recovered_at_str)
            .execute(&mut *tx)
            .await?;

            let event = FeatureEvent {
                id: event_id,
                feature_id: row.feature_id.clone(),
                seq: next_seq,
                kind: "status_changed".to_owned(),
                payload_json,
                created_at: recovered_at_str,
            };

            records.push(OrphanRecoveryRecord {
                feature_id: row.feature_id,
                closed_interval_id: row.id,
                closed_at: closed_at_str,
                interrupted_interval_id,
                event,
            });
        }

        tx.commit().await?;
        Ok(records)
    }

    #[cfg(test)]
    async fn record_state_transition_with_failpoint(
        &self,
        transition: StateTransition,
        fail_point: FailPoint,
    ) -> Result<TransitionReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        match apply_state_transition(&mut tx, &transition, Some(fail_point)).await {
            Ok(receipt) => {
                tx.commit().await?;
                Ok(receipt)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    #[cfg(test)]
    async fn apply_feature_command_with_failpoint(
        &self,
        feature_id: &str,
        command: FeatureCommand,
        now_ms: i64,
        fail_point: FailPoint,
    ) -> Result<DomainTransitionReceipt, StoreError> {
        let mut tx = self.begin_write().await?;
        match apply_feature_command_tx(&mut tx, feature_id, command, now_ms, None, Some(fail_point))
            .await
        {
            Ok(receipt) => {
                tx.commit().await?;
                Ok(receipt)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }
}

pub(crate) async fn load_feature_tx(
    tx: &mut Transaction<'_, Sqlite>,
    feature_id: &str,
) -> Result<Feature, StoreError> {
    let row = sqlx::query_as::<_, FeatureRow>(
        "SELECT id, workspace_id, readable_id, title, description,
                status, current_step, workflow_started_at, created_at, updated_at
         FROM features
         WHERE id = ?",
    )
    .bind(feature_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| StoreError::NotFound(format!("feature {feature_id}")))?;
    Ok(Feature::from(row))
}

pub(crate) async fn count_pending_human_tasks_tx(
    tx: &mut Transaction<'_, Sqlite>,
    feature_id: &str,
) -> Result<u32, StoreError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM human_tasks WHERE feature_id = ? AND status = 'pending' AND blocking = 1",
    )
    .bind(feature_id)
    .fetch_one(&mut **tx)
    .await?;
    u32::try_from(count)
        .map_err(|_| StoreError::InvalidData(format!("invalid pending human task count: {count}")))
}

pub(crate) async fn apply_feature_command_tx(
    tx: &mut Transaction<'_, Sqlite>,
    feature_id: &str,
    command: FeatureCommand,
    now_ms: i64,
    redactor: Option<&Redactor>,
    #[cfg(test)] fail_point: Option<FailPoint>,
) -> Result<DomainTransitionReceipt, StoreError> {
    let feature = load_feature_tx(tx, feature_id).await?;
    let current_status = FeatureStatus::from_str(&feature.status)
        .map_err(|err| StoreError::InvalidData(err.to_string()))?;
    let pending_human_tasks = count_pending_human_tasks_tx(tx, feature_id).await?;

    let state = FeatureState {
        status: current_status,
        current_step: feature.current_step.clone(),
        pending_human_tasks,
    };
    let outcome = core_transition(&state, command).map_err(map_transition_error)?;

    let now_str =
        format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;

    // Per spec assumption: cancelling a feature cancels all pending human tasks in the same tx.
    if outcome.next_state.status == FeatureStatus::Cancelled {
        sqlx::query(
            "UPDATE human_tasks
             SET status = 'cancelled', resolved_at = ?
             WHERE feature_id = ? AND status = 'pending'",
        )
        .bind(&now_str)
        .bind(feature_id)
        .execute(&mut **tx)
        .await?;
    }

    apply_domain_outcome_tx(
        tx,
        feature_id,
        &outcome,
        &now_str,
        redactor,
        #[cfg(test)]
        fail_point,
    )
    .await
}

pub(crate) async fn apply_domain_outcome_tx(
    tx: &mut Transaction<'_, Sqlite>,
    feature_id: &str,
    outcome: &TransitionOutcome,
    now: &str,
    redactor: Option<&Redactor>,
    #[cfg(test)] fail_point: Option<FailPoint>,
) -> Result<DomainTransitionReceipt, StoreError> {
    let updated = sqlx::query(
        "UPDATE features
         SET status = ?, current_step = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(outcome.next_state.status.as_str())
    .bind(&outcome.next_state.current_step)
    .bind(now)
    .bind(feature_id)
    .execute(&mut **tx)
    .await?;

    if updated.rows_affected() == 0 {
        return Err(StoreError::NotFound(format!("feature {feature_id}")));
    }

    #[cfg(test)]
    if matches!(fail_point, Some(FailPoint::FeatureUpdate)) {
        return Err(StoreError::InvalidData(
            "injected failure after feature update".to_owned(),
        ));
    }

    let mut next_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM feature_events WHERE feature_id = ?",
    )
    .bind(feature_id)
    .fetch_one(&mut **tx)
    .await?;

    let mut events = Vec::with_capacity(outcome.events.len());
    for domain_event in &outcome.events {
        let event_id = new_ulid();
        let kind = domain_event.event_kind().to_owned();
        let payload_json = serialize_event_payload(domain_event, redactor)?;
        sqlx::query(
            "INSERT INTO feature_events (id, feature_id, seq, kind, payload_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&event_id)
        .bind(feature_id)
        .bind(next_seq)
        .bind(&kind)
        .bind(&payload_json)
        .bind(now)
        .execute(&mut **tx)
        .await?;

        events.push(FeatureEvent {
            id: event_id,
            feature_id: feature_id.to_owned(),
            seq: next_seq,
            kind,
            payload_json,
            created_at: now.to_owned(),
        });
        next_seq += 1;
    }

    #[cfg(test)]
    if matches!(fail_point, Some(FailPoint::EventInsert)) {
        return Err(StoreError::InvalidData(
            "injected failure after event insert".to_owned(),
        ));
    }

    let opened_interval = match outcome.interval_action {
        IntervalAction::Keep => None,
        IntervalAction::Close => {
            sqlx::query(
                "UPDATE time_intervals
                 SET ended_at = ?
                 WHERE feature_id = ? AND ended_at IS NULL",
            )
            .bind(now)
            .bind(feature_id)
            .execute(&mut **tx)
            .await?;

            #[cfg(test)]
            if matches!(fail_point, Some(FailPoint::CloseInterval)) {
                return Err(StoreError::InvalidData(
                    "injected failure after closing interval".to_owned(),
                ));
            }

            None
        }
        IntervalAction::Switch(kind) => {
            sqlx::query(
                "UPDATE time_intervals
                 SET ended_at = ?
                 WHERE feature_id = ? AND ended_at IS NULL",
            )
            .bind(now)
            .bind(feature_id)
            .execute(&mut **tx)
            .await?;

            #[cfg(test)]
            if matches!(fail_point, Some(FailPoint::CloseInterval)) {
                return Err(StoreError::InvalidData(
                    "injected failure after closing interval".to_owned(),
                ));
            }

            let interval_id = new_ulid();
            let heartbeat = if kind == IntervalKind::Active {
                Some(now.to_owned())
            } else {
                None
            };
            sqlx::query(
                "INSERT INTO time_intervals (
                    id, feature_id, kind, started_at, ended_at, last_heartbeat_at
                 ) VALUES (?, ?, ?, ?, NULL, ?)",
            )
            .bind(&interval_id)
            .bind(feature_id)
            .bind(kind.as_str())
            .bind(now)
            .bind(&heartbeat)
            .execute(&mut **tx)
            .await?;

            Some(TimeInterval {
                id: interval_id,
                feature_id: feature_id.to_owned(),
                kind,
                started_at: now.to_owned(),
                ended_at: None,
                last_heartbeat_at: heartbeat,
            })
        }
    };

    let feature = load_feature_tx(tx, feature_id).await?;
    Ok(DomainTransitionReceipt {
        feature,
        events,
        opened_interval,
    })
}

async fn apply_state_transition(
    tx: &mut Transaction<'_, Sqlite>,
    transition: &StateTransition,
    #[cfg(test)] fail_point: Option<FailPoint>,
) -> Result<TransitionReceipt, StoreError> {
    let now = now_rfc3339();

    let updated = sqlx::query(
        "UPDATE features
         SET status = ?, current_step = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&transition.new_status)
    .bind(&transition.new_step)
    .bind(&now)
    .bind(&transition.feature_id)
    .execute(&mut **tx)
    .await?;

    if updated.rows_affected() == 0 {
        return Err(StoreError::NotFound(format!(
            "feature {}",
            transition.feature_id
        )));
    }

    #[cfg(test)]
    if matches!(fail_point, Some(FailPoint::FeatureUpdate)) {
        return Err(StoreError::InvalidData(
            "injected failure after feature update".to_owned(),
        ));
    }

    let next_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM feature_events WHERE feature_id = ?",
    )
    .bind(&transition.feature_id)
    .fetch_one(&mut **tx)
    .await?;

    let event_id = new_ulid();
    sqlx::query(
        "INSERT INTO feature_events (id, feature_id, seq, kind, payload_json, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&event_id)
    .bind(&transition.feature_id)
    .bind(next_seq)
    .bind(&transition.event_kind)
    .bind(&transition.event_payload_json)
    .bind(&now)
    .execute(&mut **tx)
    .await?;

    let event = FeatureEvent {
        id: event_id,
        feature_id: transition.feature_id.clone(),
        seq: next_seq,
        kind: transition.event_kind.clone(),
        payload_json: transition.event_payload_json.clone(),
        created_at: now.clone(),
    };

    #[cfg(test)]
    if matches!(fail_point, Some(FailPoint::EventInsert)) {
        return Err(StoreError::InvalidData(
            "injected failure after event insert".to_owned(),
        ));
    }

    sqlx::query(
        "UPDATE time_intervals
         SET ended_at = ?
         WHERE feature_id = ? AND ended_at IS NULL",
    )
    .bind(&now)
    .bind(&transition.feature_id)
    .execute(&mut **tx)
    .await?;

    #[cfg(test)]
    if matches!(fail_point, Some(FailPoint::CloseInterval)) {
        return Err(StoreError::InvalidData(
            "injected failure after closing interval".to_owned(),
        ));
    }

    let opened_interval = match transition.next_interval_kind {
        Some(kind) => {
            let interval_id = new_ulid();
            sqlx::query(
                "INSERT INTO time_intervals (
                    id, feature_id, kind, started_at, ended_at, last_heartbeat_at
                 ) VALUES (?, ?, ?, ?, NULL, ?)",
            )
            .bind(&interval_id)
            .bind(&transition.feature_id)
            .bind(kind.as_str())
            .bind(&now)
            .bind(&now)
            .execute(&mut **tx)
            .await?;

            Some(TimeInterval {
                id: interval_id,
                feature_id: transition.feature_id.clone(),
                kind,
                started_at: now.clone(),
                ended_at: None,
                last_heartbeat_at: Some(now),
            })
        }
        None => None,
    };

    let feature = load_feature_tx(tx, &transition.feature_id).await?;

    Ok(TransitionReceipt {
        feature,
        event,
        opened_interval,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::{Clock, FakeClock, compute_durations, validate_intervals};

    use super::*;
    use crate::models::{NewFeature, NewWorkspace};

    async fn setup_feature_with_initial_transition(store: &Store) -> Feature {
        let ws = store
            .create_workspace(NewWorkspace {
                name: "Test WS".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;

        let feature = store
            .create_feature(NewFeature {
                workspace_id: ws.id,
                title: "Build persistence".to_owned(),
                description: "SQLite store".to_owned(),
                status: "intake".to_owned(),
                current_step: Some("brief".to_owned()),
            })
            .await
            .unwrap();

        let receipt = store
            .record_state_transition(StateTransition {
                feature_id: feature.id.clone(),
                new_status: "planning".to_owned(),
                new_step: Some("plan".to_owned()),
                event_kind: "state_changed".to_owned(),
                event_payload_json: r#"{"from":"intake","to":"planning"}"#.to_owned(),
                next_interval_kind: Some(IntervalKind::Active),
            })
            .await
            .unwrap();

        assert_eq!(receipt.feature.status, "planning");
        assert_eq!(receipt.event.seq, 1);
        assert!(receipt.opened_interval.is_some());
        receipt.feature
    }

    async fn setup_running_feature(store: &Store, clock: &FakeClock) -> Feature {
        let ws = store
            .create_workspace(NewWorkspace {
                name: "Domain WS".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;
        let (feature, _) = store
            .create_running_feature_at(
                &ws.id,
                "Implement F-08",
                "Core domain",
                "plan",
                clock.now_ms(),
            )
            .await
            .unwrap();
        feature
    }

    fn to_clock_intervals(rows: &[TimeInterval]) -> Vec<ClockInterval> {
        rows.iter()
            .map(|r| ClockInterval {
                id: r.id.clone(),
                kind: r.kind,
                started_at_ms: parse_rfc3339_ms(&r.started_at).unwrap(),
                ended_at_ms: r.ended_at.as_deref().map(|s| parse_rfc3339_ms(s).unwrap()),
                last_heartbeat_at_ms: r
                    .last_heartbeat_at
                    .as_deref()
                    .map(|s| parse_rfc3339_ms(s).unwrap()),
            })
            .collect()
    }

    #[tokio::test]
    async fn atomic_transition_commits_all_three_tables_together() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let feature = setup_feature_with_initial_transition(&store).await;

        let receipt = store
            .record_state_transition(StateTransition {
                feature_id: feature.id.clone(),
                new_status: "waiting_human".to_owned(),
                new_step: Some("approve_plan".to_owned()),
                event_kind: "state_changed".to_owned(),
                event_payload_json: r#"{"from":"planning","to":"waiting_human"}"#.to_owned(),
                next_interval_kind: Some(IntervalKind::HumanWait),
            })
            .await
            .unwrap();

        assert_eq!(receipt.feature.status, "waiting_human");
        assert_eq!(
            receipt.feature.current_step.as_deref(),
            Some("approve_plan")
        );
        assert_eq!(receipt.event.seq, 2);
        assert_eq!(
            receipt.opened_interval.as_ref().map(|i| i.kind),
            Some(IntervalKind::HumanWait)
        );

        let stored = store.get_feature(&feature.id).await.unwrap();
        assert_eq!(stored.status, "waiting_human");

        let events = store.list_feature_events(&feature.id).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[1].seq, 2);

        let intervals = store.list_time_intervals(&feature.id).await.unwrap();
        assert_eq!(intervals.len(), 2);
        assert!(
            intervals[0].ended_at.is_some(),
            "previous interval must be closed"
        );
        assert!(intervals[1].ended_at.is_none(), "new interval must be open");
        assert_eq!(intervals[1].kind, IntervalKind::HumanWait);
    }

    #[tokio::test]
    async fn atomic_transition_rolls_back_all_writes_on_intermediate_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let feature = setup_feature_with_initial_transition(&store).await;

        for fail_point in [
            FailPoint::FeatureUpdate,
            FailPoint::EventInsert,
            FailPoint::CloseInterval,
        ] {
            let result = store
                .record_state_transition_with_failpoint(
                    StateTransition {
                        feature_id: feature.id.clone(),
                        new_status: "developing".to_owned(),
                        new_step: Some("code".to_owned()),
                        event_kind: "state_changed".to_owned(),
                        event_payload_json: r#"{"to":"developing"}"#.to_owned(),
                        next_interval_kind: Some(IntervalKind::ManualPause),
                    },
                    fail_point,
                )
                .await;

            assert!(result.is_err(), "expected failure for {fail_point:?}");

            let stored = store.get_feature(&feature.id).await.unwrap();
            assert_eq!(stored.status, "planning");
            assert_eq!(stored.current_step.as_deref(), Some("plan"));

            let events = store.list_feature_events(&feature.id).await.unwrap();
            assert_eq!(events.len(), 1);

            let intervals = store.list_time_intervals(&feature.id).await.unwrap();
            assert_eq!(intervals.len(), 1);
            assert!(intervals[0].ended_at.is_none());
            assert_eq!(intervals[0].kind, IntervalKind::Active);
        }
    }

    #[tokio::test]
    async fn domain_transition_atomic_commits_and_rolls_back_all_three_tables() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let clock = FakeClock::new(1_700_000_000_000);
        let feature = setup_running_feature(&store, &clock).await;

        // Failure at any intermediate write must roll back feature, events and intervals completely.
        clock.advance_secs(10);
        for fail_point in [
            FailPoint::FeatureUpdate,
            FailPoint::EventInsert,
            FailPoint::CloseInterval,
        ] {
            let res = store
                .apply_feature_command_with_failpoint(
                    &feature.id,
                    FeatureCommand::Pause,
                    clock.now_ms(),
                    fail_point,
                )
                .await;
            assert!(res.is_err(), "expected injected error for {fail_point:?}");

            let stored = store.get_feature(&feature.id).await.unwrap();
            assert_eq!(stored.status, "running");
            assert_eq!(
                store.list_feature_events(&feature.id).await.unwrap().len(),
                1
            );
            let intervals = store.list_time_intervals(&feature.id).await.unwrap();
            assert_eq!(intervals.len(), 1);
            assert!(intervals[0].ended_at.is_none());
            assert_eq!(intervals[0].kind, IntervalKind::Active);
        }

        // Valid transition commits event + status + closed/opened interval atomically.
        let receipt = store
            .apply_feature_command_at(&feature.id, FeatureCommand::Pause, clock.now_ms(), None)
            .await
            .unwrap();
        assert_eq!(receipt.feature.status, "paused");
        assert_eq!(receipt.events.len(), 1);
        assert_eq!(
            receipt.opened_interval.as_ref().map(|i| i.kind),
            Some(IntervalKind::ManualPause)
        );

        let intervals = store.list_time_intervals(&feature.id).await.unwrap();
        assert_eq!(intervals.len(), 2);
        assert_eq!(
            intervals[0].ended_at.as_deref(),
            Some(intervals[1].started_at.as_str())
        );
        assert!(intervals[1].ended_at.is_none());

        // Invalid domain transition is rejected without modifying any table.
        let err = store
            .apply_feature_command_at(&feature.id, FeatureCommand::Complete, clock.now_ms(), None)
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::InvalidState(_)));
        assert_eq!(
            store.list_feature_events(&feature.id).await.unwrap().len(),
            2
        );
    }

    #[tokio::test]
    async fn orphan_recovery_closes_active_at_last_heartbeat_and_opens_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let clock = FakeClock::new(1_700_000_000_000);
        let t0 = clock.now_ms();
        let feature = setup_running_feature(&store, &clock).await;

        // Simulate 3 heartbeats (5 s each -> last heartbeat at t0 + 15 s).
        let t_hb = clock.advance_secs(15);
        let touched = store.touch_active_heartbeats(t_hb).await.unwrap();
        assert_eq!(touched, 1);

        // Also create a second feature with NO heartbeat recorded (NULL last_heartbeat_at).
        let (feature_no_hb, interval_no_hb) = store
            .create_running_feature_at(
                &feature.workspace_id,
                "No heartbeat feature",
                "",
                "plan",
                t0,
            )
            .await
            .unwrap();
        sqlx::query("UPDATE time_intervals SET last_heartbeat_at = NULL WHERE id = ?")
            .bind(&interval_no_hb.id)
            .execute(store.pool())
            .await
            .unwrap();

        // Simulate crash and daemon restart 45 s later (at t0 + 60 s).
        let t_recover = clock.advance_secs(45);
        let recovered = store
            .recover_orphaned_active_intervals(t_recover)
            .await
            .unwrap();
        assert_eq!(recovered.len(), 2);

        // Verify first feature: active closed at last_heartbeat_at (t0 + 15s),
        // interrupted opened at that exact timestamp, feature status = interrupted.
        let f1 = store.get_feature(&feature.id).await.unwrap();
        assert_eq!(f1.status, "interrupted");
        let f1_intervals = store.list_time_intervals(&feature.id).await.unwrap();
        assert_eq!(f1_intervals.len(), 2);
        let expected_hb = format_rfc3339_ms(t_hb).unwrap();
        assert_eq!(f1_intervals[0].kind, IntervalKind::Active);
        assert_eq!(
            f1_intervals[0].ended_at.as_deref(),
            Some(expected_hb.as_str())
        );
        assert_eq!(f1_intervals[1].kind, IntervalKind::Interrupted);
        assert_eq!(f1_intervals[1].started_at, expected_hb);
        assert!(f1_intervals[1].ended_at.is_none());

        let clock_intervals = to_clock_intervals(&f1_intervals);
        validate_intervals(&clock_intervals, false).unwrap();
        let durations = compute_durations(&clock_intervals, t_recover).unwrap();
        assert_eq!(durations.execution_ms, 15_000);
        assert_eq!(durations.elapsed_ms, 60_000);
        assert_eq!(durations.total_ms, 60_000);

        // Verify second feature without heartbeat: closed at started_at (t0).
        let f2 = store.get_feature(&feature_no_hb.id).await.unwrap();
        assert_eq!(f2.status, "interrupted");
        let f2_intervals = store.list_time_intervals(&feature_no_hb.id).await.unwrap();
        let expected_t0 = format_rfc3339_ms(t0).unwrap();
        assert_eq!(
            f2_intervals[0].ended_at.as_deref(),
            Some(expected_t0.as_str())
        );
        assert_eq!(f2_intervals[1].started_at, expected_t0);
        assert_eq!(f2_intervals[1].kind, IntervalKind::Interrupted);

        // Running recovery again is a no-op (no open active intervals remain).
        let second_pass = store
            .recover_orphaned_active_intervals(t_recover + 5_000)
            .await
            .unwrap();
        assert!(second_pass.is_empty());
    }

    #[tokio::test]
    async fn feature_events_are_append_only_but_cascade_on_workspace_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let feature = setup_feature_with_initial_transition(&store).await;
        let events = store.list_feature_events(&feature.id).await.unwrap();
        let event_id = &events[0].id;

        let update_err = sqlx::query("UPDATE feature_events SET kind = 'tampered' WHERE id = ?")
            .bind(event_id)
            .execute(store.pool())
            .await;
        assert!(
            update_err.is_err(),
            "UPDATE on feature_events must be rejected"
        );

        let delete_err = sqlx::query("DELETE FROM feature_events WHERE id = ?")
            .bind(event_id)
            .execute(store.pool())
            .await;
        assert!(
            delete_err.is_err(),
            "direct DELETE on feature_events must be rejected"
        );

        store.delete_workspace(&feature.workspace_id).await.unwrap();
        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM feature_events")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(remaining, 0);
    }
}
