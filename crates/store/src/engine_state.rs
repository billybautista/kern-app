//! Repositories for migration 0005 (`feature_workflows`, `feature_attachments`,
//! `feature_steps`, `feature_step_cycles`, `agent_sessions`, `feature_briefs`,
//! `feature_brief_messages`).

use std::collections::BTreeMap;
use std::str::FromStr;

use kern_core::{
    FeatureCommand, FeatureState, FeatureStatus, Redactor, format_rfc3339_ms,
    transition as core_transition,
};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_epoch_ms, now_rfc3339};
use crate::error::StoreError;
use crate::transition::{
    DomainTransitionReceipt, apply_domain_outcome_tx, count_pending_human_tasks_tx,
    load_feature_tx, map_transition_error,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureWorkflowRecord {
    pub feature_id: String,
    pub name: String,
    pub source: String,
    pub yaml: String,
    pub model_json: String,
    pub applied_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Link,
    File,
}

impl AttachmentKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Image => "image",
            AttachmentKind::Link => "link",
            AttachmentKind::File => "file",
        }
    }
}

impl FromStr for AttachmentKind {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "image" => Ok(AttachmentKind::Image),
            "link" => Ok(AttachmentKind::Link),
            "file" => Ok(AttachmentKind::File),
            other => Err(StoreError::InvalidData(format!(
                "unknown attachment kind: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureAttachmentRecord {
    pub id: String,
    pub feature_id: String,
    pub kind: AttachmentKind,
    pub name: String,
    pub location: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFeatureAttachment {
    pub kind: AttachmentKind,
    pub name: String,
    pub location: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

impl StepStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            StepStatus::Pending => "pending",
            StepStatus::Running => "running",
            StepStatus::Done => "done",
            StepStatus::Failed => "failed",
            StepStatus::Skipped => "skipped",
        }
    }
}

impl FromStr for StepStatus {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(StepStatus::Pending),
            "running" => Ok(StepStatus::Running),
            "done" => Ok(StepStatus::Done),
            "failed" => Ok(StepStatus::Failed),
            "skipped" => Ok(StepStatus::Skipped),
            other => Err(StoreError::InvalidData(format!(
                "unknown step status: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureStepRecord {
    pub id: String,
    pub feature_id: String,
    pub step_index: i64,
    pub step_id: String,
    pub cycle: u32,
    /// Empty for the visible cycle. Escalation and delivery revisions use their own key.
    pub execution_key: String,
    pub status: StepStatus,
    pub output_json: Option<String>,
    pub findings_json: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpsertFeatureStep {
    pub feature_id: String,
    pub step_index: i64,
    pub step_id: String,
    pub cycle: u32,
    pub execution_key: String,
    pub status: StepStatus,
    pub output_json: Option<String>,
    pub findings_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionRecord {
    pub id: String,
    pub feature_id: String,
    pub step_id: String,
    pub agent_id: String,
    pub repo_id: String,
    pub provider: String,
    pub session_id: String,
    pub status: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureBriefRecord {
    pub id: String,
    pub feature_id: String,
    pub version: u32,
    pub brief_json: String,
    pub created_at: String,
    pub approved_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureBriefMessageRecord {
    pub id: String,
    pub feature_id: String,
    pub version: u32,
    pub role: String,
    pub text: String,
    pub created_at: String,
    /// Human Task that accepted this adjustment, when the text came from one.
    pub source_task_id: Option<String>,
    /// Brief version produced from this adjustment. `None` means it is still pending.
    pub consumed_by_version: Option<u32>,
}

#[derive(Debug, FromRow)]
struct FeatureWorkflowRow {
    feature_id: String,
    name: String,
    source: String,
    yaml: String,
    model_json: String,
    applied_at: String,
}

impl From<FeatureWorkflowRow> for FeatureWorkflowRecord {
    fn from(r: FeatureWorkflowRow) -> Self {
        Self {
            feature_id: r.feature_id,
            name: r.name,
            source: r.source,
            yaml: r.yaml,
            model_json: r.model_json,
            applied_at: r.applied_at,
        }
    }
}

#[derive(Debug, FromRow)]
struct FeatureAttachmentRow {
    id: String,
    feature_id: String,
    kind: String,
    name: String,
    location: String,
    created_at: String,
}

impl TryFrom<FeatureAttachmentRow> for FeatureAttachmentRecord {
    type Error = StoreError;

    fn try_from(r: FeatureAttachmentRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: r.id,
            feature_id: r.feature_id,
            kind: AttachmentKind::from_str(&r.kind)?,
            name: r.name,
            location: r.location,
            created_at: r.created_at,
        })
    }
}

#[derive(Debug, FromRow)]
pub(crate) struct FeatureStepRow {
    id: String,
    feature_id: String,
    step_index: i64,
    step_id: String,
    cycle: i64,
    execution_key: String,
    status: String,
    output_json: Option<String>,
    findings_json: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
}

impl TryFrom<FeatureStepRow> for FeatureStepRecord {
    type Error = StoreError;

    fn try_from(r: FeatureStepRow) -> Result<Self, Self::Error> {
        let cycle = u32::try_from(r.cycle)
            .map_err(|_| StoreError::InvalidData(format!("invalid step cycle: {}", r.cycle)))?;
        Ok(Self {
            id: r.id,
            feature_id: r.feature_id,
            step_index: r.step_index,
            step_id: r.step_id,
            cycle,
            execution_key: r.execution_key,
            status: StepStatus::from_str(&r.status)?,
            output_json: r.output_json,
            findings_json: r.findings_json,
            started_at: r.started_at,
            finished_at: r.finished_at,
        })
    }
}

#[derive(Debug, FromRow)]
struct AgentSessionRow {
    id: String,
    feature_id: String,
    step_id: String,
    agent_id: String,
    repo_id: String,
    provider: String,
    session_id: String,
    status: String,
    updated_at: String,
}

impl From<AgentSessionRow> for AgentSessionRecord {
    fn from(r: AgentSessionRow) -> Self {
        Self {
            id: r.id,
            feature_id: r.feature_id,
            step_id: r.step_id,
            agent_id: r.agent_id,
            repo_id: r.repo_id,
            provider: r.provider,
            session_id: r.session_id,
            status: r.status,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, FromRow)]
pub(crate) struct FeatureBriefRow {
    id: String,
    feature_id: String,
    version: i64,
    brief_json: String,
    created_at: String,
    approved_at: Option<String>,
}

impl TryFrom<FeatureBriefRow> for FeatureBriefRecord {
    type Error = StoreError;

    fn try_from(r: FeatureBriefRow) -> Result<Self, Self::Error> {
        let version = u32::try_from(r.version).map_err(|_| {
            StoreError::InvalidData(format!("invalid brief version: {}", r.version))
        })?;
        Ok(Self {
            id: r.id,
            feature_id: r.feature_id,
            version,
            brief_json: r.brief_json,
            created_at: r.created_at,
            approved_at: r.approved_at,
        })
    }
}

#[derive(Debug, FromRow)]
pub(crate) struct FeatureBriefMessageRow {
    id: String,
    feature_id: String,
    version: i64,
    role: String,
    text: String,
    created_at: String,
    source_task_id: Option<String>,
    consumed_by_version: Option<i64>,
}

impl TryFrom<FeatureBriefMessageRow> for FeatureBriefMessageRecord {
    type Error = StoreError;

    fn try_from(r: FeatureBriefMessageRow) -> Result<Self, Self::Error> {
        let version = u32::try_from(r.version).unwrap_or(0);
        let consumed_by_version = match r.consumed_by_version {
            Some(value) => Some(u32::try_from(value).map_err(|_| {
                StoreError::InvalidData(format!("invalid consumed brief version: {value}"))
            })?),
            None => None,
        };
        Ok(Self {
            id: r.id,
            feature_id: r.feature_id,
            version,
            role: r.role,
            text: r.text,
            created_at: r.created_at,
            source_task_id: r.source_task_id,
            consumed_by_version,
        })
    }
}

impl Store {
    // --- Workflows ---

    pub async fn save_feature_workflow(
        &self,
        feature_id: &str,
        name: &str,
        source: &str,
        yaml: &str,
        model_json: &str,
    ) -> Result<FeatureWorkflowRecord, StoreError> {
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO feature_workflows (feature_id, name, source, yaml, model_json, applied_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id) DO UPDATE SET
                name = excluded.name,
                source = excluded.source,
                yaml = excluded.yaml,
                model_json = excluded.model_json,
                applied_at = excluded.applied_at",
        )
        .bind(feature_id)
        .bind(name)
        .bind(source)
        .bind(yaml)
        .bind(model_json)
        .bind(&now)
        .execute(self.pool())
        .await?;

        Ok(FeatureWorkflowRecord {
            feature_id: feature_id.to_owned(),
            name: name.to_owned(),
            source: source.to_owned(),
            yaml: yaml.to_owned(),
            model_json: model_json.to_owned(),
            applied_at: now,
        })
    }

    pub async fn get_feature_workflow(
        &self,
        feature_id: &str,
    ) -> Result<Option<FeatureWorkflowRecord>, StoreError> {
        let row = sqlx::query_as::<_, FeatureWorkflowRow>(
            "SELECT feature_id, name, source, yaml, model_json, applied_at
             FROM feature_workflows
             WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(FeatureWorkflowRecord::from))
    }

    // --- Attachments ---

    pub async fn add_feature_attachments(
        &self,
        feature_id: &str,
        attachments: &[NewFeatureAttachment],
    ) -> Result<Vec<FeatureAttachmentRecord>, StoreError> {
        if attachments.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_write().await?;
        let now = now_rfc3339();
        let mut out = Vec::with_capacity(attachments.len());
        for att in attachments {
            let id = new_ulid();
            sqlx::query(
                "INSERT INTO feature_attachments (id, feature_id, kind, name, location, created_at)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(feature_id)
            .bind(att.kind.as_str())
            .bind(&att.name)
            .bind(&att.location)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            out.push(FeatureAttachmentRecord {
                id,
                feature_id: feature_id.to_owned(),
                kind: att.kind,
                name: att.name.clone(),
                location: att.location.clone(),
                created_at: now.clone(),
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    pub async fn list_feature_attachments(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureAttachmentRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureAttachmentRow>(
            "SELECT id, feature_id, kind, name, location, created_at
             FROM feature_attachments
             WHERE feature_id = ?
             ORDER BY created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(FeatureAttachmentRecord::try_from)
            .collect()
    }

    // --- Steps / checkpoints ---

    pub async fn upsert_feature_step(
        &self,
        input: UpsertFeatureStep,
    ) -> Result<FeatureStepRecord, StoreError> {
        let now = now_rfc3339();
        let id = new_ulid();
        let started_at = if matches!(
            input.status,
            StepStatus::Running | StepStatus::Done | StepStatus::Failed
        ) {
            Some(now.clone())
        } else {
            None
        };
        let finished_at = if matches!(
            input.status,
            StepStatus::Done | StepStatus::Failed | StepStatus::Skipped
        ) {
            Some(now.clone())
        } else {
            None
        };

        sqlx::query(
            "INSERT INTO feature_steps (
                id, feature_id, step_index, step_id, cycle, execution_key, status,
                output_json, findings_json, started_at, finished_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, step_id, cycle, execution_key) DO UPDATE SET
                step_index = excluded.step_index,
                status = excluded.status,
                output_json = COALESCE(excluded.output_json, feature_steps.output_json),
                findings_json = COALESCE(excluded.findings_json, feature_steps.findings_json),
                started_at = COALESCE(feature_steps.started_at, excluded.started_at),
                finished_at = COALESCE(excluded.finished_at, feature_steps.finished_at)",
        )
        .bind(&id)
        .bind(&input.feature_id)
        .bind(input.step_index)
        .bind(&input.step_id)
        .bind(i64::from(input.cycle))
        .bind(&input.execution_key)
        .bind(input.status.as_str())
        .bind(&input.output_json)
        .bind(&input.findings_json)
        .bind(&started_at)
        .bind(&finished_at)
        .execute(self.pool())
        .await?;

        self.get_feature_step_scoped(
            &input.feature_id,
            &input.step_id,
            input.cycle,
            &input.execution_key,
        )
        .await?
        .ok_or_else(|| {
            StoreError::NotFound(format!(
                "step {}/{}/{}",
                input.feature_id, input.step_id, input.cycle
            ))
        })
    }

    /// Atomically persists a step checkpoint AND applies an optional [`FeatureCommand`]
    /// in the same SQLite transaction (guaranteeing event + state + checkpoint consistency).
    pub async fn checkpoint_step_with_command(
        &self,
        input: UpsertFeatureStep,
        command: Option<FeatureCommand>,
        redactor: Option<&Redactor>,
    ) -> Result<(FeatureStepRecord, Option<DomainTransitionReceipt>), StoreError> {
        let now_ms = now_epoch_ms();
        let now_str =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;

        let mut tx = self.begin_write().await?;
        let id = new_ulid();
        let started_at = if matches!(
            input.status,
            StepStatus::Running | StepStatus::Done | StepStatus::Failed
        ) {
            Some(now_str.clone())
        } else {
            None
        };
        let finished_at = if matches!(
            input.status,
            StepStatus::Done | StepStatus::Failed | StepStatus::Skipped
        ) {
            Some(now_str.clone())
        } else {
            None
        };

        sqlx::query(
            "INSERT INTO feature_steps (
                id, feature_id, step_index, step_id, cycle, execution_key, status,
                output_json, findings_json, started_at, finished_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, step_id, cycle, execution_key) DO UPDATE SET
                step_index = excluded.step_index,
                status = excluded.status,
                output_json = COALESCE(excluded.output_json, feature_steps.output_json),
                findings_json = COALESCE(excluded.findings_json, feature_steps.findings_json),
                started_at = COALESCE(feature_steps.started_at, excluded.started_at),
                finished_at = COALESCE(excluded.finished_at, feature_steps.finished_at)",
        )
        .bind(&id)
        .bind(&input.feature_id)
        .bind(input.step_index)
        .bind(&input.step_id)
        .bind(i64::from(input.cycle))
        .bind(&input.execution_key)
        .bind(input.status.as_str())
        .bind(&input.output_json)
        .bind(&input.findings_json)
        .bind(&started_at)
        .bind(&finished_at)
        .execute(&mut *tx)
        .await?;

        let receipt = if let Some(cmd) = command {
            let feature = load_feature_tx(&mut tx, &input.feature_id).await?;
            let current_status = FeatureStatus::from_str(&feature.status)
                .map_err(|err| StoreError::InvalidData(err.to_string()))?;
            let pending = count_pending_human_tasks_tx(&mut tx, &input.feature_id).await?;
            let state = FeatureState {
                status: current_status,
                current_step: feature.current_step.clone(),
                pending_human_tasks: pending,
            };
            let outcome = core_transition(&state, cmd).map_err(map_transition_error)?;
            Some(
                apply_domain_outcome_tx(
                    &mut tx,
                    &input.feature_id,
                    &outcome,
                    &now_str,
                    redactor,
                    #[cfg(test)]
                    None,
                )
                .await?,
            )
        } else {
            None
        };

        let row = sqlx::query_as::<_, FeatureStepRow>(
            "SELECT id, feature_id, step_index, step_id, cycle, execution_key, status,
                    output_json, findings_json, started_at, finished_at
             FROM feature_steps
             WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?",
        )
        .bind(&input.feature_id)
        .bind(&input.step_id)
        .bind(i64::from(input.cycle))
        .bind(&input.execution_key)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok((FeatureStepRecord::try_from(row)?, receipt))
    }

    pub async fn get_feature_step(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
    ) -> Result<Option<FeatureStepRecord>, StoreError> {
        self.get_feature_step_scoped(feature_id, step_id, cycle, "")
            .await
    }

    pub async fn get_feature_step_scoped(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
        execution_key: &str,
    ) -> Result<Option<FeatureStepRecord>, StoreError> {
        let row = sqlx::query_as::<_, FeatureStepRow>(
            "SELECT id, feature_id, step_index, step_id, cycle, execution_key, status,
                    output_json, findings_json, started_at, finished_at
             FROM feature_steps
             WHERE feature_id = ? AND step_id = ? AND cycle = ? AND execution_key = ?",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .bind(execution_key)
        .fetch_optional(self.pool())
        .await?;
        row.map(FeatureStepRecord::try_from).transpose()
    }

    pub async fn list_feature_steps(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureStepRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureStepRow>(
            "SELECT id, feature_id, step_index, step_id, cycle, execution_key, status,
                    output_json, findings_json, started_at, finished_at
             FROM feature_steps
             WHERE feature_id = ?
             ORDER BY step_index ASC, cycle ASC, execution_key ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(FeatureStepRecord::try_from).collect()
    }

    // --- Step failure cycles ---

    pub async fn increment_step_cycle(
        &self,
        feature_id: &str,
        step_id: &str,
    ) -> Result<u32, StoreError> {
        let count: i64 = sqlx::query_scalar(
            "INSERT INTO feature_step_cycles (feature_id, step_id, count)
             VALUES (?, ?, 1)
             ON CONFLICT(feature_id, step_id) DO UPDATE SET
                count = feature_step_cycles.count + 1
             RETURNING count",
        )
        .bind(feature_id)
        .bind(step_id)
        .fetch_one(self.pool())
        .await?;
        u32::try_from(count)
            .map_err(|_| StoreError::InvalidData(format!("cycle overflow: {count}")))
    }

    pub async fn get_step_cycles(
        &self,
        feature_id: &str,
    ) -> Result<BTreeMap<String, u32>, StoreError> {
        let rows: Vec<(String, i64)> =
            sqlx::query_as("SELECT step_id, count FROM feature_step_cycles WHERE feature_id = ?")
                .bind(feature_id)
                .fetch_all(self.pool())
                .await?;
        let mut map = BTreeMap::new();
        for (step_id, count) in rows {
            map.insert(step_id, u32::try_from(count).unwrap_or(0));
        }
        Ok(map)
    }

    // --- Agent sessions ---

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_agent_session(
        &self,
        feature_id: &str,
        step_id: &str,
        agent_id: &str,
        repo_id: &str,
        provider: &str,
        session_id: &str,
        status: &str,
    ) -> Result<AgentSessionRecord, StoreError> {
        let id = new_ulid();
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO agent_sessions (
                id, feature_id, step_id, agent_id, repo_id, provider, session_id, status, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, agent_id, repo_id) DO UPDATE SET
                step_id = excluded.step_id,
                provider = excluded.provider,
                session_id = excluded.session_id,
                status = excluded.status,
                updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(feature_id)
        .bind(step_id)
        .bind(agent_id)
        .bind(repo_id)
        .bind(provider)
        .bind(session_id)
        .bind(status)
        .bind(&now)
        .execute(self.pool())
        .await?;

        self.get_agent_session(feature_id, agent_id, repo_id)
            .await?
            .ok_or_else(|| {
                StoreError::NotFound(format!("agent session {feature_id}/{agent_id}/{repo_id}"))
            })
    }

    pub async fn get_agent_session(
        &self,
        feature_id: &str,
        agent_id: &str,
        repo_id: &str,
    ) -> Result<Option<AgentSessionRecord>, StoreError> {
        let row = sqlx::query_as::<_, AgentSessionRow>(
            "SELECT id, feature_id, step_id, agent_id, repo_id, provider, session_id, status, updated_at
             FROM agent_sessions
             WHERE feature_id = ? AND agent_id = ? AND repo_id = ?",
        )
        .bind(feature_id)
        .bind(agent_id)
        .bind(repo_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(AgentSessionRecord::from))
    }

    pub async fn list_agent_sessions(
        &self,
        feature_id: &str,
    ) -> Result<Vec<AgentSessionRecord>, StoreError> {
        let rows = sqlx::query_as::<_, AgentSessionRow>(
            "SELECT id, feature_id, step_id, agent_id, repo_id, provider, session_id, status, updated_at
             FROM agent_sessions
             WHERE feature_id = ?
             ORDER BY updated_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(AgentSessionRecord::from).collect())
    }

    // --- Briefs ---

    pub async fn create_feature_brief(
        &self,
        feature_id: &str,
        brief_json: &str,
    ) -> Result<FeatureBriefRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let next_ver: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM feature_briefs WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_one(&mut *tx)
        .await?;
        let id = new_ulid();
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO feature_briefs (id, feature_id, version, brief_json, created_at, approved_at)
             VALUES (?, ?, ?, ?, ?, NULL)",
        )
        .bind(&id)
        .bind(feature_id)
        .bind(next_ver)
        .bind(brief_json)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let version = u32::try_from(next_ver)
            .map_err(|_| StoreError::InvalidData(format!("invalid brief version: {next_ver}")))?;
        Ok(FeatureBriefRecord {
            id,
            feature_id: feature_id.to_owned(),
            version,
            brief_json: brief_json.to_owned(),
            created_at: now,
            approved_at: None,
        })
    }

    pub async fn get_feature_brief(
        &self,
        feature_id: &str,
        version: Option<u32>,
    ) -> Result<Option<FeatureBriefRecord>, StoreError> {
        let row = match version {
            Some(ver) => {
                sqlx::query_as::<_, FeatureBriefRow>(
                    "SELECT id, feature_id, version, brief_json, created_at, approved_at
                     FROM feature_briefs
                     WHERE feature_id = ? AND version = ?",
                )
                .bind(feature_id)
                .bind(i64::from(ver))
                .fetch_optional(self.pool())
                .await?
            }
            None => {
                sqlx::query_as::<_, FeatureBriefRow>(
                    "SELECT id, feature_id, version, brief_json, created_at, approved_at
                     FROM feature_briefs
                     WHERE feature_id = ?
                     ORDER BY version DESC
                     LIMIT 1",
                )
                .bind(feature_id)
                .fetch_optional(self.pool())
                .await?
            }
        };
        row.map(FeatureBriefRecord::try_from).transpose()
    }

    pub async fn list_feature_briefs(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureBriefRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureBriefRow>(
            "SELECT id, feature_id, version, brief_json, created_at, approved_at
             FROM feature_briefs
             WHERE feature_id = ?
             ORDER BY version ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(FeatureBriefRecord::try_from).collect()
    }

    pub async fn approve_feature_brief(
        &self,
        feature_id: &str,
        version: u32,
    ) -> Result<FeatureBriefRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let latest: Option<i64> =
            sqlx::query_scalar("SELECT MAX(version) FROM feature_briefs WHERE feature_id = ?")
                .bind(feature_id)
                .fetch_one(&mut *tx)
                .await?;

        let Some(latest_ver) = latest else {
            return Err(StoreError::NotFound(format!(
                "brief for feature {feature_id}"
            )));
        };
        if i64::from(version) != latest_ver {
            return Err(StoreError::BriefVersionStale(format!(
                "brief version {version} is stale; latest version is {latest_ver}"
            )));
        }

        let now = now_rfc3339();
        sqlx::query(
            "UPDATE feature_briefs SET approved_at = ?
             WHERE feature_id = ? AND version = ?",
        )
        .bind(&now)
        .bind(feature_id)
        .bind(i64::from(version))
        .execute(&mut *tx)
        .await?;

        let row = sqlx::query_as::<_, FeatureBriefRow>(
            "SELECT id, feature_id, version, brief_json, created_at, approved_at
             FROM feature_briefs
             WHERE feature_id = ? AND version = ?",
        )
        .bind(feature_id)
        .bind(i64::from(version))
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        FeatureBriefRecord::try_from(row)
    }

    pub async fn add_feature_brief_message(
        &self,
        feature_id: &str,
        version: u32,
        role: &str,
        text: &str,
    ) -> Result<FeatureBriefMessageRecord, StoreError> {
        let id = new_ulid();
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO feature_brief_messages (id, feature_id, version, role, text, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(feature_id)
        .bind(i64::from(version))
        .bind(role)
        .bind(text)
        .bind(&now)
        .execute(self.pool())
        .await?;
        Ok(FeatureBriefMessageRecord {
            id,
            feature_id: feature_id.to_owned(),
            version,
            role: role.to_owned(),
            text: text.to_owned(),
            created_at: now,
            source_task_id: None,
            consumed_by_version: None,
        })
    }

    pub async fn list_feature_brief_messages(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureBriefMessageRecord>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureBriefMessageRow>(
            "SELECT id, feature_id, version, role, text, created_at,
                    source_task_id, consumed_by_version
             FROM feature_brief_messages
             WHERE feature_id = ?
             ORDER BY created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(FeatureBriefMessageRecord::try_from)
            .collect()
    }

    /// Persists the pre-step checkout snapshots for `(feature_id, step_id, cycle)`
    /// if none exist yet, and returns the persisted JSON baseline (preserving any
    /// pre-existing baseline across pauses or daemon restarts).
    pub async fn save_checkout_snapshots_if_absent(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
        snapshots_json: &str,
    ) -> Result<String, StoreError> {
        let mut tx = self.begin_write().await?;
        let now = now_rfc3339();
        sqlx::query(
            "INSERT OR IGNORE INTO feature_checkout_snapshots (
                feature_id, step_id, cycle, snapshots_json, captured_at
             ) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .bind(snapshots_json)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let stored: String = sqlx::query_scalar(
            "SELECT snapshots_json
             FROM feature_checkout_snapshots
             WHERE feature_id = ? AND step_id = ? AND cycle = ?",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(stored)
    }

    pub async fn get_checkout_snapshots(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
    ) -> Result<Option<String>, StoreError> {
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT snapshots_json
             FROM feature_checkout_snapshots
             WHERE feature_id = ? AND step_id = ? AND cycle = ?",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .fetch_optional(self.pool())
        .await?;
        Ok(stored)
    }

    pub async fn delete_checkout_snapshots(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM feature_checkout_snapshots
             WHERE feature_id = ? AND step_id = ? AND cycle = ?",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .execute(self.pool())
        .await?;
        Ok(())
    }
}
