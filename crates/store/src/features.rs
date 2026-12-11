use std::str::FromStr;

use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;
use crate::models::{Feature, FeatureEvent, IntervalKind, NewFeature, TimeInterval};
use crate::threads::{TaskTarget, attach_task_tx, task_workspace_tx};

#[derive(Debug, FromRow)]
pub(crate) struct FeatureRow {
    id: String,
    workspace_id: String,
    readable_id: String,
    title: String,
    description: String,
    status: String,
    current_step: Option<String>,
    workflow_started_at: Option<String>,
    created_at: String,
    updated_at: String,
}

impl From<FeatureRow> for Feature {
    fn from(row: FeatureRow) -> Self {
        Feature {
            id: row.id,
            workspace_id: row.workspace_id,
            readable_id: row.readable_id,
            title: row.title,
            description: row.description,
            status: row.status,
            current_step: row.current_step,
            workflow_started_at: row.workflow_started_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, FromRow)]
pub(crate) struct FeatureEventRow {
    id: String,
    feature_id: String,
    seq: i64,
    kind: String,
    payload_json: String,
    created_at: String,
}

impl From<FeatureEventRow> for FeatureEvent {
    fn from(row: FeatureEventRow) -> Self {
        FeatureEvent {
            id: row.id,
            feature_id: row.feature_id,
            seq: row.seq,
            kind: row.kind,
            payload_json: row.payload_json,
            created_at: row.created_at,
        }
    }
}

#[derive(Debug, FromRow)]
pub(crate) struct TimeIntervalRow {
    pub(crate) id: String,
    pub(crate) feature_id: String,
    pub(crate) kind: String,
    pub(crate) started_at: String,
    pub(crate) ended_at: Option<String>,
    pub(crate) last_heartbeat_at: Option<String>,
}

impl TryFrom<TimeIntervalRow> for TimeInterval {
    type Error = StoreError;

