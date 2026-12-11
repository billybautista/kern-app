//! Domain model for Kern YAML workflows.

use std::collections::BTreeSet;

use protocol::{WorkflowIssue, WorkflowStepKindInfo, WorkflowStepSummary, WorkflowSummary};
use serde::{Deserialize, Serialize};

use crate::plan_schema::TaskSize;

/// Repository selection mode for a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRepos {
    /// The repositories the brief of the task names. Written `repos: setter`
    /// in YAML, from when an agent wrote the brief.
    Setter,
    /// Fixed list of repository names in the workspace.
    Explicit(Vec<String>),
}

/// Filesystem permission granted to an agent role in the workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPermission {
    Read,
    Write,
}

/// Expected deliverable of a workflow agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deliverable {
    Brief,
    Plan,
    Code,
    Review,
    Answer,
}

impl Deliverable {
    pub const fn requires_read_only(self) -> bool {
        matches!(
            self,
            Deliverable::Brief | Deliverable::Plan | Deliverable::Review | Deliverable::Answer
        )
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Deliverable::Brief => "brief",
            Deliverable::Plan => "plan",
            Deliverable::Code => "code",
            Deliverable::Review => "review",
            Deliverable::Answer => "answer",
        }
    }
}

/// Provider and optional model one task size runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeModel {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Models a write agent uses per task size (`models:` in the YAML). A size that
/// is missing runs with the provider and model of the agent itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModels {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub small: Option<SizeModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<SizeModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delicate: Option<SizeModel>,
}

impl AgentModels {
    pub fn for_size(&self, size: TaskSize) -> Option<&SizeModel> {
        match size {
            TaskSize::Small => self.small.as_ref(),
            TaskSize::Normal => self.normal.as_ref(),
            TaskSize::Delicate => self.delicate.as_ref(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.small.is_none() && self.normal.is_none() && self.delicate.is_none()
    }
}

/// One agent definition declared under `agents:` in a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDef {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Only for write agents: the model of each task size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<AgentModels>,
    pub permissions: AgentPermission,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repos: Option<Vec<String>>,
    pub responsibility: String,
    #[serde(default)]
    pub rules: Vec<String>,
    pub deliverable: Deliverable,
    /// The agent of the workspace team that plays this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_agent_id: Option<String>,
    /// Rules the project adds to the team agent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_rules: Vec<String>,
    /// Rules this session adds; they win when rules conflict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_rules: Vec<String>,
    /// Models to go on with, in order, when the primary cannot run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<SizeModel>,
}

/// Built-in approval gate type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    Brief,
    Plan,
    Delivery,
    Custom,
}

impl ApprovalKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            ApprovalKind::Brief => "brief",
            ApprovalKind::Plan => "plan",
            ApprovalKind::Delivery => "delivery",
            ApprovalKind::Custom => "custom",
        }
    }
}

/// Deterministic Kern-executed step kind (`kern: <kind>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KernStepKind {
    Commit,
    PullRequest,
}

impl KernStepKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            KernStepKind::Commit => "commit",
            KernStepKind::PullRequest => "pull_request",
        }
    }
}

/// Discriminated action executed by a workflow step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKind {
    Agent {
        agent_id: String,
    },
    Approval {
        approval: ApprovalKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    Kern {
        kern: KernStepKind,
    },
}

/// Severity level of a structured Reviewer finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FindingSeverity {
    Critical,
    High,
    Medium,
    Low,
}

impl FindingSeverity {
    pub const DEFAULT_BLOCKING: [FindingSeverity; 2] =
        [FindingSeverity::Critical, FindingSeverity::High];

    pub const fn as_str(self) -> &'static str {
        match self {
            FindingSeverity::Critical => "CRITICAL",
            FindingSeverity::High => "HIGH",
            FindingSeverity::Medium => "MEDIUM",
            FindingSeverity::Low => "LOW",
        }
    }

    pub fn parse_yaml(raw: &str) -> Option<Self> {
        match raw {
            "CRITICAL" => Some(FindingSeverity::Critical),
            "HIGH" => Some(FindingSeverity::High),
            "MEDIUM" => Some(FindingSeverity::Medium),
            "LOW" => Some(FindingSeverity::Low),
            _ => None,
        }
    }
}

/// Failure cycle routing rule on a step (`on_failure: { go_to, max_cycles, escalate_to? }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnFailure {
    pub go_to: String,
    pub max_cycles: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalate_to: Option<String>,
}

/// What a Reviewer may correct on its own (`fixes:` on a review step). Absent,
/// the review only reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFixes {
    /// Findings the Reviewer marks as small, inside their own files.
    Small,
}

