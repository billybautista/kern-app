//! Repository for `feature_worktrees` (migration 0003).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeState {
    Active,
    Removed,
    Kept,
}

impl WorktreeState {
    pub const fn as_str(self) -> &'static str {
        match self {
            WorktreeState::Active => "active",
            WorktreeState::Removed => "removed",
            WorktreeState::Kept => "kept",
        }
    }
}

impl fmt::Display for WorktreeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorktreeState {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(WorktreeState::Active),
            "removed" => Ok(WorktreeState::Removed),
            "kept" => Ok(WorktreeState::Kept),
            other => Err(StoreError::InvalidData(format!(
                "unknown worktree state: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureWorktreeRecord {
    pub id: String,
    pub feature_id: String,
    pub repo_id: String,
    pub path: String,
    pub branch: String,
    pub base_branch: String,
    pub base_sha: String,
    pub manifest_fingerprint: String,
    pub state: WorktreeState,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpsertFeatureWorktree {
    pub feature_id: String,
    pub repo_id: String,
    pub path: String,
    pub branch: String,
    pub base_branch: String,
    pub base_sha: String,
    pub manifest_fingerprint: String,
    pub state: WorktreeState,
}

#[derive(Debug, FromRow)]
struct FeatureWorktreeRow {
    id: String,
    feature_id: String,
    repo_id: String,
    path: String,
    branch: String,
    base_branch: String,
    base_sha: String,
    manifest_fingerprint: String,
    state: String,
    created_at: String,
    updated_at: String,
}

impl TryFrom<FeatureWorktreeRow> for FeatureWorktreeRecord {
    type Error = StoreError;

    fn try_from(row: FeatureWorktreeRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            repo_id: row.repo_id,
            path: row.path,
            branch: row.branch,
            base_branch: row.base_branch,
            base_sha: row.base_sha,
            manifest_fingerprint: row.manifest_fingerprint,
            state: WorktreeState::from_str(&row.state)?,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

impl Store {
    /// Idempotently inserts or updates a worktree record keyed by `(feature_id, repo_id)`.
    pub async fn upsert_feature_worktree(
        &self,
        input: UpsertFeatureWorktree,
    ) -> Result<FeatureWorktreeRecord, StoreError> {
        let now = now_rfc3339();
        let id = new_ulid();
        sqlx::query(
            "INSERT INTO feature_worktrees (
                id, feature_id, repo_id, path, branch, base_branch, base_sha,
                manifest_fingerprint, state, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, repo_id) DO UPDATE SET
                path = excluded.path,
                branch = excluded.branch,
                base_branch = excluded.base_branch,
                base_sha = excluded.base_sha,
                manifest_fingerprint = excluded.manifest_fingerprint,
                state = excluded.state,
                updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(&input.feature_id)
        .bind(&input.repo_id)
        .bind(&input.path)
        .bind(&input.branch)
        .bind(&input.base_branch)
        .bind(&input.base_sha)
        .bind(&input.manifest_fingerprint)
        .bind(input.state.as_str())
        .bind(&now)
        .bind(&now)
        .execute(self.pool())
        .await?;

        self.get_feature_worktree(&input.feature_id, &input.repo_id)
            .await?
            .ok_or_else(|| {
                StoreError::NotFound(format!("worktree {}/{}", input.feature_id, input.repo_id))
            })
    }

    pub async fn get_feature_worktree(
        &self,
        feature_id: &str,
        repo_id: &str,
    ) -> Result<Option<FeatureWorktreeRecord>, StoreError> {
        let row = sqlx::query_as::<_, FeatureWorktreeRow>(
            "SELECT id, feature_id, repo_id, path, branch, base_branch, base_sha,
                    manifest_fingerprint, state, created_at, updated_at
             FROM feature_worktrees
             WHERE feature_id = ? AND repo_id = ?",
        )
        .bind(feature_id)
        .bind(repo_id)
        .fetch_optional(self.pool())
        .await?;

        row.map(FeatureWorktreeRecord::try_from).transpose()
    }

    pub async fn list_feature_worktrees(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureWorktreeRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureWorktreeRow>(
            "SELECT id, feature_id, repo_id, path, branch, base_branch, base_sha,
                    manifest_fingerprint, state, created_at, updated_at
             FROM feature_worktrees
             WHERE feature_id = ?
             ORDER BY created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;

        rows.into_iter()
            .map(FeatureWorktreeRecord::try_from)
            .collect()
    }

    pub async fn update_feature_worktree_state(
        &self,
        feature_id: &str,
        repo_id: &str,
        state: WorktreeState,
    ) -> Result<(), StoreError> {
        let now = now_rfc3339();
        sqlx::query(
            "UPDATE feature_worktrees SET state = ?, updated_at = ?
             WHERE feature_id = ? AND repo_id = ?",
        )
        .bind(state.as_str())
        .bind(&now)
        .bind(feature_id)
        .bind(repo_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }
}
