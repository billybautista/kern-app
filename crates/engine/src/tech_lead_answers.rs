//! The Tech Lead answers a developer's question before it reaches the user.
//!
//! Most questions of a developer are about the plan: what another task builds,
//! which branch holds its work, the contract between two tasks. The Tech Lead
//! wrote the plan and can read the worktree and its git history, so it answers
//! those; the user is asked only for what is theirs to decide.

use agents::{PermissionMode, SessionRequest};
use kern_core::EnvPolicy;
use serde_json::{Value, json};

use crate::delegated::DeveloperQuestion;
use crate::engine_handle::EngineShared;

const MAX_ANSWER_CHARS: usize = 4_000;

const INSTRUCTIONS: &str = "You are the Tech Lead of this project. A developer building a task asks you a question. Answer it yourself whenever you can: how the plan fits together, what another task builds, which branch holds the work of a task this one depends on (the work of a dependency that is not merged yet is on its own branch of the same repository: tell the developer to `git merge <branch>` in its worktree), the contract between tasks, a technical approach or a name. You can read the worktree and its git history; check it before you say something exists or is missing, and change nothing. Return `action` \"answer\" with a concrete answer the developer can act on. Return `action` \"ask_user\" only when it needs a decision that is the user's (product or business, a change of scope, a cost), needs credentials or secrets, or you cannot tell from the plan and the repository. Never invent facts.";

/// What the Tech Lead is told about the dependencies of the task.
pub(crate) struct Dependency {
    pub readable_id: String,
    pub title: String,
    pub status: String,
    pub branches: Vec<String>,
}

pub(crate) struct QuestionInput<'a> {
    pub readable_id: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub step_id: &'a str,
    pub question: &'a DeveloperQuestion,
    pub dependencies: &'a [Dependency],
}

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["action", "answer"],
        "properties": {
            "action": { "type": "string", "enum": ["answer", "ask_user"] },
            "answer": { "type": "string" }
        }
    })
}