/// One ordered step in a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    pub kind: StepKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_severities: Option<Vec<FindingSeverity>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_failure: Option<OnFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixes: Option<ReviewFixes>,
    /// Free-text rules for this step, injected into its agent's instructions.
    /// They shape how the step works; they can never relax a Kern guarantee.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// Branch name template for a step that writes code (`{task}` is the task
    /// title slug). `None` means the default `feat/{task}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Branch template used when the developer step does not set one.
pub const DEFAULT_BRANCH_TEMPLATE: &str = "feat/{task}";
/// Most rules a single step may carry, and the longest one.
pub const MAX_STEP_RULES: usize = 20;
pub const MAX_STEP_RULE_CHARS: usize = 600;

/// A template is usable when it names the task and is a plausible git ref.
pub fn branch_template_is_valid(template: &str) -> bool {
    template.contains("{task}")
        && !template.contains("..")
        && !template.contains("//")
        && !template.starts_with(['/', '-'])
        && !template.ends_with(['/', '.'])
        && template
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '-' | '_' | '.' | '{' | '}'))
        && template
            .replace("{task}", "")
            .chars()
            .all(|ch| ch != '{' && ch != '}')
}

impl Step {
    pub fn effective_blocking_severities(&self) -> Vec<FindingSeverity> {
        match &self.blocking_severities {
            Some(list) => list.clone(),
            None => FindingSeverity::DEFAULT_BLOCKING.to_vec(),
        }
    }

    pub fn protocol_kind(&self) -> WorkflowStepKindInfo {
        match self.kind {
            StepKind::Agent { .. } => WorkflowStepKindInfo::Agent,
            StepKind::Approval { .. } => WorkflowStepKindInfo::Approval,
            StepKind::Kern { .. } => WorkflowStepKindInfo::Kern,
        }
    }

    pub fn label(&self, agents: &[AgentDef]) -> String {
        match &self.kind {
            StepKind::Agent { agent_id } => agents
                .iter()
                .find(|a| a.id == *agent_id)
                .map_or_else(|| agent_id.clone(), |a| a.name.clone()),
            StepKind::Approval {
                approval, title, ..
            } => title.clone().unwrap_or_else(|| match approval {
                ApprovalKind::Brief => "Aprobación de brief".to_owned(),
                ApprovalKind::Plan => "Aprobación de plan".to_owned(),
                ApprovalKind::Delivery => "Aprobación de entrega".to_owned(),
                ApprovalKind::Custom => "Aprobación".to_owned(),
            }),
            StepKind::Kern { kern } => match kern {
                KernStepKind::Commit => "Commit".to_owned(),
                KernStepKind::PullRequest => "Pull request".to_owned(),
            },
        }
    }
}

/// Why a feature whose stored workflow no longer reads cannot go on.
pub const LEGACY_WORKFLOW_REASON: &str = "Esta tarea usa un workflow anterior con pasos que Kern ya no ejecuta (checks, tests, QA o verificación manual). Cancelala y creala de nuevo para seguir.";

/// Whether a task was left on one of the steps the Setter ran before its workflow.
pub(crate) fn is_setter_step(step: Option<&str>) -> bool {
    matches!(step, Some("setter" | "brief" | "brief_questions"))
}

/// Why a task created by the Setter, which Kern no longer runs, cannot go on.
pub const LEGACY_SETTER_REASON: &str = "Esta tarea se creó con el Setter, que Kern ya no ejecuta, y su brief nunca se aprobó. Cancelala y pedila de nuevo en el chat.";

/// Reads the workflow snapshot stored with a feature. Snapshots saved before
/// Kern stopped verifying can name step kinds or deliverables that no longer
/// exist: those return `None`, and the caller skips the workflow or blocks the
/// feature with [`LEGACY_WORKFLOW_REASON`].
pub fn stored_workflow(model_json: &str) -> Option<Workflow> {
    serde_json::from_str(model_json).ok()
}

/// Validated workflow ready for persistence and execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub name: String,
    pub description: String,
    pub repos: WorkflowRepos,
    pub agents: Vec<AgentDef>,
    pub steps: Vec<Step>,
}

impl Workflow {
    pub fn find_agent(&self, id: &str) -> Option<&AgentDef> {
        self.agents.iter().find(|a| a.id == id)
    }

