use std::str::FromStr;

use kern_core::{
    FeatureCommand, FeatureState, FeatureStatus, HumanTask, HumanTaskError, HumanTaskKind,
    HumanTaskOption, HumanTaskResponse, HumanTaskStatus, Redactor, format_rfc3339_ms,
    parse_rfc3339_ms, transition as core_transition, validate_human_task_response,
    validate_new_human_task,
};
use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_epoch_ms};
use crate::error::StoreError;
use crate::models::{Feature, TimeInterval};
use crate::transition::{
    apply_domain_outcome_tx, count_pending_human_tasks_tx, load_feature_tx, map_transition_error,
};

#[derive(Debug, Clone, PartialEq)]
pub struct HumanTaskRecord {
    pub id: String,
    pub feature_id: String,
    pub step: String,
    pub logical_key: Option<String>,
    pub kind: HumanTaskKind,
    pub title: String,
    pub instructions_md: String,
    pub options: Vec<HumanTaskOption>,
    pub expected_response: String,
    pub status: HumanTaskStatus,
    pub response: Option<HumanTaskResponse>,
    pub created_at: String,
    pub resolved_at: Option<String>,
    /// `false` for a task that waits on the side: its feature goes on.
    pub blocking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHumanTask {
    pub feature_id: String,
    pub step: String,
    pub kind: HumanTaskKind,
    pub title: String,
    pub instructions_md: String,
    pub options: Vec<HumanTaskOption>,
    pub expected_response: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboxFilter {
    pub workspace_id: Option<String>,
    pub feature_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateHumanTaskReceipt {
    pub task: HumanTaskRecord,
    pub feature: Feature,
    pub opened_interval: Option<TimeInterval>,
    pub pending_count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RespondHumanTaskReceipt {
    pub task: HumanTaskRecord,
    pub feature: Feature,
    pub feature_status: FeatureStatus,
    pub remaining_pending_tasks: u32,
    pub opened_interval: Option<TimeInterval>,
}

#[derive(Debug, FromRow)]
pub(crate) struct HumanTaskRow {
    id: String,
    feature_id: String,
    step: String,
    logical_key: Option<String>,
    kind: String,
    title: String,
    instructions_md: String,
    options_json: String,
    expected_response: String,
    status: String,
    response_json: Option<String>,
    created_at: String,
    resolved_at: Option<String>,
    blocking: bool,
}

impl TryFrom<HumanTaskRow> for HumanTaskRecord {
    type Error = StoreError;

    fn try_from(row: HumanTaskRow) -> Result<Self, Self::Error> {
        let kind = HumanTaskKind::from_str(&row.kind)
            .map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let status = HumanTaskStatus::from_str(&row.status)
            .map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let options: Vec<HumanTaskOption> = serde_json::from_str(&row.options_json)?;
        let response: Option<HumanTaskResponse> = match row.response_json {
            Some(ref json) => Some(serde_json::from_str(json)?),
            None => None,
        };
        Ok(HumanTaskRecord {
            id: row.id,
            feature_id: row.feature_id,
            step: row.step,
            logical_key: row.logical_key,
            kind,
            title: row.title,
            instructions_md: row.instructions_md,
            options,
            expected_response: row.expected_response,
            status,
            response,
            created_at: row.created_at,
            resolved_at: row.resolved_at,
            blocking: row.blocking,
        })
    }
}

fn record_to_domain(record: &HumanTaskRecord) -> Result<HumanTask, StoreError> {
    let created_at_ms = parse_rfc3339_ms(&record.created_at)
        .map_err(|err| StoreError::InvalidData(err.to_string()))?;
    let resolved_at_ms = match record.resolved_at.as_deref() {
        Some(ts) => {
            Some(parse_rfc3339_ms(ts).map_err(|err| StoreError::InvalidData(err.to_string()))?)
        }
        None => None,
    };
    Ok(HumanTask {
        id: record.id.clone(),
        feature_id: record.feature_id.clone(),
        step: record.step.clone(),
        kind: record.kind,
        title: record.title.clone(),
        instructions_md: record.instructions_md.clone(),
        options: record.options.clone(),
        expected_response: record.expected_response.clone(),
        status: record.status,
        response: record.response.clone(),
        created_at_ms,
        resolved_at_ms,
    })
}

fn map_human_task_error(err: HumanTaskError) -> StoreError {
    match err {
        HumanTaskError::AlreadyResolved { .. } | HumanTaskError::AlreadyCancelled { .. } => {
            StoreError::InvalidState(err.to_string())
        }
        HumanTaskError::UnknownKind(_)
        | HumanTaskError::UnknownStatus(_)
        | HumanTaskError::EmptyTitle
        | HumanTaskError::EmptyStep
        | HumanTaskError::EmptyOptionField
        | HumanTaskError::DuplicateOptionId { .. }
        | HumanTaskError::EmptyResponse
        | HumanTaskError::InvalidOption { .. } => StoreError::InvalidData(err.to_string()),
    }
}

fn redact_new_task(input: NewHumanTask, redactor: Option<&Redactor>) -> NewHumanTask {
    let Some(r) = redactor else {
        return input;
    };
    NewHumanTask {
        feature_id: input.feature_id,
        step: input.step,
        kind: input.kind,
        title: r.redact(&input.title),
        instructions_md: r.redact(&input.instructions_md),
        options: input
            .options
            .into_iter()
            .map(|opt| HumanTaskOption {
                id: opt.id,
                label: r.redact(&opt.label),
                description: opt.description.map(|d| r.redact(&d)),
            })
            .collect(),
        expected_response: r.redact(&input.expected_response),
    }
}

fn redact_response(response: HumanTaskResponse, redactor: Option<&Redactor>) -> HumanTaskResponse {
    let Some(r) = redactor else {
        return response;
    };
    HumanTaskResponse {
        selected_option: response.selected_option,
        text: response.text.map(|t| r.redact(&t)),
        data: response.data.map(|v| r.redact_json(&v)),
    }
}

impl Store {
    /// Creates a pending Human Task, transitions the feature to `waiting_for_user`
    /// and switches the clock to `human_wait` (when transitioning from `running`)
    /// inside a single SQLite transaction.
    pub async fn create_human_task(
        &self,
        input: NewHumanTask,
        redactor: Option<&Redactor>,
    ) -> Result<CreateHumanTaskReceipt, StoreError> {
        self.create_human_task_with_key_at(input, None, now_epoch_ms(), redactor)
            .await
    }

    /// Creates a pending Human Task bound to an optional `logical_key` for
    /// idempotent recovery across restarts and cycles.
    pub async fn create_human_task_with_key(
        &self,
        input: NewHumanTask,
        logical_key: Option<&str>,
        redactor: Option<&Redactor>,
    ) -> Result<CreateHumanTaskReceipt, StoreError> {
        self.create_human_task_with_key_at(input, logical_key, now_epoch_ms(), redactor)
            .await
    }

    /// Deterministic variant of [`Self::create_human_task`] with explicit UTC epoch ms.
    pub async fn create_human_task_at(
        &self,
        input: NewHumanTask,
        now_ms: i64,
        redactor: Option<&Redactor>,
    ) -> Result<CreateHumanTaskReceipt, StoreError> {
        self.create_human_task_with_key_at(input, None, now_ms, redactor)
            .await
    }

    /// Deterministic variant of [`Self::create_human_task_with_key`] with explicit UTC epoch ms.
    pub async fn create_human_task_with_key_at(
        &self,
        input: NewHumanTask,
        logical_key: Option<&str>,
        now_ms: i64,
        redactor: Option<&Redactor>,
    ) -> Result<CreateHumanTaskReceipt, StoreError> {
        let now_str =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let receipt =
            create_human_task_tx(&mut tx, input, logical_key, &now_str, redactor, true).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    /// Creates a pending Human Task that does not stop its feature: the
    /// feature's status, pending count and clock stay as they are.
    pub async fn create_side_task_with_key(
        &self,
        input: NewHumanTask,
        logical_key: &str,
        redactor: Option<&Redactor>,
    ) -> Result<CreateHumanTaskReceipt, StoreError> {
        let now_str = format_rfc3339_ms(now_epoch_ms())
            .map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let receipt =
            create_human_task_tx(&mut tx, input, Some(logical_key), &now_str, redactor, false)
                .await?;
        tx.commit().await?;
        Ok(receipt)
    }

    /// Pending tasks of `feature_id` that wait on the side.
    pub async fn list_pending_side_tasks(
        &self,
        feature_id: &str,
    ) -> Result<Vec<HumanTaskRecord>, StoreError> {
        let rows = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE feature_id = ? AND status = 'pending' AND blocking = 0
             ORDER BY created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(HumanTaskRecord::try_from).collect()
    }

    /// Resolves a pending Human Task with `response` and, if it was the last pending
    /// task on the feature, returns the feature to `running` and `active` in the
    /// same SQLite transaction.
    pub async fn respond_human_task(
        &self,
        task_id: &str,
        response: HumanTaskResponse,
        redactor: Option<&Redactor>,
    ) -> Result<RespondHumanTaskReceipt, StoreError> {
        self.respond_human_task_at(task_id, response, now_epoch_ms(), redactor)
            .await
    }

    /// Deterministic variant of [`Self::respond_human_task`] with explicit UTC epoch ms.
    pub async fn respond_human_task_at(
        &self,
        task_id: &str,
        response: HumanTaskResponse,
        now_ms: i64,
        redactor: Option<&Redactor>,
    ) -> Result<RespondHumanTaskReceipt, StoreError> {
        let now_str =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let receipt = respond_human_task_tx(&mut tx, task_id, response, &now_str, redactor).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn get_human_task(&self, task_id: &str) -> Result<HumanTaskRecord, StoreError> {
        let row = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE id = ?",
        )
        .bind(task_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("human task {task_id}")))?;

        HumanTaskRecord::try_from(row)
    }

    /// Lists pending Human Tasks ordered from oldest to newest (`created_at ASC, id ASC`).
    pub async fn list_inbox(
        &self,
        filter: InboxFilter,
    ) -> Result<Vec<HumanTaskRecord>, StoreError> {
        let rows = match (filter.workspace_id, filter.feature_id) {
            (Some(workspace_id), Some(feature_id)) => {
                sqlx::query_as::<_, HumanTaskRow>(
                    "SELECT t.id, t.feature_id, t.step, t.logical_key, t.kind, t.title, t.instructions_md,
                            t.options_json, t.expected_response, t.status, t.response_json,
                            t.created_at, t.resolved_at
                     FROM human_tasks t
                     INNER JOIN features f ON f.id = t.feature_id
                     WHERE t.status = 'pending' AND f.workspace_id = ? AND t.feature_id = ?
                     ORDER BY t.created_at ASC, t.id ASC",
                )
                .bind(workspace_id)
                .bind(feature_id)
                .fetch_all(self.pool())
                .await?
            }
            (Some(workspace_id), None) => {
                sqlx::query_as::<_, HumanTaskRow>(
                    "SELECT t.id, t.feature_id, t.step, t.logical_key, t.kind, t.title, t.instructions_md,
                            t.options_json, t.expected_response, t.status, t.response_json,
                            t.created_at, t.resolved_at
                     FROM human_tasks t
                     INNER JOIN features f ON f.id = t.feature_id
                     WHERE t.status = 'pending' AND f.workspace_id = ?
                     ORDER BY t.created_at ASC, t.id ASC",
                )
                .bind(workspace_id)
                .fetch_all(self.pool())
                .await?
            }
            (None, Some(feature_id)) => {
                sqlx::query_as::<_, HumanTaskRow>(
                    "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                            options_json, expected_response, status, response_json,
                            created_at, resolved_at, blocking
                     FROM human_tasks
                     WHERE status = 'pending' AND feature_id = ?
                     ORDER BY created_at ASC, id ASC",
                )
                .bind(feature_id)
                .fetch_all(self.pool())
                .await?
            }
            (None, None) => {
                sqlx::query_as::<_, HumanTaskRow>(
                    "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                            options_json, expected_response, status, response_json,
                            created_at, resolved_at, blocking
                     FROM human_tasks
                     WHERE status = 'pending'
                     ORDER BY created_at ASC, id ASC",
                )
                .fetch_all(self.pool())
                .await?
            }
        };

        rows.into_iter().map(HumanTaskRecord::try_from).collect()
    }

    /// Cancels a pending Human Task inside a single SQLite transaction.
    ///
    /// When the feature is in `waiting_for_user`, applies `ResolveHumanTask`
    /// through the domain state machine so cancelling the last pending task
    /// returns the feature to `running` and `active` atomically.
    pub async fn cancel_human_task(
        &self,
        task_id: &str,
        redactor: Option<&Redactor>,
    ) -> Result<RespondHumanTaskReceipt, StoreError> {
        self.cancel_human_task_at(task_id, now_epoch_ms(), redactor)
            .await
    }

    /// Deterministic variant of [`Self::cancel_human_task`] with explicit UTC epoch ms.
    pub async fn cancel_human_task_at(
        &self,
        task_id: &str,
        now_ms: i64,
        redactor: Option<&Redactor>,
    ) -> Result<RespondHumanTaskReceipt, StoreError> {
        let now_str =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;

        let mut tx = self.begin_write().await?;
        let receipt = cancel_human_task_tx(&mut tx, task_id, &now_str, redactor).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    /// Finds the oldest pending Human Task matching `(feature_id, step)` for idempotent reuse.
    pub async fn find_pending_task(
        &self,
        feature_id: &str,
        step: &str,
    ) -> Result<Option<HumanTaskRecord>, StoreError> {
        let row = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE feature_id = ? AND step = ? AND status = 'pending' AND blocking = 1
             ORDER BY created_at ASC, id ASC
             LIMIT 1",
        )
        .bind(feature_id)
        .bind(step)
        .fetch_optional(self.pool())
        .await?;

        row.map(HumanTaskRecord::try_from).transpose()
    }

    /// Finds the latest non-cancelled (`pending` or `resolved`) Human Task matching
    /// `(feature_id, logical_key)` so restarts reuse both pending waits and already-resolved
    /// approvals/questions without creating duplicate tasks.
    pub async fn find_task_by_logical_key(
        &self,
        feature_id: &str,
        logical_key: &str,
    ) -> Result<Option<HumanTaskRecord>, StoreError> {
        let row = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE feature_id = ? AND logical_key = ? AND status IN ('pending', 'resolved')
             ORDER BY created_at DESC, id DESC
             LIMIT 1",
        )
        .bind(feature_id)
        .bind(logical_key)
        .fetch_optional(self.pool())
        .await?;

        row.map(HumanTaskRecord::try_from).transpose()
    }

    /// Lists all pending Human Tasks of a specific kind for `feature_id`.
    pub async fn list_pending_tasks_by_kind(
        &self,
        feature_id: &str,
        kind: HumanTaskKind,
    ) -> Result<Vec<HumanTaskRecord>, StoreError> {
        let rows = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE feature_id = ? AND kind = ? AND status = 'pending'
             ORDER BY created_at ASC, id ASC",
        )
        .bind(feature_id)
        .bind(kind.as_str())
        .fetch_all(self.pool())
        .await?;

        rows.into_iter().map(HumanTaskRecord::try_from).collect()
    }

    /// Inserts a `technical_block` Human Task for an already-blocked feature
    /// without altering the feature's `blocked` status or `tech_blocked` interval.
    pub async fn create_technical_block_task(
        &self,
        feature_id: &str,
        step: &str,
        title: &str,
        instructions_md: &str,
        redactor: Option<&Redactor>,
    ) -> Result<HumanTaskRecord, StoreError> {
        let now_ms = now_epoch_ms();
        let now_str =
            format_rfc3339_ms(now_ms).map_err(|err| StoreError::InvalidData(err.to_string()))?;
        let mut tx = self.begin_write().await?;
        let record = insert_technical_block_task_tx(
            &mut tx,
            feature_id,
            step,
            None,
            title,
            instructions_md,
            &now_str,
            redactor,
        )
        .await?;
        tx.commit().await?;
        Ok(record)
    }
}

pub(crate) async fn create_human_task_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    input: NewHumanTask,
    logical_key: Option<&str>,
    now_str: &str,
    redactor: Option<&Redactor>,
    blocking: bool,
) -> Result<CreateHumanTaskReceipt, StoreError> {
    validate_new_human_task(&input.step, &input.title, &input.options)
        .map_err(map_human_task_error)?;
    let input = redact_new_task(input, redactor);

    if let Some(key) = logical_key
        && let Some(existing_row) = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE feature_id = ? AND logical_key = ? AND status = 'pending'
             LIMIT 1",
        )
        .bind(&input.feature_id)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?
    {
        let existing_task = HumanTaskRecord::try_from(existing_row)?;
        let feature = load_feature_tx(tx, &input.feature_id).await?;
        let pending_count = count_pending_human_tasks_tx(tx, &input.feature_id).await?;
        return Ok(CreateHumanTaskReceipt {
            task: existing_task,
            feature,
            opened_interval: None,
            pending_count,
        });
    }

