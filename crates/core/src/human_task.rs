//! Pure domain model and validation for Human Tasks.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Category of user interaction required by a workflow step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanTaskKind {
    Question,
    Approval,
    Permission,
    MissingSetup,
    ManualVerification,
    DeliveryApproval,
    TechnicalBlock,
}

impl HumanTaskKind {
    pub const ALL: [HumanTaskKind; 7] = [
        HumanTaskKind::Question,
        HumanTaskKind::Approval,
        HumanTaskKind::Permission,
        HumanTaskKind::MissingSetup,
        HumanTaskKind::ManualVerification,
        HumanTaskKind::DeliveryApproval,
        HumanTaskKind::TechnicalBlock,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            HumanTaskKind::Question => "question",
            HumanTaskKind::Approval => "approval",
            HumanTaskKind::Permission => "permission",
            HumanTaskKind::MissingSetup => "missing_setup",
            HumanTaskKind::ManualVerification => "manual_verification",
            HumanTaskKind::DeliveryApproval => "delivery_approval",
            HumanTaskKind::TechnicalBlock => "technical_block",
        }
    }
}

impl fmt::Display for HumanTaskKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HumanTaskKind {
    type Err = HumanTaskError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "question" => Ok(HumanTaskKind::Question),
            "approval" => Ok(HumanTaskKind::Approval),
            "permission" => Ok(HumanTaskKind::Permission),
            "missing_setup" => Ok(HumanTaskKind::MissingSetup),
            "manual_verification" => Ok(HumanTaskKind::ManualVerification),
            "delivery_approval" => Ok(HumanTaskKind::DeliveryApproval),
            "technical_block" => Ok(HumanTaskKind::TechnicalBlock),
            other => Err(HumanTaskError::UnknownKind(other.to_owned())),
        }
    }
}

/// Lifecycle status of a Human Task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanTaskStatus {
    Pending,
    Resolved,
    Cancelled,
}

impl HumanTaskStatus {
    pub const ALL: [HumanTaskStatus; 3] = [
        HumanTaskStatus::Pending,
        HumanTaskStatus::Resolved,
        HumanTaskStatus::Cancelled,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            HumanTaskStatus::Pending => "pending",
            HumanTaskStatus::Resolved => "resolved",
            HumanTaskStatus::Cancelled => "cancelled",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, HumanTaskStatus::Resolved | HumanTaskStatus::Cancelled)
    }
}

impl fmt::Display for HumanTaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HumanTaskStatus {
    type Err = HumanTaskError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(HumanTaskStatus::Pending),
            "resolved" => Ok(HumanTaskStatus::Resolved),
            "cancelled" => Ok(HumanTaskStatus::Cancelled),
            other => Err(HumanTaskError::UnknownStatus(other.to_owned())),
        }
    }
}

/// One selectable response option offered on a Human Task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanTaskOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// User response submitted to resolve a Human Task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HumanTaskResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl HumanTaskResponse {
    pub fn is_empty(&self) -> bool {
        let has_option = self
            .selected_option
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_text = self.text.as_deref().is_some_and(|s| !s.trim().is_empty());
        let has_data = self.data.as_ref().is_some_and(|v| !v.is_null());
        !has_option && !has_text && !has_data
    }
}

/// Pure domain representation of a Human Task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HumanTask {
    pub id: String,
    pub feature_id: String,
    pub step: String,
    pub kind: HumanTaskKind,
    pub title: String,
    pub instructions_md: String,
    pub options: Vec<HumanTaskOption>,
    pub expected_response: String,
    pub status: HumanTaskStatus,
    pub response: Option<HumanTaskResponse>,
    pub created_at_ms: i64,
    pub resolved_at_ms: Option<i64>,
}

/// Errors produced when validating Human Tasks or responses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HumanTaskError {
    #[error("unknown human task kind: {0}")]
    UnknownKind(String),

    #[error("unknown human task status: {0}")]
    UnknownStatus(String),

    #[error("human task '{task_id}' is already resolved")]
    AlreadyResolved { task_id: String },

    #[error("human task '{task_id}' is already cancelled")]
    AlreadyCancelled { task_id: String },

    #[error("human task title must not be empty")]
    EmptyTitle,

    #[error("human task step must not be empty")]
    EmptyStep,

    #[error("human task option id and label must not be empty")]
    EmptyOptionField,

    #[error("duplicate human task option id: '{id}'")]
    DuplicateOptionId { id: String },

    #[error("human task response must include a selected option, text, or data")]
    EmptyResponse,

    #[error("selected option '{selected}' is not one of the allowed options: {allowed:?}")]
    InvalidOption {
        selected: String,
        allowed: Vec<String>,
    },
}

/// Validates fields of a newly constructed Human Task.
pub fn validate_new_human_task(
    step: &str,
    title: &str,
    options: &[HumanTaskOption],
) -> Result<(), HumanTaskError> {
    if step.trim().is_empty() {
        return Err(HumanTaskError::EmptyStep);
    }
    if title.trim().is_empty() {
        return Err(HumanTaskError::EmptyTitle);
    }
    let mut seen = BTreeSet::new();
    for option in options {
        if option.id.trim().is_empty() || option.label.trim().is_empty() {
            return Err(HumanTaskError::EmptyOptionField);
        }
        if !seen.insert(option.id.as_str()) {
            return Err(HumanTaskError::DuplicateOptionId {
                id: option.id.clone(),
            });
        }
    }
    Ok(())
}

