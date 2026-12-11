//! The team of a workspace (`team.*`) and the rules each project adds to its
//! agents (`project.agent_rules.*`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

/// What an agent does in the team.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TeamRole {
    /// Understands the request from the user's side: the Features Plan.
    Pm,
    /// Splits it into tasks, specifies each one and assigns it to a dev.
    TechLead,
    /// Builds tasks and reviews the tasks of other devs.
    Dev,
}

impl TeamRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pm => "pm",
            Self::TechLead => "tech_lead",
            Self::Dev => "dev",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pm" => Some(Self::Pm),
            "tech_lead" => Some(Self::TechLead),
            "dev" => Some(Self::Dev),
            _ => None,
        }
    }
}

/// One model an agent can run on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamAgent {
    pub id: String,
    pub name: String,
    pub role: TeamRole,
    /// Free text, such as "frontend" or "Rust". The Tech Lead assigns by it.
    pub specialty: String,
    pub rules: Vec<String>,
    /// The first is the primary model; the rest are used, in order, when it
    /// cannot run.
    pub model_chain: Vec<ModelRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamListParams {
    pub workspace_id: String,
}

/// Result of every `team.*` method: the whole team, Coordinator first, then Tech
/// Leads, then devs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamResult {
    pub agents: Vec<TeamAgent>,
}

/// Without `agentId` it creates an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamSaveAgentParams {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub name: String,
    pub role: TeamRole,
    #[serde(default)]
    pub specialty: String,
    #[serde(default)]
    pub rules: Vec<String>,
    pub model_chain: Vec<ModelRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamDeleteAgentParams {
    pub workspace_id: String,
    pub agent_id: String,
}

/// The rules a project adds to its agents, by agent id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAgentRulesResult {
    pub rules: BTreeMap<String, Vec<String>>,
}

/// No rules removes what the project added to that agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAgentRulesSetParams {
    pub project_id: String,
    pub agent_id: String,
    pub rules: Vec<String>,
}