    fn try_from(row: TimeIntervalRow) -> Result<Self, Self::Error> {
        let kind = IntervalKind::from_str(&row.kind)
            .map_err(|err| StoreError::InvalidData(err.to_string()))?;
        Ok(TimeInterval {
            id: row.id,
            feature_id: row.feature_id,
            kind,
            started_at: row.started_at,
            ended_at: row.ended_at,
            last_heartbeat_at: row.last_heartbeat_at,
        })
    }
}

impl Store {
    /// Creates a new feature with a globally unique ULID and a per-workspace
    /// monotonic readable ID (`FEAT-001`, `FEAT-002`, ...).
    pub async fn create_feature(&self, input: NewFeature) -> Result<Feature, StoreError> {
        if input.title.trim().is_empty() {
            return Err(StoreError::InvalidData(
                "feature title must not be empty".to_owned(),
            ));
        }

        let mut tx = self.begin_write().await?;
        let now = now_rfc3339();

        let seq: Option<i64> = sqlx::query_scalar(
            "UPDATE workspaces
             SET next_feature_seq = next_feature_seq + 1, updated_at = ?
             WHERE id = ?
             RETURNING next_feature_seq - 1",
        )
        .bind(&now)
        .bind(&input.workspace_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(seq) = seq else {
            let _ = tx.rollback().await;
            return Err(StoreError::NotFound(format!(
                "workspace {}",
                input.workspace_id
            )));
        };

        let id = new_ulid();
        let readable_id = format!("FEAT-{seq:03}");

        sqlx::query(
            "INSERT INTO features (
                id, workspace_id, readable_id, title, description,
                status, current_step, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&input.workspace_id)
        .bind(&readable_id)
        .bind(&input.title)
        .bind(&input.description)
        .bind(&input.status)
        .bind(&input.current_step)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        attach_task_tx(
            &mut tx,
            TaskTarget::Workspace(&input.workspace_id),
            &id,
            &now,
        )
        .await?;

        tx.commit().await?;

        Ok(Feature {
            id,
            workspace_id: input.workspace_id,
            readable_id,
            title: input.title,
            description: input.description,
            status: input.status,
            current_step: input.current_step,
            workflow_started_at: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn get_feature(&self, id: &str) -> Result<Feature, StoreError> {
        let row = sqlx::query_as::<_, FeatureRow>(
            "SELECT id, workspace_id, readable_id, title, description,
                    status, current_step, workflow_started_at, created_at, updated_at
             FROM features
             WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("feature {id}")))?;

        Ok(Feature::from(row))
    }

    pub async fn list_features(&self, workspace_id: &str) -> Result<Vec<Feature>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureRow>(
            "SELECT id, workspace_id, readable_id, title, description,
                    status, current_step, workflow_started_at, created_at, updated_at
             FROM features
             WHERE workspace_id = ?
             ORDER BY created_at ASC, id ASC",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?;

        Ok(rows.into_iter().map(Feature::from).collect())
    }

    pub async fn list_non_terminal_features(&self) -> Result<Vec<Feature>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureRow>(
            "SELECT id, workspace_id, readable_id, title, description,
                    status, current_step, workflow_started_at, created_at, updated_at
             FROM features
             WHERE status NOT IN ('completed', 'failed', 'cancelled')
             ORDER BY created_at ASC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        Ok(rows.into_iter().map(Feature::from).collect())
    }

    pub async fn list_feature_events(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureEvent>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureEventRow>(
            "SELECT id, feature_id, seq, kind, payload_json, created_at
             FROM feature_events
             WHERE feature_id = ?
             ORDER BY seq ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;

        Ok(rows.into_iter().map(FeatureEvent::from).collect())
    }

    /// The payload of the last tool an agent of the feature started, if any.
    pub async fn latest_agent_tool_event(
        &self,
        feature_id: &str,
    ) -> Result<Option<String>, StoreError> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT payload_json
             FROM feature_events
             WHERE feature_id = ?
               AND kind = 'agent_event'
               AND json_extract(payload_json, '$.type') = 'tool_started'
             ORDER BY seq DESC
             LIMIT 1",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(payload,)| payload))
    }

    pub async fn list_time_intervals(
        &self,
        feature_id: &str,
    ) -> Result<Vec<TimeInterval>, StoreError> {
        let rows = sqlx::query_as::<_, TimeIntervalRow>(
            "SELECT id, feature_id, kind, started_at, ended_at, last_heartbeat_at
             FROM time_intervals
             WHERE feature_id = ?
             ORDER BY started_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;

        rows.into_iter().map(TimeInterval::try_from).collect()
    }

    /// Creates a running feature in a new thread of the General project.
    pub async fn create_running_feature_at(
        &self,
        workspace_id: &str,
        title: &str,
        description: &str,
        initial_step: &str,
        now_ms: i64,
    ) -> Result<(Feature, TimeInterval), StoreError> {
        self.create_running_feature_in(
            TaskTarget::Workspace(workspace_id),
            title,
            description,
            initial_step,
            now_ms,
        )
        .await
    }

    /// Creates a new feature in `running` status along with its thread, its initial open
    /// `active` time interval and creation event inside a single transaction.
    pub async fn create_running_feature_in(
        &self,
        target: TaskTarget<'_>,
        title: &str,
        description: &str,
        initial_step: &str,
        now_ms: i64,
    ) -> Result<(Feature, TimeInterval), StoreError> {
        self.create_feature_with_brief(target, title, description, initial_step, now_ms, None)
            .await
    }

    /// Same as [`Self::create_running_feature_in`], with `brief_json` stored as its
    /// first brief version, already approved: the user approved it with the plan.
    pub async fn create_planned_feature_in(
        &self,
        target: TaskTarget<'_>,
        title: &str,
        description: &str,
        initial_step: &str,
        now_ms: i64,
        brief_json: &str,
    ) -> Result<(Feature, TimeInterval), StoreError> {
        self.create_feature_with_brief(
            target,
            title,
            description,
            initial_step,
            now_ms,
            Some(brief_json),
        )
        .await
    }

    async fn create_feature_with_brief(
        &self,
        target: TaskTarget<'_>,
        title: &str,
        description: &str,
        initial_step: &str,
        now_ms: i64,
        approved_brief: Option<&str>,
    ) -> Result<(Feature, TimeInterval), StoreError> {
        if title.trim().is_empty() {
            return Err(StoreError::InvalidData(
                "feature title must not be empty".to_owned(),
            ));
        }
        if initial_step.trim().is_empty() {
            return Err(StoreError::InvalidData(
                "initial step must not be empty".to_owned(),
            ));
        }

        let now = kern_core::format_rfc3339_ms(now_ms)
            .map_err(|err| StoreError::InvalidData(err.to_string()))?;

        let mut tx = self.begin_write().await?;
        let workspace_id = task_workspace_tx(&mut tx, target).await?;

        let seq: Option<i64> = sqlx::query_scalar(
            "UPDATE workspaces
             SET next_feature_seq = next_feature_seq + 1, updated_at = ?
             WHERE id = ?
             RETURNING next_feature_seq - 1",
        )
        .bind(&now)
        .bind(&workspace_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(seq) = seq else {
            let _ = tx.rollback().await;
            return Err(StoreError::NotFound(format!("workspace {workspace_id}")));
        };

        let feature_id = new_ulid();
        let readable_id = format!("FEAT-{seq:03}");
        let status = kern_core::FeatureStatus::Running.as_str().to_owned();

        sqlx::query(
            "INSERT INTO features (
                id, workspace_id, readable_id, title, description,
                status, current_step, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&feature_id)
        .bind(&workspace_id)
        .bind(&readable_id)
        .bind(title)
        .bind(description)
        .bind(&status)
        .bind(initial_step)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        attach_task_tx(&mut tx, target, &feature_id, &now).await?;

        let event_id = new_ulid();
        let payload = serde_json::json!({
            "status": status,
            "step": initial_step,
        })
        .to_string();
        sqlx::query(
            "INSERT INTO feature_events (id, feature_id, seq, kind, payload_json, created_at)
             VALUES (?, ?, 1, 'feature_started', ?, ?)",
        )
        .bind(&event_id)
        .bind(&feature_id)
        .bind(&payload)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        if let Some(brief_json) = approved_brief {
            sqlx::query(
                "INSERT INTO feature_briefs (id, feature_id, version, brief_json, created_at, approved_at)
                 VALUES (?, ?, 1, ?, ?, ?)",
            )
            .bind(new_ulid())
            .bind(&feature_id)
            .bind(brief_json)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }

        let interval_id = new_ulid();
        sqlx::query(
            "INSERT INTO time_intervals (
                id, feature_id, kind, started_at, ended_at, last_heartbeat_at
             ) VALUES (?, ?, ?, ?, NULL, ?)",
        )
        .bind(&interval_id)
        .bind(&feature_id)
        .bind(IntervalKind::Active.as_str())
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        let feature = Feature {
            id: feature_id.clone(),
            workspace_id,
            readable_id,
            title: title.to_owned(),
            description: description.to_owned(),
            status,
            current_step: Some(initial_step.to_owned()),
            workflow_started_at: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let interval = TimeInterval {
            id: interval_id,
            feature_id,
            kind: IntervalKind::Active,
            started_at: now.clone(),
            ended_at: None,
            last_heartbeat_at: Some(now),
        };
        Ok((feature, interval))
    }

    /// Appends a single event to `feature_events` with the next monotonic sequence number.
    pub async fn append_feature_event(
        &self,
        feature_id: &str,
        kind: &str,
        payload_json: &str,
        created_at: Option<&str>,
    ) -> Result<FeatureEvent, StoreError> {
        let mut tx = self.begin_write().await?;
        let now = created_at.map_or_else(now_rfc3339, str::to_owned);
        let ev = append_feature_event_tx(&mut tx, feature_id, kind, payload_json, &now).await?;
        tx.commit().await?;
        Ok(ev)
    }

    /// Appends `(kind, payload_json)` events in one transaction, in the given order.
    pub async fn append_feature_events(
        &self,
        feature_id: &str,
        events: &[(String, String)],
    ) -> Result<Vec<FeatureEvent>, StoreError> {
        if events.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_write().await?;
        let now = now_rfc3339();
        let mut records = Vec::with_capacity(events.len());
        for (kind, payload_json) in events {
            records.push(
                append_feature_event_tx(&mut tx, feature_id, kind, payload_json, &now).await?,
            );
        }
        tx.commit().await?;
        Ok(records)
    }
}

pub(crate) async fn append_feature_event_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    kind: &str,
    payload_json: &str,
    now: &str,
) -> Result<FeatureEvent, StoreError> {
    let exists: Option<String> = sqlx::query_scalar("SELECT id FROM features WHERE id = ?")
        .bind(feature_id)
        .fetch_optional(&mut **tx)
        .await?;
    if exists.is_none() {
        return Err(StoreError::NotFound(format!("feature {feature_id}")));
    }

    let next_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM feature_events WHERE feature_id = ?",
    )
    .bind(feature_id)
    .fetch_one(&mut **tx)
    .await?;

    let event_id = new_ulid();
    sqlx::query(
        "INSERT INTO feature_events (id, feature_id, seq, kind, payload_json, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&event_id)
    .bind(feature_id)
    .bind(next_seq)
    .bind(kind)
    .bind(payload_json)
    .bind(now)
    .execute(&mut **tx)
    .await?;

    Ok(FeatureEvent {
        id: event_id,
        feature_id: feature_id.to_owned(),
        seq: next_seq,
        kind: kind.to_owned(),
        payload_json: payload_json.to_owned(),
        created_at: now.to_owned(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::models::NewWorkspace;

    #[tokio::test]
    async fn readable_ids_are_sequential_and_independent_per_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

        let w1 = store
            .create_workspace(NewWorkspace {
                name: "Workspace One".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;

        let w2 = store
            .create_workspace(NewWorkspace {
                name: "Workspace Two".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;

        let mk = |ws: &str, title: &str| NewFeature {
            workspace_id: ws.to_owned(),
            title: title.to_owned(),
            description: String::new(),
            status: "intake".to_owned(),
            current_step: None,
        };

        let f1_1 = store.create_feature(mk(&w1.id, "A1")).await.unwrap();
        let f2_1 = store.create_feature(mk(&w2.id, "B1")).await.unwrap();
        let f1_2 = store.create_feature(mk(&w1.id, "A2")).await.unwrap();
        let f2_2 = store.create_feature(mk(&w2.id, "B2")).await.unwrap();
        let f1_3 = store.create_feature(mk(&w1.id, "A3")).await.unwrap();

        assert_eq!(f1_1.readable_id, "FEAT-001");
        assert_eq!(f1_2.readable_id, "FEAT-002");
        assert_eq!(f1_3.readable_id, "FEAT-003");
        assert_eq!(f2_1.readable_id, "FEAT-001");
        assert_eq!(f2_2.readable_id, "FEAT-002");

        let ulids: HashSet<String> = [f1_1.id, f1_2.id, f1_3.id, f2_1.id, f2_2.id]
            .into_iter()
            .collect();
        assert_eq!(ulids.len(), 5);
        for id in &ulids {
            assert!(id.parse::<ulid::Ulid>().is_ok(), "invalid ULID: {id}");
        }
    }
}
