//! Typed errors for the workflow execution engine and Setter.

use protocol::WorkflowIssue;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid state: {0}")]
    InvalidState(String),

    #[error("workflow validation failed with {} error(s)", .0.len())]
    WorkflowInvalid(Vec<WorkflowIssue>),

    #[error("feature is not ready: {0}")]
    FeatureNotReady(String),

    #[error("brief version is stale: {0}")]
    BriefVersionStale(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error(transparent)]
    Store(#[from] store::StoreError),

    #[error(transparent)]
    Git(#[from] git::GitError),

    #[error(transparent)]
    Delivery(#[from] git::DeliveryError),

    #[error(transparent)]
    Agent(#[from] agents::AgentError),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
