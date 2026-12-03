//! Domain model for Kern YAML workflows.

use std::collections::BTreeSet;

use protocol::{WorkflowIssue, WorkflowStepKindInfo, WorkflowStepSummary, WorkflowSummary};
use serde::{Deserialize, Serialize};

/// Repository selection mode for a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRepos {
    /// Let the Setter select affected repositories during brief intake.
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
    Tests,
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
            Deliverable::Tests => "tests",
            Deliverable::Review => "review",
            Deliverable::Answer => "answer",
        }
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
    pub permissions: AgentPermission,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repos: Option<Vec<String>>,
    pub responsibility: String,
    #[serde(default)]
    pub rules: Vec<String>,
    pub deliverable: Deliverable,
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
    Checks,
    FunctionalTests,
    BrowserTests,
    Commit,
    PullRequest,
    ManualVerification,
}

impl KernStepKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            KernStepKind::Checks => "checks",
            KernStepKind::FunctionalTests => "functional_tests",
            KernStepKind::BrowserTests => "browser_tests",
            KernStepKind::Commit => "commit",
            KernStepKind::PullRequest => "pull_request",
            KernStepKind::ManualVerification => "manual_verification",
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

/// Failure cycle routing rule on a step (`on_failure: { go_to, max_cycles }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnFailure {
    pub go_to: String,
    pub max_cycles: u32,
}

/// One ordered step in a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    pub kind: StepKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_failure: Option<OnFailure>,
}

impl Step {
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
                KernStepKind::Checks => "Checks".to_owned(),
                KernStepKind::FunctionalTests => "Tests funcionales".to_owned(),
                KernStepKind::BrowserTests => "Tests de navegador".to_owned(),
                KernStepKind::Commit => "Commit".to_owned(),
                KernStepKind::PullRequest => "Pull request".to_owned(),
                KernStepKind::ManualVerification => "Verificación manual".to_owned(),
            },
        }
    }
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

    pub fn step_index(&self, step_id: &str) -> Option<usize> {
        self.steps.iter().position(|s| s.id == step_id)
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

/// Optional workspace context for validating repository names and provider IDs.
#[derive(Debug, Clone, Default)]
pub struct WorkflowValidationContext {
    pub known_repos: Option<BTreeSet<String>>,
    pub known_providers: Option<BTreeSet<String>>,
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