/// Validates that `response` can resolve `task` given its current status and options.
pub fn validate_human_task_response(
    task: &HumanTask,
    response: &HumanTaskResponse,
) -> Result<(), HumanTaskError> {
    match task.status {
        HumanTaskStatus::Resolved => {
            return Err(HumanTaskError::AlreadyResolved {
                task_id: task.id.clone(),
            });
        }
        HumanTaskStatus::Cancelled => {
            return Err(HumanTaskError::AlreadyCancelled {
                task_id: task.id.clone(),
            });
        }
        HumanTaskStatus::Pending => {}
    }

    if response.is_empty() {
        return Err(HumanTaskError::EmptyResponse);
    }

    if let Some(selected) = response.selected_option.as_deref()
        && !task.options.is_empty()
        && !task.options.iter().any(|opt| opt.id == selected)
    {
        return Err(HumanTaskError::InvalidOption {
            selected: selected.to_owned(),
            allowed: task.options.iter().map(|opt| opt.id.clone()).collect(),
        });
    }

    Ok(())
}

/// Purely resolves a pending [`HumanTask`], returning the updated task.
pub fn resolve_human_task(
    task: &HumanTask,
    response: HumanTaskResponse,
    resolved_at_ms: i64,
) -> Result<HumanTask, HumanTaskError> {
    validate_human_task_response(task, &response)?;
    let mut updated = task.clone();
    updated.status = HumanTaskStatus::Resolved;
    updated.response = Some(response);
    updated.resolved_at_ms = Some(resolved_at_ms);
    Ok(updated)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn sample_task(status: HumanTaskStatus) -> HumanTask {
        HumanTask {
            id: "t1".to_owned(),
            feature_id: "f1".to_owned(),
            step: "plan_approval".to_owned(),
            kind: HumanTaskKind::Approval,
            title: "Approve technical plan".to_owned(),
            instructions_md: "Review the **plan** and decide.".to_owned(),
            options: vec![
                HumanTaskOption {
                    id: "approve".to_owned(),
                    label: "Approve".to_owned(),
                    description: None,
                },
                HumanTaskOption {
                    id: "revise".to_owned(),
                    label: "Request changes".to_owned(),
                    description: Some("Send back with notes".to_owned()),
                },
            ],
            expected_response: "Select approve or revise".to_owned(),
            status,
            response: None,
            created_at_ms: 1_000,
            resolved_at_ms: None,
        }
    }

    #[test]
    fn human_task_kinds_and_statuses_roundtrip() {
        for kind in HumanTaskKind::ALL {
            assert_eq!(HumanTaskKind::from_str(kind.as_str()).unwrap(), kind);
            assert_eq!(kind.to_string(), kind.as_str());
        }
        assert!(HumanTaskKind::from_str("invalid").is_err());

        for status in HumanTaskStatus::ALL {
            assert_eq!(HumanTaskStatus::from_str(status.as_str()).unwrap(), status);
            assert_eq!(status.to_string(), status.as_str());
        }
        assert!(!HumanTaskStatus::Pending.is_terminal());
        assert!(HumanTaskStatus::Resolved.is_terminal());
        assert!(HumanTaskStatus::Cancelled.is_terminal());
        assert!(HumanTaskStatus::from_str("invalid").is_err());
    }

    #[test]
    fn human_task_validates_creation_and_responses() {
        let task = sample_task(HumanTaskStatus::Pending);
        assert!(validate_new_human_task(&task.step, &task.title, &task.options).is_ok());

        assert_eq!(
            validate_new_human_task(" ", "Title", &[]),
            Err(HumanTaskError::EmptyStep)
        );
        assert_eq!(
            validate_new_human_task("step", "", &[]),
            Err(HumanTaskError::EmptyTitle)
        );
        assert_eq!(
            validate_new_human_task(
                "step",
                "Title",
                &[
                    HumanTaskOption {
                        id: "dup".to_owned(),
                        label: "A".to_owned(),
                        description: None,
                    },
                    HumanTaskOption {
                        id: "dup".to_owned(),
                        label: "B".to_owned(),
                        description: None,
                    },
                ],
            ),
            Err(HumanTaskError::DuplicateOptionId {
                id: "dup".to_owned()
            })
        );

        let valid_resp = HumanTaskResponse {
            selected_option: Some("approve".to_owned()),
            text: Some("Looks good".to_owned()),
            data: None,
        };
        let resolved = resolve_human_task(&task, valid_resp.clone(), 2_000).unwrap();
        assert_eq!(resolved.status, HumanTaskStatus::Resolved);
        assert_eq!(resolved.resolved_at_ms, Some(2_000));

        // Responding again to a resolved task fails cleanly.
        assert_eq!(
            validate_human_task_response(&resolved, &valid_resp),
            Err(HumanTaskError::AlreadyResolved {
                task_id: "t1".to_owned()
            })
        );

        // Responding to a cancelled task fails cleanly.
        let cancelled = sample_task(HumanTaskStatus::Cancelled);
        assert_eq!(
            validate_human_task_response(&cancelled, &valid_resp),
            Err(HumanTaskError::AlreadyCancelled {
                task_id: "t1".to_owned()
            })
        );

        // Empty response is rejected.
        assert_eq!(
            validate_human_task_response(&task, &HumanTaskResponse::default()),
            Err(HumanTaskError::EmptyResponse)
        );

        // Unknown option is rejected.
        assert!(matches!(
            validate_human_task_response(
                &task,
                &HumanTaskResponse {
                    selected_option: Some("unknown".to_owned()),
                    text: None,
                    data: None,
                }
            ),
            Err(HumanTaskError::InvalidOption { .. })
        ));
    }
}