    /// Workflows written while the Setter existed start with an agent that writes
    /// the brief and the user's approval of it. Kern runs neither: the brief of a
    /// task comes from the plan the user confirmed. Returns whether any went.
    pub fn drop_setter_steps(&mut self) -> bool {
        let writers: Vec<String> = self
            .agents
            .iter()
            .filter(|agent| agent.deliverable == Deliverable::Brief)
            .map(|agent| agent.id.clone())
            .collect();
        let before = self.steps.len();
        self.steps.retain(|step| match &step.kind {
            StepKind::Agent { agent_id } => !writers.contains(agent_id),
            StepKind::Approval { approval, .. } => *approval != ApprovalKind::Brief,
            StepKind::Kern { .. } => true,
        });
        self.agents.retain(|agent| !writers.contains(&agent.id));
        self.steps.len() != before || !writers.is_empty()
    }

    /// Takes out the technical plan and its approval: the plan the user
    /// approved already spelled out what the developer does.
    pub fn drop_plan_steps(&mut self) -> bool {
        let planners: Vec<String> = self
            .agents
            .iter()
            .filter(|agent| agent.deliverable == Deliverable::Plan)
            .map(|agent| agent.id.clone())
            .collect();
        let before = self.steps.len();
        self.steps.retain(|step| match &step.kind {
            StepKind::Agent { agent_id } => !planners.contains(agent_id),
            StepKind::Approval { approval, .. } => *approval != ApprovalKind::Plan,
            StepKind::Kern { .. } => true,
        });
        self.agents.retain(|agent| !planners.contains(&agent.id));
        self.steps.len() != before
    }

    pub fn step_index(&self, step_id: &str) -> Option<usize> {
        self.steps.iter().position(|s| s.id == step_id)
    }

    pub fn is_review_step(&self, step: &Step) -> bool {
        match &step.kind {
            StepKind::Agent { agent_id } => self
                .find_agent(agent_id)
                .is_some_and(|agent| agent.deliverable == Deliverable::Review),
            StepKind::Approval { .. } | StepKind::Kern { .. } => false,
        }
    }

    /// Whether `step` repairs the findings of a review step: its `on_failure.go_to`, or
    /// a later Developer for other repositories in a workflow with one per repository.
    /// Other write steps keep their normal prompt and do not overwrite the
    /// Developer's finding responses.
    pub fn is_review_repair_step(&self, step: &Step) -> bool {
        self.steps.iter().any(|candidate| {
            self.is_review_step(candidate)
                && self.failure_rule(candidate).is_some_and(|rule| {
                    rule.go_to == step.id || self.is_sibling_repair(candidate, &rule.go_to, step)
                })
        })
    }

    /// Developers that repair the findings of `review`, each in its repositories.
    pub fn review_repair_agents(&self, review: &Step) -> Vec<&AgentDef> {
        let Some(rule) = self.failure_rule(review) else {
            return Vec::new();
        };
        self.steps
            .iter()
            .filter(|step| {
                step.id == rule.go_to || self.is_sibling_repair(review, &rule.go_to, step)
            })
            .filter_map(|step| self.step_developer(step))
            .collect()
    }

    fn is_sibling_repair(&self, review: &Step, go_to: &str, step: &Step) -> bool {
        let (Some(target), Some(index), Some(end)) = (
            self.step_index(go_to),
            self.step_index(&step.id),
            self.step_index(&review.id),
        ) else {
            return false;
        };
        let repos = |step: &Step| {
            self.step_developer(step)
                .and_then(|agent| agent.repos.clone())
        };
        target < index
            && index < end
            && matches!(
                (repos(&self.steps[target]), repos(step)),
                (Some(first), Some(own)) if own.iter().all(|repo| !first.contains(repo))
            )
    }

    /// Explicit `on_failure`, or the synthesized review rule: the previous write
    /// step and two repair cycles. Escalation attempts do not use this counter.
    pub fn failure_rule(&self, step: &Step) -> Option<OnFailure> {
        if let Some(rule) = &step.on_failure {
            return Some(rule.clone());
        }
        if !self.is_review_step(step) {
            return None;
        }
        let idx = self.step_index(&step.id)?;
        let go_to = self.steps[..idx]
            .iter()
            .rev()
            .find(|candidate| self.step_developer(candidate).is_some())?
            .id
            .clone();
        Some(OnFailure {
            go_to,
            max_cycles: 2,
            escalate_to: None,
        })
    }

    pub fn previous_write_step_id(&self, step: &Step) -> Option<String> {
        let idx = self.step_index(&step.id)?;
        for prev in self.steps[..idx].iter().rev() {
            if let StepKind::Agent { agent_id } = &prev.kind
                && self
                    .find_agent(agent_id)
                    .is_some_and(|agent| agent.permissions == AgentPermission::Write)
            {
                return Some(prev.id.clone());
            }
        }
        None
    }