    let feature = load_feature_tx(tx, &input.feature_id).await?;
    let current_status = FeatureStatus::from_str(&feature.status)
        .map_err(|err| StoreError::InvalidData(err.to_string()))?;
    let pending_before = count_pending_human_tasks_tx(tx, &input.feature_id).await?;

    let task_id = new_ulid();
    let state = FeatureState {
        status: current_status,
        current_step: feature.current_step.clone(),
        pending_human_tasks: pending_before,
    };
    // A side task is only for a feature that is going on.
    if !blocking && current_status != FeatureStatus::Running {
        return Err(StoreError::InvalidState(format!(
            "a side task needs a running feature, not '{}'",
            feature.status
        )));
    }
    let outcome = if blocking {
        Some(
            core_transition(
                &state,
                FeatureCommand::OpenHumanTask {
                    task_id: task_id.clone(),
                },
            )
            .map_err(map_transition_error)?,
        )
    } else {
        None
    };

    let options_json = serde_json::to_string(&input.options)?;
    sqlx::query(
        "INSERT INTO human_tasks (
            id, feature_id, step, logical_key, kind, title, instructions_md,
            options_json, expected_response, status, response_json,
            created_at, resolved_at, blocking
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', NULL, ?, NULL, ?)",
    )
    .bind(&task_id)
    .bind(&input.feature_id)
    .bind(&input.step)
    .bind(logical_key)
    .bind(input.kind.as_str())
    .bind(&input.title)
    .bind(&input.instructions_md)
    .bind(&options_json)
    .bind(&input.expected_response)
    .bind(now_str)
    .bind(blocking)
    .execute(&mut **tx)
    .await?;

