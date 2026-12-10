//! Persistence for F-12b drafts, plans, delegated commands, evidence, and budgets.
//!
//! Rows store names, commands, and redacted diagnostics. Secret values stay out.

use serde::{Deserialize, Serialize};

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowDraftRecord {
    pub feature_id: String,
    pub revision: u32,
    pub brief_version: u32,
    pub template_id: String,
    pub yaml: String,
    pub rationale: String,
    pub assignments_json: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeaturePlanRecord {
    pub feature_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub plan_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedCommandRecord {
    pub id: String,
    pub feature_id: String,
    pub request_id: String,
    pub repo_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub purpose: String,
    pub command: String,
    pub variable_names_json: String,
    pub criteria_json: String,
    pub status: String,
    pub decision: Option<String>,
    pub exit_code: Option<i32>,
    pub output_text: Option<String>,
    pub logical_key: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationResultRecord {
    pub id: String,
    pub feature_id: String,
    pub repo_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub check_name: Option<String>,
    pub command: Option<String>,
    pub status: String,
    pub diagnosis: Option<String>,
    pub log_ref: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CriterionEvidenceRecord {
    pub id: String,
    pub feature_id: String,
    pub criterion_id: String,
    pub repo_id: Option<String>,
    pub step_id: String,
    pub cycle: u32,
    pub status: String,
    pub steps_text: Option<String>,
    pub expected_text: Option<String>,
    pub reason: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepBudgetRecord {
    pub feature_id: String,
    pub step_id: String,
    pub same_count: u32,
    pub distinct_count: u32,
    pub last_fingerprint: String,
    pub last_failures_json: String,
    pub blocked: bool,
    pub repair_step_id: Option<String>,
    pub cause: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupRunRecord {
    pub feature_id: String,
    pub setup_key: String,
    pub consumer_step: String,
    pub status: String,
    pub log_text: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePermissionRecord {
    pub feature_id: String,
    pub status: String,
    pub host: Option<String>,
    pub decided_at: String,
}

fn u32_from(value: i64, label: &str) -> Result<u32, StoreError> {
    u32::try_from(value).map_err(|_| StoreError::InvalidData(format!("invalid {label}: {value}")))
}

impl Store {
    pub async fn save_workflow_draft(&self, draft: &WorkflowDraftRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_workflow_drafts (
                feature_id, revision, brief_version, template_id, yaml, rationale,
                assignments_json, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id) DO UPDATE SET
                revision = excluded.revision,
                brief_version = excluded.brief_version,
                template_id = excluded.template_id,
                yaml = excluded.yaml,
                rationale = excluded.rationale,
                assignments_json = excluded.assignments_json,
                updated_at = excluded.updated_at",
        )
        .bind(&draft.feature_id)
        .bind(i64::from(draft.revision))
        .bind(i64::from(draft.brief_version))
        .bind(&draft.template_id)
        .bind(&draft.yaml)
        .bind(&draft.rationale)
        .bind(&draft.assignments_json)
        .bind(&draft.updated_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn get_workflow_draft(
        &self,
        feature_id: &str,
    ) -> Result<Option<WorkflowDraftRecord>, StoreError> {
        let row = sqlx::query_as::<_, DraftRow>(
            "SELECT feature_id, revision, brief_version, template_id, yaml, rationale,
                    assignments_json, updated_at
             FROM feature_workflow_drafts WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(WorkflowDraftRecord::try_from).transpose()
    }

    pub async fn save_feature_plan(&self, plan: &FeaturePlanRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_plans (feature_id, step_id, cycle, plan_json, created_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, step_id, cycle) DO UPDATE SET
                plan_json = excluded.plan_json,
                created_at = excluded.created_at",
        )
        .bind(&plan.feature_id)
        .bind(&plan.step_id)
        .bind(i64::from(plan.cycle))
        .bind(&plan.plan_json)
        .bind(&plan.created_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn latest_feature_plan(
        &self,
        feature_id: &str,
    ) -> Result<Option<FeaturePlanRecord>, StoreError> {
        let row = sqlx::query_as::<_, PlanRow>(
            "SELECT feature_id, step_id, cycle, plan_json, created_at
             FROM feature_plans
             WHERE feature_id = ?
             ORDER BY cycle DESC, created_at DESC
             LIMIT 1",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(FeaturePlanRecord::try_from).transpose()
    }

    pub async fn upsert_delegated_command(
        &self,
        record: &DelegatedCommandRecord,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "INSERT INTO feature_delegated_commands (
                id, feature_id, request_id, repo_id, step_id, cycle, purpose, command,
                variable_names_json, criteria_json, status, decision, exit_code, output_text,
                logical_key, created_at, finished_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, request_id) DO UPDATE SET
                status = excluded.status,
                decision = excluded.decision,
                exit_code = excluded.exit_code,
                output_text = excluded.output_text,
                logical_key = COALESCE(excluded.logical_key, feature_delegated_commands.logical_key),
                finished_at = excluded.finished_at
             WHERE feature_delegated_commands.repo_id = excluded.repo_id
               AND feature_delegated_commands.step_id = excluded.step_id
               AND feature_delegated_commands.cycle = excluded.cycle
               AND feature_delegated_commands.purpose = excluded.purpose
               AND feature_delegated_commands.command = excluded.command
               AND feature_delegated_commands.variable_names_json = excluded.variable_names_json
               AND feature_delegated_commands.criteria_json = excluded.criteria_json",
        )
        .bind(&record.id)
        .bind(&record.feature_id)
        .bind(&record.request_id)
        .bind(&record.repo_id)
        .bind(&record.step_id)
        .bind(i64::from(record.cycle))
        .bind(&record.purpose)
        .bind(&record.command)
        .bind(&record.variable_names_json)
        .bind(&record.criteria_json)
        .bind(&record.status)
        .bind(&record.decision)
        .bind(record.exit_code.map(i64::from))
        .bind(&record.output_text)
        .bind(&record.logical_key)
        .bind(&record.created_at)
        .bind(&record.finished_at)
        .execute(self.pool())
        .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::InvalidState(
                "delegated command identity changed".to_owned(),
            ));
        }
        Ok(())
    }

    pub async fn get_delegated_command(
        &self,
        feature_id: &str,
        request_id: &str,
    ) -> Result<Option<DelegatedCommandRecord>, StoreError> {
        let row = sqlx::query_as::<_, CommandRow>(
            "SELECT id, feature_id, request_id, repo_id, step_id, cycle, purpose, command,
                    variable_names_json, criteria_json, status, decision, exit_code, output_text,
                    logical_key, created_at, finished_at
             FROM feature_delegated_commands
             WHERE feature_id = ? AND request_id = ?",
        )
        .bind(feature_id)
        .bind(request_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(DelegatedCommandRecord::try_from).transpose()
    }

    /// `variables` replaces the names the grant covers; callers pass the union.
    pub async fn grant_command_purpose(
        &self,
        feature_id: &str,
        repo_id: &str,
        purpose: &str,
        variables: &[String],
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_command_grants (feature_id, repo_id, purpose, granted_at, variables_json)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, repo_id, purpose)
             DO UPDATE SET variables_json = excluded.variables_json",
        )
        .bind(feature_id)
        .bind(repo_id)
        .bind(purpose)
        .bind(now_rfc3339())
        .bind(serde_json::to_string(variables)?)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Variable names a feature-wide grant covers, or `None` without a grant.
    pub async fn command_grant_variables(
        &self,
        feature_id: &str,
        repo_id: &str,
        purpose: &str,
    ) -> Result<Option<Vec<String>>, StoreError> {
        let json: Option<String> = sqlx::query_scalar(
            "SELECT variables_json FROM feature_command_grants
             WHERE feature_id = ? AND repo_id = ? AND purpose = ?",
        )
        .bind(feature_id)
        .bind(repo_id)
        .bind(purpose)
        .fetch_optional(self.pool())
        .await?;
        Ok(match json {
            Some(json) => Some(serde_json::from_str(&json)?),
            None => None,
        })
    }

    /// Drops what an earlier run of this step proved in the same cycle.
    ///
    /// Attempts and delivery revisions repeat a cycle over new code, so a result
    /// from the previous run must not count for it. Manual checks are kept.
    pub async fn clear_step_evidence(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
        repo_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for query in [
            "DELETE FROM feature_verification_results
             WHERE feature_id = ?1 AND step_id = ?2 AND cycle = ?3
               AND (?4 IS NULL OR repo_id = ?4)",
            "DELETE FROM feature_criterion_evidence
             WHERE feature_id = ?1 AND step_id = ?2 AND cycle = ?3
               AND (?4 IS NULL OR repo_id = ?4) AND status <> 'MANUAL'",
        ] {
            sqlx::query(query)
                .bind(feature_id)
                .bind(step_id)
                .bind(i64::from(cycle))
                .bind(repo_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn insert_verification_results(
        &self,
        rows: &[VerificationResultRecord],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for row in rows {
            sqlx::query(
                "INSERT INTO feature_verification_results (
                    id, feature_id, repo_id, step_id, cycle, check_name, command, status,
                    diagnosis, log_ref, created_at
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&row.id)
            .bind(&row.feature_id)
            .bind(&row.repo_id)
            .bind(&row.step_id)
            .bind(i64::from(row.cycle))
            .bind(&row.check_name)
            .bind(&row.command)
            .bind(&row.status)
            .bind(&row.diagnosis)
            .bind(&row.log_ref)
            .bind(&row.created_at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_verification_results(
        &self,
        feature_id: &str,
        step_id: &str,
        cycle: u32,
    ) -> Result<Vec<VerificationResultRecord>, StoreError> {
        let rows = sqlx::query_as::<_, VerifyRow>(
            "SELECT id, feature_id, repo_id, step_id, cycle, check_name, command, status,
                    diagnosis, log_ref, created_at
             FROM feature_verification_results
             WHERE feature_id = ? AND step_id = ? AND cycle = ?
             ORDER BY created_at ASC, id ASC",
        )
        .bind(feature_id)
        .bind(step_id)
        .bind(i64::from(cycle))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(VerificationResultRecord::try_from)
            .collect()
    }

    pub async fn list_feature_verification_results(
        &self,
        feature_id: &str,
    ) -> Result<Vec<VerificationResultRecord>, StoreError> {
        let rows = sqlx::query_as::<_, VerifyRow>(
            "SELECT id, feature_id, repo_id, step_id, cycle, check_name, command, status,
                    diagnosis, log_ref, created_at
             FROM feature_verification_results
             WHERE feature_id = ?
             ORDER BY cycle ASC, created_at ASC, id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(VerificationResultRecord::try_from)
            .collect()
    }

    pub async fn upsert_criterion_evidence(
        &self,
        record: &CriterionEvidenceRecord,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_criterion_evidence (
                id, feature_id, criterion_id, repo_id, step_id, cycle, status,
                steps_text, expected_text, reason, created_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&record.id)
        .bind(&record.feature_id)
        .bind(&record.criterion_id)
        .bind(&record.repo_id)
        .bind(&record.step_id)
        .bind(i64::from(record.cycle))
        .bind(&record.status)
        .bind(&record.steps_text)
        .bind(&record.expected_text)
        .bind(&record.reason)
        .bind(&record.created_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_criterion_evidence(
        &self,
        feature_id: &str,
    ) -> Result<Vec<CriterionEvidenceRecord>, StoreError> {
        let rows = sqlx::query_as::<_, EvidenceRow>(
            "SELECT id, feature_id, criterion_id, repo_id, step_id, cycle, status,
                    steps_text, expected_text, reason, created_at
             FROM feature_criterion_evidence
             WHERE feature_id = ?
             ORDER BY cycle ASC, criterion_id ASC, created_at ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(CriterionEvidenceRecord::try_from)
            .collect()
    }

    pub async fn blocked_cycle_cap_step(
        &self,
        feature_id: &str,
    ) -> Result<Option<String>, StoreError> {
        let step_id: Option<String> = sqlx::query_scalar(
            "SELECT step_id FROM feature_step_budgets
             WHERE feature_id = ? AND blocked = 1 AND cause = 'cycle_cap'
             ORDER BY step_id ASC
             LIMIT 1",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(step_id)
    }

    pub async fn get_step_budget(
        &self,
        feature_id: &str,
        step_id: &str,
    ) -> Result<Option<StepBudgetRecord>, StoreError> {
        let row = sqlx::query_as::<_, BudgetRow>(
            "SELECT feature_id, step_id, same_count, distinct_count, last_fingerprint,
                    last_failures_json, blocked, repair_step_id, cause
             FROM feature_step_budgets
             WHERE feature_id = ? AND step_id = ?",
        )
        .bind(feature_id)
        .bind(step_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(StepBudgetRecord::try_from).transpose()
    }

    pub async fn upsert_step_budget(&self, budget: &StepBudgetRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_step_budgets (
                feature_id, step_id, same_count, distinct_count, last_fingerprint,
                last_failures_json, blocked, repair_step_id, cause
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, step_id) DO UPDATE SET
                same_count = excluded.same_count,
                distinct_count = excluded.distinct_count,
                last_fingerprint = excluded.last_fingerprint,
                last_failures_json = excluded.last_failures_json,
                blocked = excluded.blocked,
                repair_step_id = excluded.repair_step_id,
                cause = excluded.cause",
        )
        .bind(&budget.feature_id)
        .bind(&budget.step_id)
        .bind(i64::from(budget.same_count))
        .bind(i64::from(budget.distinct_count))
        .bind(&budget.last_fingerprint)
        .bind(&budget.last_failures_json)
        .bind(i64::from(budget.blocked))
        .bind(&budget.repair_step_id)
        .bind(&budget.cause)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn get_setup_run(
        &self,
        feature_id: &str,
        setup_key: &str,
    ) -> Result<Option<SetupRunRecord>, StoreError> {
        let row = sqlx::query_as::<_, SetupRow>(
            "SELECT feature_id, setup_key, consumer_step, status, log_text, finished_at
             FROM feature_setup_runs
             WHERE feature_id = ? AND setup_key = ?",
        )
        .bind(feature_id)
        .bind(setup_key)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(SetupRunRecord::from))
    }

    pub async fn save_setup_run(&self, run: &SetupRunRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_setup_runs (
                feature_id, setup_key, consumer_step, status, log_text, finished_at
             ) VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, setup_key) DO UPDATE SET
                status = excluded.status,
                log_text = excluded.log_text,
                finished_at = excluded.finished_at",
        )
        .bind(&run.feature_id)
        .bind(&run.setup_key)
        .bind(&run.consumer_step)
        .bind(&run.status)
        .bind(&run.log_text)
        .bind(&run.finished_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn get_service_permission(
        &self,
        feature_id: &str,
    ) -> Result<Option<ServicePermissionRecord>, StoreError> {
        let row = sqlx::query_as::<_, ServicePermRow>(
            "SELECT feature_id, status, host, decided_at
             FROM feature_service_permissions WHERE feature_id = ?",
        )
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(ServicePermissionRecord::from))
    }

    pub async fn save_service_permission(
        &self,
        record: &ServicePermissionRecord,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO feature_service_permissions (feature_id, status, host, decided_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(feature_id) DO UPDATE SET
                status = excluded.status,
                host = excluded.host,
                decided_at = excluded.decided_at",
        )
        .bind(&record.feature_id)
        .bind(&record.status)
        .bind(&record.host)
        .bind(&record.decided_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_test_user_names(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<String>, StoreError> {
        let names = sqlx::query_scalar(
            "SELECT name FROM workspace_test_users WHERE workspace_id = ? ORDER BY name ASC",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?;
        Ok(names)
    }

    pub async fn upsert_test_user_names(
        &self,
        workspace_id: &str,
        names: &[String],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for name in names {
            sqlx::query(
                "INSERT INTO workspace_test_users (workspace_id, name) VALUES (?, ?)
                 ON CONFLICT(workspace_id, name) DO NOTHING",
            )
            .bind(workspace_id)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn remove_test_user_names(
        &self,
        workspace_id: &str,
        names: &[String],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for name in names {
            sqlx::query("DELETE FROM workspace_test_users WHERE workspace_id = ? AND name = ?")
                .bind(workspace_id)
                .bind(name)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Fresh id for evidence and command rows.
pub fn new_row_id() -> String {
    new_ulid()
}

#[derive(Debug, sqlx::FromRow)]
struct DraftRow {
    feature_id: String,
    revision: i64,
    brief_version: i64,
    template_id: String,
    yaml: String,
    rationale: String,
    assignments_json: String,
    updated_at: String,
}

impl TryFrom<DraftRow> for WorkflowDraftRecord {
    type Error = StoreError;

    fn try_from(row: DraftRow) -> Result<Self, Self::Error> {
        Ok(Self {
            feature_id: row.feature_id,
            revision: u32_from(row.revision, "revision")?,
            brief_version: u32_from(row.brief_version, "brief version")?,
            template_id: row.template_id,
            yaml: row.yaml,
            rationale: row.rationale,
            assignments_json: row.assignments_json,
            updated_at: row.updated_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct PlanRow {
    feature_id: String,
    step_id: String,
    cycle: i64,
    plan_json: String,
    created_at: String,
}

impl TryFrom<PlanRow> for FeaturePlanRecord {
    type Error = StoreError;

    fn try_from(row: PlanRow) -> Result<Self, Self::Error> {
        Ok(Self {
            feature_id: row.feature_id,
            step_id: row.step_id,
            cycle: u32_from(row.cycle, "cycle")?,
            plan_json: row.plan_json,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct CommandRow {
    id: String,
    feature_id: String,
    request_id: String,
    repo_id: String,
    step_id: String,
    cycle: i64,
    purpose: String,
    command: String,
    variable_names_json: String,
    criteria_json: String,
    status: String,
    decision: Option<String>,
    exit_code: Option<i64>,
    output_text: Option<String>,
    logical_key: Option<String>,
    created_at: String,
    finished_at: Option<String>,
}

impl TryFrom<CommandRow> for DelegatedCommandRecord {
    type Error = StoreError;

    fn try_from(row: CommandRow) -> Result<Self, Self::Error> {
        let exit_code = match row.exit_code {
            Some(code) => Some(
                i32::try_from(code)
                    .map_err(|_| StoreError::InvalidData(format!("invalid exit code: {code}")))?,
            ),
            None => None,
        };
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            request_id: row.request_id,
            repo_id: row.repo_id,
            step_id: row.step_id,
            cycle: u32_from(row.cycle, "cycle")?,
            purpose: row.purpose,
            command: row.command,
            variable_names_json: row.variable_names_json,
            criteria_json: row.criteria_json,
            status: row.status,
            decision: row.decision,
            exit_code,
            output_text: row.output_text,
            logical_key: row.logical_key,
            created_at: row.created_at,
            finished_at: row.finished_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct VerifyRow {
    id: String,
    feature_id: String,
    repo_id: String,
    step_id: String,
    cycle: i64,
    check_name: Option<String>,
    command: Option<String>,
    status: String,
    diagnosis: Option<String>,
    log_ref: Option<String>,
    created_at: String,
}

impl TryFrom<VerifyRow> for VerificationResultRecord {
    type Error = StoreError;

    fn try_from(row: VerifyRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            repo_id: row.repo_id,
            step_id: row.step_id,
            cycle: u32_from(row.cycle, "cycle")?,
            check_name: row.check_name,
            command: row.command,
            status: row.status,
            diagnosis: row.diagnosis,
            log_ref: row.log_ref,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct EvidenceRow {
    id: String,
    feature_id: String,
    criterion_id: String,
    repo_id: Option<String>,
    step_id: String,
    cycle: i64,
    status: String,
    steps_text: Option<String>,
    expected_text: Option<String>,
    reason: Option<String>,
    created_at: String,
}

impl TryFrom<EvidenceRow> for CriterionEvidenceRecord {
    type Error = StoreError;

    fn try_from(row: EvidenceRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            feature_id: row.feature_id,
            criterion_id: row.criterion_id,
            repo_id: row.repo_id,
            step_id: row.step_id,
            cycle: u32_from(row.cycle, "cycle")?,
            status: row.status,
            steps_text: row.steps_text,
            expected_text: row.expected_text,
            reason: row.reason,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct BudgetRow {
    feature_id: String,
    step_id: String,
    same_count: i64,
    distinct_count: i64,
    last_fingerprint: String,
    last_failures_json: String,
    blocked: i64,
    repair_step_id: Option<String>,
    cause: Option<String>,
}

impl TryFrom<BudgetRow> for StepBudgetRecord {
    type Error = StoreError;

    fn try_from(row: BudgetRow) -> Result<Self, Self::Error> {
        Ok(Self {
            feature_id: row.feature_id,
            step_id: row.step_id,
            same_count: u32_from(row.same_count, "same_count")?,
            distinct_count: u32_from(row.distinct_count, "distinct_count")?,
            last_fingerprint: row.last_fingerprint,
            last_failures_json: row.last_failures_json,
            blocked: row.blocked != 0,
            repair_step_id: row.repair_step_id,
            cause: row.cause,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct SetupRow {
    feature_id: String,
    setup_key: String,
    consumer_step: String,
    status: String,
    log_text: Option<String>,
    finished_at: Option<String>,
}

impl From<SetupRow> for SetupRunRecord {
    fn from(row: SetupRow) -> Self {
        Self {
            feature_id: row.feature_id,
            setup_key: row.setup_key,
            consumer_step: row.consumer_step,
            status: row.status,
            log_text: row.log_text,
            finished_at: row.finished_at,
        }
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ServicePermRow {
    feature_id: String,
    status: String,
    host: Option<String>,
    decided_at: String,
}

impl From<ServicePermRow> for ServicePermissionRecord {
    fn from(row: ServicePermRow) -> Self {
        Self {
            feature_id: row.feature_id,
            status: row.status,
            host: row.host,
            decided_at: row.decided_at,
        }
    }
}
