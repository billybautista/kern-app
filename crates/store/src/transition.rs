use sqlx::{Sqlite, Transaction};

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;
use crate::features::FeatureRow;
use crate::models::{Feature, FeatureEvent, IntervalKind, TimeInterval};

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

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
enum FailPoint {
    FeatureUpdate,
    EventInsert,
    CloseInterval,
}

impl Store {
    /// Atomically updates feature state, appends a feature event, and closes
    /// any open time interval (optionally opening a new one) inside a single
    /// SQLite transaction.
    pub async fn record_state_transition(
        &self,
        transition: StateTransition,
    ) -> Result<TransitionReceipt, StoreError> {
        let mut tx = self.pool().begin().await?;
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

    #[cfg(test)]
    async fn record_state_transition_with_failpoint(
        &self,
        transition: StateTransition,
        fail_point: FailPoint,
    ) -> Result<TransitionReceipt, StoreError> {
        let mut tx = self.pool().begin().await?;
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

    let feature_row = sqlx::query_as::<_, FeatureRow>(
        "SELECT id, workspace_id, readable_id, title, description,
                status, current_step, created_at, updated_at
         FROM features
         WHERE id = ?",
    )
    .bind(&transition.feature_id)
    .fetch_one(&mut **tx)
    .await?;

    Ok(TransitionReceipt {
        feature: Feature::from(feature_row),
        event,
        opened_interval,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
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

            // Feature state is completely untouched.
            let stored = store.get_feature(&feature.id).await.unwrap();
            assert_eq!(stored.status, "planning");
            assert_eq!(stored.current_step.as_deref(), Some("plan"));

            // No new event was committed.
            let events = store.list_feature_events(&feature.id).await.unwrap();
            assert_eq!(events.len(), 1);

            // Original open interval is still open and no second interval exists.
            let intervals = store.list_time_intervals(&feature.id).await.unwrap();
            assert_eq!(intervals.len(), 1);
            assert!(intervals[0].ended_at.is_none());
            assert_eq!(intervals[0].kind, IntervalKind::Active);
        }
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

        // Deleting the owning workspace cascades cleanly.
        store.delete_workspace(&feature.workspace_id).await.unwrap();
        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM feature_events")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(remaining, 0);
    }
}