    let (feature, opened_interval, pending_count) = match &outcome {
        Some(outcome) => {
            let domain_receipt = apply_domain_outcome_tx(
                tx,
                &input.feature_id,
                outcome,
                now_str,
                redactor,
                #[cfg(test)]
                None,
            )
            .await?;
            (
                domain_receipt.feature,
                domain_receipt.opened_interval,
                outcome.next_state.pending_human_tasks,
            )
        }
        None => (feature, None, pending_before),
    };

    let task = HumanTaskRecord {
        id: task_id,
        feature_id: input.feature_id,
        step: input.step,
        logical_key: logical_key.map(str::to_owned),
        kind: input.kind,
        title: input.title,
        instructions_md: input.instructions_md,
        options: input.options,
        expected_response: input.expected_response,
        status: HumanTaskStatus::Pending,
        response: None,
        created_at: now_str.to_owned(),
        resolved_at: None,
        blocking,
    };

    Ok(CreateHumanTaskReceipt {
        task,
        feature,
        opened_interval,
        pending_count,
    })
}

pub(crate) async fn respond_human_task_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    task_id: &str,
    response: HumanTaskResponse,
    now_str: &str,
    redactor: Option<&Redactor>,
) -> Result<RespondHumanTaskReceipt, StoreError> {
    let response = redact_response(response, redactor);

    let row = sqlx::query_as::<_, HumanTaskRow>(
        "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                options_json, expected_response, status, response_json,
                created_at, resolved_at, blocking
         FROM human_tasks
         WHERE id = ?",
    )
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| StoreError::NotFound(format!("human task {task_id}")))?;

    let mut record = HumanTaskRecord::try_from(row)?;
    let domain_task = record_to_domain(&record)?;
    validate_human_task_response(&domain_task, &response).map_err(map_human_task_error)?;

    let feature = load_feature_tx(tx, &record.feature_id).await?;
    let current_status = FeatureStatus::from_str(&feature.status)
        .map_err(|err| StoreError::InvalidData(err.to_string()))?;
    let pending_before = count_pending_human_tasks_tx(tx, &record.feature_id).await?;

    if !record.blocking {
        // The feature never waited for it: only the task changes.
        if record.status != HumanTaskStatus::Pending {
            return Err(StoreError::InvalidState(format!(
                "human task '{task_id}' is not pending"
            )));
        }
        let response_json = serde_json::to_string(&response)?;
        sqlx::query(
            "UPDATE human_tasks
             SET status = 'resolved', response_json = ?, resolved_at = ?
             WHERE id = ?",
        )
        .bind(&response_json)
        .bind(now_str)
        .bind(task_id)
        .execute(&mut **tx)
        .await?;
        record.status = HumanTaskStatus::Resolved;
        record.response = Some(response);
        record.resolved_at = Some(now_str.to_owned());
        return Ok(RespondHumanTaskReceipt {
            task: record,
            feature,
            feature_status: current_status,
            remaining_pending_tasks: pending_before,
            opened_interval: None,
        });
    }

    let state = FeatureState {
        status: current_status,
        current_step: feature.current_step.clone(),
        pending_human_tasks: pending_before,
    };
    let outcome = core_transition(
        &state,
        FeatureCommand::ResolveHumanTask {
            task_id: task_id.to_owned(),
        },
    )
    .map_err(map_transition_error)?;

    let response_json = serde_json::to_string(&response)?;
    sqlx::query(
        "UPDATE human_tasks
         SET status = 'resolved', response_json = ?, resolved_at = ?
         WHERE id = ?",
    )
    .bind(&response_json)
    .bind(now_str)
    .bind(task_id)
    .execute(&mut **tx)
    .await?;

    let domain_receipt = apply_domain_outcome_tx(
        tx,
        &record.feature_id,
        &outcome,
        now_str,
        redactor,
        #[cfg(test)]
        None,
    )
    .await?;

    record.status = HumanTaskStatus::Resolved;
    record.response = Some(response);
    record.resolved_at = Some(now_str.to_owned());

    Ok(RespondHumanTaskReceipt {
        task: record,
        feature: domain_receipt.feature,
        feature_status: outcome.next_state.status,
        remaining_pending_tasks: outcome.next_state.pending_human_tasks,
        opened_interval: domain_receipt.opened_interval,
    })
}

