//! What a task is: its kind and its risk. The plan carries them so models can
//! be assigned by what the work needs; a plan without them stays valid.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TaskTraitError {
    #[error(
        "el tipo de task '{0}' no existe; los válidos son backend, frontend, migration, tests, docs, research, infra"
    )]
    UnknownKind(String),
    #[error("el riesgo '{0}' no existe; los válidos son low, medium, high")]
    UnknownRisk(String),
}

/// The kind of work of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum TaskKind {
    Backend,
    Frontend,
    Migration,
    Tests,
    Docs,
    Research,
    Infra,
}

impl TaskKind {
    pub const ALL: [Self; 7] = [
        Self::Backend,
        Self::Frontend,
        Self::Migration,
        Self::Tests,
        Self::Docs,
        Self::Research,
        Self::Infra,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Backend => "backend",
            Self::Frontend => "frontend",
            Self::Migration => "migration",
            Self::Tests => "tests",
            Self::Docs => "docs",
            Self::Research => "research",
            Self::Infra => "infra",
        }
    }
}

impl FromStr for TaskKind {
    type Err = TaskTraitError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wanted = text.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == wanted)
            .ok_or_else(|| TaskTraitError::UnknownKind(text.trim().to_owned()))
    }
}

impl TryFrom<String> for TaskKind {
    type Error = TaskTraitError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<TaskKind> for String {
    fn from(kind: TaskKind) -> Self {
        kind.as_str().to_owned()
    }
}

impl fmt::Display for TaskKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// How much a mistake in the task costs. Ordered from least to most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum TaskRisk {
    Low,
    Medium,
    High,
}

impl TaskRisk {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

impl FromStr for TaskRisk {
    type Err = TaskTraitError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim().to_ascii_lowercase().as_str() {
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            _ => Err(TaskTraitError::UnknownRisk(text.trim().to_owned())),
        }
    }
}

impl TryFrom<String> for TaskRisk {
    type Error = TaskTraitError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<TaskRisk> for String {
    fn from(risk: TaskRisk) -> Self {
        risk.as_str().to_owned()
    }
}

impl fmt::Display for TaskRisk {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_and_risk_round_trips_through_its_name() {
        for kind in TaskKind::ALL {
            assert_eq!(kind.as_str().parse::<TaskKind>(), Ok(kind));
        }
        for risk in [TaskRisk::Low, TaskRisk::Medium, TaskRisk::High] {
            assert_eq!(risk.as_str().parse::<TaskRisk>(), Ok(risk));
        }
        assert!(TaskRisk::Low < TaskRisk::High);
    }

    #[test]
    fn an_unknown_kind_or_risk_says_what_is_valid() {
        let kind = "frontned".parse::<TaskKind>().unwrap_err().to_string();
        assert!(
            kind.contains("'frontned'") && kind.contains("migration"),
            "{kind}"
        );
        let risk = "extreme".parse::<TaskRisk>().unwrap_err().to_string();
        assert!(
            risk.contains("'extreme'") && risk.contains("medium"),
            "{risk}"
        );
    }
}
