//! What the machine lacks for the tasks of a plan to run (`thread.environment`):
//! the providers its agents run on, `git`, `gh` and the tools its
//! repositories install with. Checked while the plan waits to be confirmed,
//! so the user hears about it before the tasks exist, not halfway through.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEnvironmentParams {
    pub thread_id: String,
    /// Probe the providers and `gh` again instead of using recent answers.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEnvironmentResult {
    /// Empty when nothing is missing.
    pub issues: Vec<EnvironmentIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentIssueKind {
    /// A provider some agent of the plan runs on is not installed.
    ProviderMissing,
    /// A provider some agent of the plan runs on is not logged in.
    ProviderLoggedOut,
    GitMissing,
    GhMissing,
    /// `gh` cannot open pull requests: not logged in or its token expired.
    GhLoggedOut,
    /// A tool a repository of the plan installs its dependencies with.
    ToolMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentIssue {
    pub kind: EnvironmentIssueKind,
    /// The provider id or the tool's command. Absent for `git` and `gh`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The agents of the plan that run on that provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// The repositories that need that tool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    /// Every agent on that provider has another ready one to go on with, so
    /// nothing stops: it is only worth knowing.
    #[serde(default)]
    pub covered: bool,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_issue_reads_as_the_renderer_expects() {
        let issue = EnvironmentIssue {
            kind: EnvironmentIssueKind::ProviderLoggedOut,
            subject: Some("claude".to_owned()),
            agents: vec!["Dev".to_owned()],
            repos: Vec::new(),
            covered: false,
        };
        let json = serde_json::to_value(&issue).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "provider_logged_out",
                "subject": "claude",
                "agents": ["Dev"],
                "covered": false
            })
        );
        let params: ThreadEnvironmentParams =
            serde_json::from_value(serde_json::json!({ "threadId": "t1" })).unwrap();
        assert!(!params.refresh);
    }
}
