use std::str::FromStr;

use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;
use crate::models::{Feature, FeatureEvent, IntervalKind, NewFeature, TimeInterval};

#[derive(Debug, FromRow)]
pub(crate) struct FeatureRow {
    id: String,
    workspace_id: String,
    readable_id: String,
    title: String,
    description: String,
    status: String,
    current_step: Option<String>,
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
    id: String,
    feature_id: String,
    kind: String,
    started_at: String,
    ended_at: Option<String>,
    last_heartbeat_at: Option<String>,
}

impl TryFrom<TimeIntervalRow> for TimeInterval {
    type Error = StoreError;

    fn try_from(row: TimeIntervalRow) -> Result<Self, Self::Error> {
        let kind = IntervalKind::from_str(&row.kind)?;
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

        let mut tx = self.pool().begin().await?;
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

        tx.commit().await?;

        Ok(Feature {
            id,
            workspace_id: input.workspace_id,
            readable_id,
            title: input.title,
            description: input.description,
            status: input.status,
            current_step: input.current_step,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn get_feature(&self, id: &str) -> Result<Feature, StoreError> {
        let row = sqlx::query_as::<_, FeatureRow>(
            "SELECT id, workspace_id, readable_id, title, description,
                    status, current_step, created_at, updated_at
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
                    status, current_step, created_at, updated_at
             FROM features
             WHERE workspace_id = ?
             ORDER BY created_at ASC, id ASC",
        )
        .bind(workspace_id)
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