pub(crate) async fn cancel_human_task_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    task_id: &str,
    now_str: &str,
    redactor: Option<&Redactor>,
) -> Result<RespondHumanTaskReceipt, StoreError> {
    let row = sqlx::query_as::<_, HumanTaskRow>(
        "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                options_json, expected_response, status, response_json,
                created_at, resolved_at, blocking
         FROM human_tasks
         WHERE id = ?",
    )
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| StoreError::NotFound(format!("human task {task_id}")))?;

    let mut record = HumanTaskRecord::try_from(row)?;
    match record.status {
        HumanTaskStatus::Resolved => {
            return Err(StoreError::InvalidState(format!(
                "human task '{task_id}' is already resolved and cannot be cancelled"
            )));
        }
        HumanTaskStatus::Cancelled => {
            return Err(StoreError::InvalidState(format!(
                "human task '{task_id}' is already cancelled"
            )));
        }
        HumanTaskStatus::Pending => {}
    }

    let feature = load_feature_tx(tx, &record.feature_id).await?;
    let current_status = FeatureStatus::from_str(&feature.status)
        .map_err(|err| StoreError::InvalidData(err.to_string()))?;
    let pending_before = count_pending_human_tasks_tx(tx, &record.feature_id).await?;

    sqlx::query(
        "UPDATE human_tasks
         SET status = 'cancelled', resolved_at = ?
         WHERE id = ?",
    )
    .bind(now_str)
    .bind(task_id)
    .execute(&mut **tx)
    .await?;

    let (updated_feature, feature_status, remaining_pending, opened_interval) =
        if current_status == FeatureStatus::WaitingForUser && record.blocking {
            let state = FeatureState {
                status: current_status,
                current_step: feature.current_step.clone(),
                pending_human_tasks: pending_before,
            };
            let outcome = core_transition(
                &state,
                FeatureCommand::ResolveHumanTask {
                    task_id: task_id.to_owned(),
                },
            )
            .map_err(map_transition_error)?;

            let domain_receipt = apply_domain_outcome_tx(
                tx,
                &record.feature_id,
                &outcome,
                now_str,
                redactor,
                #[cfg(test)]
                None,
            )
            .await?;

            (
                domain_receipt.feature,
                outcome.next_state.status,
                outcome.next_state.pending_human_tasks,
                domain_receipt.opened_interval,
            )
        } else {
            let remaining = if record.blocking {
                pending_before.saturating_sub(1)
            } else {
                pending_before
            };
            (feature, current_status, remaining, None)
        };

    record.status = HumanTaskStatus::Cancelled;
    record.resolved_at = Some(now_str.to_owned());

    Ok(RespondHumanTaskReceipt {
        task: record,
        feature: updated_feature,
        feature_status,
        remaining_pending_tasks: remaining_pending,
        opened_interval,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn insert_technical_block_task_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    feature_id: &str,
    step: &str,
    logical_key: Option<&str>,
    title: &str,
    instructions_md: &str,
    now_str: &str,
    redactor: Option<&Redactor>,
) -> Result<HumanTaskRecord, StoreError> {
    if let Some(key) = logical_key
        && let Some(existing_row) = sqlx::query_as::<_, HumanTaskRow>(
            "SELECT id, feature_id, step, logical_key, kind, title, instructions_md,
                    options_json, expected_response, status, response_json,
                    created_at, resolved_at, blocking
             FROM human_tasks
             WHERE feature_id = ? AND logical_key = ? AND status = 'pending'
             LIMIT 1",
        )
        .bind(feature_id)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?
    {
        return HumanTaskRecord::try_from(existing_row);
    }

    let id = new_ulid();
    let safe_title = match redactor {
        Some(r) => r.redact(title),
        None => title.to_owned(),
    };
    let safe_instructions = match redactor {
        Some(r) => r.redact(instructions_md),
        None => instructions_md.to_owned(),
    };
    let options = vec![HumanTaskOption {
        id: "acknowledge".to_owned(),
        label: "Revisado".to_owned(),
        description: None,
    }];
    let options_json = serde_json::to_string(&options)?;
    let expected_response = "Resolver el bloqueo técnico antes de continuar.".to_owned();

    sqlx::query(
        "INSERT INTO human_tasks (
            id, feature_id, step, logical_key, kind, title, instructions_md,
            options_json, expected_response, status, response_json,
            created_at, resolved_at
         ) VALUES (?, ?, ?, ?, 'technical_block', ?, ?, ?, ?, 'pending', NULL, ?, NULL)",
    )
    .bind(&id)
    .bind(feature_id)
    .bind(step)
    .bind(logical_key)
    .bind(&safe_title)
    .bind(&safe_instructions)
    .bind(&options_json)
    .bind(&expected_response)
    .bind(now_str)
    .execute(&mut **tx)
    .await?;

    Ok(HumanTaskRecord {
        id,
        feature_id: feature_id.to_owned(),
        step: step.to_owned(),
        logical_key: logical_key.map(str::to_owned),
        kind: HumanTaskKind::TechnicalBlock,
        title: safe_title,
        instructions_md: safe_instructions,
        options,
        expected_response,
        status: HumanTaskStatus::Pending,
        response: None,
        created_at: now_str.to_owned(),
        resolved_at: None,
        blocking: true,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::{Clock, FakeClock, IntervalKind};

    use super::*;
    use crate::models::NewWorkspace;

    #[tokio::test]
    async fn human_tasks_lifecycle_clock_effects_inbox_order_and_already_resolved_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let clock = FakeClock::new(1_700_000_000_000);

        let ws = store
            .create_workspace(NewWorkspace {
                name: "Inbox WS".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;

        let (feature, _) = store
            .create_running_feature_at(&ws.id, "Feature A", "", "plan", clock.now_ms())
            .await
            .unwrap();

        // 1. Creating the first Human Task switches feature -> waiting_for_user and clock -> human_wait.
        clock.advance_secs(10);
        let c1 = store
            .create_human_task_at(
                NewHumanTask {
                    feature_id: feature.id.clone(),
                    step: "plan".to_owned(),
                    kind: HumanTaskKind::Approval,
                    title: "Approve plan".to_owned(),
                    instructions_md: "Check **spec**".to_owned(),
                    options: vec![
                        HumanTaskOption {
                            id: "approve".to_owned(),
                            label: "Approve".to_owned(),
                            description: None,
                        },
                        HumanTaskOption {
                            id: "reject".to_owned(),
                            label: "Reject".to_owned(),
                            description: None,
                        },
                    ],
                    expected_response: "Choose an option".to_owned(),
                },
                clock.now_ms(),
                None,
            )
            .await
            .unwrap();

        assert_eq!(c1.feature.status, "waiting_for_user");
        assert_eq!(c1.pending_count, 1);
        assert_eq!(
            c1.opened_interval.as_ref().map(|i| i.kind),
            Some(IntervalKind::HumanWait)
        );

        // 2. Creating a second Human Task keeps waiting_for_user and the same human_wait interval.
        clock.advance_secs(5);
        let c2 = store
            .create_human_task_at(
                NewHumanTask {
                    feature_id: feature.id.clone(),
                    step: "plan".to_owned(),
                    kind: HumanTaskKind::Question,
                    title: "Clarify scope".to_owned(),
                    instructions_md: "Should we include X?".to_owned(),
                    options: vec![],
                    expected_response: "Free text".to_owned(),
                },
                clock.now_ms(),
                None,
            )
            .await
            .unwrap();

        assert_eq!(c2.feature.status, "waiting_for_user");
        assert_eq!(c2.pending_count, 2);
        assert!(c2.opened_interval.is_none());

        let intervals_after_two = store.list_time_intervals(&feature.id).await.unwrap();
        assert_eq!(intervals_after_two.len(), 2);
        assert_eq!(intervals_after_two[0].kind, IntervalKind::Active);
        assert!(intervals_after_two[0].ended_at.is_some());
        assert_eq!(intervals_after_two[1].kind, IntervalKind::HumanWait);
        assert!(intervals_after_two[1].ended_at.is_none());

        // 3. Inbox returns pending tasks oldest -> newest.
        let inbox = store.list_inbox(InboxFilter::default()).await.unwrap();
        assert_eq!(inbox.len(), 2);
        assert_eq!(inbox[0].id, c1.task.id);
        assert_eq!(inbox[1].id, c2.task.id);

        // get_human_task returns full details.
        let fetched = store.get_human_task(&c1.task.id).await.unwrap();
        assert_eq!(fetched.title, "Approve plan");
        assert_eq!(fetched.options.len(), 2);

        // 4. Resolving the first task leaves the feature in waiting_for_user (1 task remaining).
        clock.advance_secs(20);
        let r1 = store
            .respond_human_task_at(
                &c1.task.id,
                HumanTaskResponse {
                    selected_option: Some("approve".to_owned()),
                    text: Some("Ship it".to_owned()),
                    data: None,
                },
                clock.now_ms(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(r1.task.status, HumanTaskStatus::Resolved);
        assert_eq!(r1.feature_status, FeatureStatus::WaitingForUser);
        assert_eq!(r1.remaining_pending_tasks, 1);
        assert!(r1.opened_interval.is_none());

        // 5. Responding again to an already-resolved task fails cleanly with InvalidState.
        let dup_err = store
            .respond_human_task_at(
                &c1.task.id,
                HumanTaskResponse {
                    selected_option: Some("approve".to_owned()),
                    text: None,
                    data: None,
                },
                clock.now_ms(),
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(dup_err, StoreError::InvalidState(ref msg) if msg.contains("already resolved")),
            "got {dup_err:?}"
        );

        // 6. Resolving the last pending task returns feature -> running and clock -> active.
        clock.advance_secs(10);
        let r2 = store
            .respond_human_task_at(
                &c2.task.id,
                HumanTaskResponse {
                    selected_option: None,
                    text: Some("Yes, include X".to_owned()),
                    data: None,
                },
                clock.now_ms(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(r2.task.status, HumanTaskStatus::Resolved);
        assert_eq!(r2.feature_status, FeatureStatus::Running);
        assert_eq!(r2.remaining_pending_tasks, 0);
        assert_eq!(
            r2.opened_interval.as_ref().map(|i| i.kind),
            Some(IntervalKind::Active)
        );

        let final_intervals = store.list_time_intervals(&feature.id).await.unwrap();
        assert_eq!(final_intervals.len(), 3);
        assert_eq!(final_intervals[0].kind, IntervalKind::Active);
        assert_eq!(final_intervals[1].kind, IntervalKind::HumanWait);
        assert!(final_intervals[1].ended_at.is_some());
        assert_eq!(final_intervals[2].kind, IntervalKind::Active);
        assert!(final_intervals[2].ended_at.is_none());

        assert!(
            store
                .list_inbox(InboxFilter::default())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn human_tasks_cancelled_when_feature_cancelled_cannot_be_answered() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let clock = FakeClock::new(1_700_000_000_000);
        let ws = store
            .create_workspace(NewWorkspace {
                name: "Cancel WS".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;
        let (feature, _) = store
            .create_running_feature_at(&ws.id, "Feature B", "", "dev", clock.now_ms())
            .await
            .unwrap();

        let created = store
            .create_human_task_at(
                NewHumanTask {
                    feature_id: feature.id.clone(),
                    step: "dev".to_owned(),
                    kind: HumanTaskKind::Permission,
                    title: "Run migration".to_owned(),
                    instructions_md: "Allow command".to_owned(),
                    options: vec![],
                    expected_response: "ok".to_owned(),
                },
                clock.advance_secs(5),
                None,
            )
            .await
            .unwrap();

        store
            .apply_feature_command_at(
                &feature.id,
                FeatureCommand::Cancel {
                    reason: Some("aborted".to_owned()),
                },
                clock.advance_secs(5),
                None,
            )
            .await
            .unwrap();

        let task = store.get_human_task(&created.task.id).await.unwrap();
        assert_eq!(task.status, HumanTaskStatus::Cancelled);
        assert!(task.resolved_at.is_some());

        let err = store
            .respond_human_task_at(
                &created.task.id,
                HumanTaskResponse {
                    selected_option: None,
                    text: Some("too late".to_owned()),
                    data: None,
                },
                clock.advance_secs(5),
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::InvalidState(ref msg) if msg.contains("cancelled")));
    }
}