    /// The developer that receives blocking findings for this review step.
    pub fn original_repair_agent(&self, review_step: &Step) -> Option<&AgentDef> {
        let rule = self.failure_rule(review_step)?;
        let target = self.steps.iter().find(|step| step.id == rule.go_to)?;
        self.step_developer(target)
    }

    fn step_developer(&self, step: &Step) -> Option<&AgentDef> {
        let StepKind::Agent { agent_id } = &step.kind else {
            return None;
        };
        self.find_agent(agent_id).filter(|agent| {
            agent.permissions == AgentPermission::Write && agent.deliverable == Deliverable::Code
        })
    }

    /// Rescue agent for one repository. Configured `escalate_to` wins when it is
    /// eligible. Otherwise the first later-declared write agent with a different
    /// provider or model, in workflow order, that can write this repository.
    pub fn select_rescue_agent<'a>(
        &'a self,
        review_step: &Step,
        repo_name: &str,
    ) -> Result<RescueSelection<'a>, RescueSelectionError> {
        let original = self.original_repair_agent(review_step);
        let original_id = original.map(|agent| agent.id.as_str()).unwrap_or("");
        let original_provider = original.map(|agent| agent.provider.as_str()).unwrap_or("");
        let original_model = original.and_then(|agent| agent.model.as_deref());
        if let Some(configured_id) = review_step
            .on_failure
            .as_ref()
            .and_then(|rule| rule.escalate_to.as_deref())
        {
            let Some(agent) = self.find_agent(configured_id) else {
                return Err(RescueSelectionError::Ineligible);
            };
            if !eligible_rescue(
                agent,
                original_id,
                repo_name,
                original_provider,
                original_model,
                true,
            ) {
                return Err(RescueSelectionError::Ineligible);
            }
            return Ok(RescueSelection {
                agent,
                configured: true,
            });
        }
        for agent in &self.agents {
            if eligible_rescue(
                agent,
                original_id,
                repo_name,
                original_provider,
                original_model,
                false,
            ) {
                return Ok(RescueSelection {
                    agent,
                    configured: false,
                });
            }
        }
        Err(RescueSelectionError::NotConfigured)
    }

    pub fn summary(&self) -> WorkflowSummary {
        WorkflowSummary {
            name: self.name.clone(),
            description: self.description.clone(),
            steps: self
                .steps
                .iter()
                .map(|s| WorkflowStepSummary {
                    id: s.id.clone(),
                    kind: s.protocol_kind(),
                    label: s.label(&self.agents),
                })
                .collect(),
        }
    }
}

fn agent_covers_repo(agent: &AgentDef, repo_name: &str) -> bool {
    match &agent.repos {
        None => true,
        Some(repos) => repos.iter().any(|name| name == repo_name),
    }
}

fn eligible_rescue(
    agent: &AgentDef,
    original_id: &str,
    repo_name: &str,
    original_provider: &str,
    original_model: Option<&str>,
    configured: bool,
) -> bool {
    if agent.id == original_id || agent.permissions != AgentPermission::Write {
        return false;
    }
    if agent.deliverable.requires_read_only() || !agent_covers_repo(agent, repo_name) {
        return false;
    }
    if configured {
        return true;
    }
    agent.provider != original_provider || agent.model.as_deref() != original_model
}

/// Why a rescue agent could not be selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RescueSelectionError {
    /// No configured destination and no other eligible developer.
    NotConfigured,
    /// The configured destination cannot write this repository.
    Ineligible,
}

/// An eligible rescue agent.
#[derive(Debug, Clone, Copy)]
pub struct RescueSelection<'a> {
    pub agent: &'a AgentDef,
    pub configured: bool,
}

/// Whether `agent` can write every repository in `required`.
pub fn agent_covers_repo_names(agent: &AgentDef, required: &BTreeSet<String>) -> bool {
    match &agent.repos {
        None => true,
        Some(repos) => required
            .iter()
            .all(|name| repos.iter().any(|candidate| candidate == name)),
    }
}

/// Optional workspace context for validating repository names and provider IDs.
#[derive(Debug, Clone, Default)]
pub struct WorkflowValidationContext {
    pub known_repos: Option<BTreeSet<String>>,
    pub known_providers: Option<BTreeSet<String>>,
    /// Repositories the brief of this feature names. Used to re-check
    /// `escalate_to` once the effective scope is known.
    pub resolved_repos: Option<BTreeSet<String>>,
}

pub fn issue(
    code: impl Into<String>,
    field: impl Into<String>,
    line: u32,
    column: u32,
    message: impl Into<String>,
) -> WorkflowIssue {
    WorkflowIssue {
        code: code.into(),
        field: field.into(),
        line,
        column,
        message: message.into(),
    }
}