pub(crate) fn prompt(input: &QuestionInput<'_>) -> String {
    let mut text = format!(
        "Task {}: {}\n\n{}\n\nStep: {}\n\nThe developer asks:\n{}\n",
        input.readable_id, input.title, input.description, input.step_id, input.question.question
    );
    if !input.question.why.is_empty() {
        text.push_str(&format!("\nWhy it asks: {}\n", input.question.why));
    }
    if input.dependencies.is_empty() {
        text.push_str("\nThis task depends on no other task.\n");
    } else {
        text.push_str("\nTasks this one depends on:\n");
        for dependency in input.dependencies {
            let branches = if dependency.branches.is_empty() {
                "no branch".to_owned()
            } else {
                dependency
                    .branches
                    .iter()
                    .map(|branch| format!("`{branch}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            text.push_str(&format!(
                "- {} «{}», {}, branch {branches}\n",
                dependency.readable_id, dependency.title, dependency.status
            ));
        }
    }
    text.push_str(
        "\nYour working directory is the developer's worktree: read it and its git history.",
    );
    text
}

/// The answer, when the Tech Lead gave one. `None` leaves the question to the
/// user: the Tech Lead asked for them, said nothing usable, or could not run.
pub(crate) fn parse_answer(value: &Value) -> Option<String> {
    if value.get("action")?.as_str()? != "answer" {
        return None;
    }
    let answer = value.get("answer")?.as_str()?.trim();
    (!answer.is_empty()).then(|| answer.chars().take(MAX_ANSWER_CHARS).collect())
}

/// Asks the Tech Lead, in the worktree of the task, read-only.
pub(crate) async fn ask(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    question: &DeveloperQuestion,
) -> Option<String> {
    let feature = shared.store.get_feature(feature_id).await.ok()?;
    let workspace = shared.store.feature_workspace(feature_id).await.ok()?;
    let worktree = shared
        .store
        .list_feature_worktrees(feature_id)
        .await
        .ok()?
        .into_iter()
        .find(|worktree| worktree.state == store::WorktreeState::Active)?;
    let working_dir = std::path::PathBuf::from(&worktree.path);

    let mut dependencies = Vec::new();
    if let Some(cover) = crate::backlog_run::cover_of(shared, feature_id)
        .await
        .ok()?
    {
        for dependency_id in &cover.dependencies {
            let dependency = shared.store.get_feature(dependency_id).await.ok()?;
            let branches = shared
                .store
                .list_feature_worktrees(dependency_id)
                .await
                .ok()?
                .into_iter()
                .map(|worktree| worktree.branch)
                .collect();
            dependencies.push(Dependency {
                readable_id: dependency.readable_id,
                title: dependency.title,
                status: dependency.status,
                branches,
            });
        }
    }

    let (provider, model) =
        crate::pr_text::writer_of(shared, feature_id, &workspace.workspace.id, true).await?;
    let sandbox_profile = shared
        .agent_filesystem_profile(&workspace.repositories, &working_dir, &[])
        .ok()?;
    let request = SessionRequest {
        role: "tech-lead-answers".to_owned(),
        sandbox_profile: Some(sandbox_profile),
        working_dir,
        writable_roots: Vec::new(),
        readable_roots: Vec::new(),
        permission_mode: PermissionMode::ReadOnly,
        env_policy: EnvPolicy::minimal(),
        env_overrides: Default::default(),
        instructions: INSTRUCTIONS.to_owned(),
        output_schema: Some(schema()),
        model,
        effort: None,
        timeout: std::time::Duration::from_secs(300),
        redactor: shared.redactor.clone(),
        skills: Vec::new(),
    };
    let prompt = prompt(&QuestionInput {
        readable_id: &feature.readable_id,
        title: &feature.title,
        description: &feature.description,
        step_id,
        question,
        dependencies: &dependencies,
    });
    let session = provider.open_session(request).await.ok()?;
    let policy = shared
        .idle_policy_of_workspace(&workspace.workspace.id)
        .await;
    let value = crate::pr_text::one_turn(
        std::sync::Arc::clone(&provider),
        policy,
        &session,
        prompt,
        schema(),
    )
    .await;
    let _ = provider.close(session).await;
    parse_answer(&value?).map(|answer| shared.redactor.redact(&answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question() -> DeveloperQuestion {
        DeveloperQuestion {
            id: "q1".to_owned(),
            question: "Where is buildPortalSnapshot?".to_owned(),
            why: "The plan imports it".to_owned(),
            blocking: true,
            assumption: String::new(),
        }
    }

    #[test]
    fn the_tech_lead_is_told_which_branches_hold_the_work_it_depends_on() {
        let question = question();
        let dependencies = [Dependency {
            readable_id: "FEAT-032".to_owned(),
            title: "API del portal".to_owned(),
            status: "completed".to_owned(),
            branches: vec!["feat/api-portal".to_owned()],
        }];
        let text = prompt(&QuestionInput {
            readable_id: "FEAT-033",
            title: "Panel",
            description: "Builds the panel",
            step_id: "developer",
            question: &question,
            dependencies: &dependencies,
        });
        assert!(text.contains("Where is buildPortalSnapshot?"));
        assert!(text.contains("The plan imports it"));
        assert!(text.contains("FEAT-032 «API del portal», completed, branch `feat/api-portal`"));
    }

    #[test]
    fn only_an_answer_goes_to_the_developer() {
        assert_eq!(
            parse_answer(&json!({ "action": "answer", "answer": " git merge x " })),
            Some("git merge x".to_owned())
        );
        assert_eq!(
            parse_answer(&json!({ "action": "ask_user", "answer": "which price?" })),
            None
        );
        assert_eq!(
            parse_answer(&json!({ "action": "answer", "answer": "  " })),
            None
        );
        assert_eq!(parse_answer(&json!({ "answer": "x" })), None);
    }
}
