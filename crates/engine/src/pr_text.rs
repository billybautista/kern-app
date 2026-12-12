//! Pull request title and body written by an agent when the workflow's review
//! or pull-request step carries rules about them (language, style, template).
//! Without such rules Kern keeps its plain default text, and any failure of the
//! drafting turn falls back to that default: the PR text is never a blocker.

use std::path::Path;
use std::sync::Arc;

use agents::{
    AgentEvent, AgentProvider, PermissionMode, SessionRequest, SupervisedTurn, Supervision,
    TurnInput,
};
use kern_core::EnvPolicy;
use serde_json::{Value, json};
use store::Repository;

use crate::engine_handle::EngineShared;
use crate::workflow_model::{Deliverable, KernStepKind, StepKind, Workflow};

const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 20_000;

/// The rules that shape the PR text: those of the pull-request step and of the
/// review steps, in workflow order.
pub(crate) fn pr_rules(workflow: &Workflow) -> Vec<String> {
    workflow
        .steps
        .iter()
        .filter(|step| match &step.kind {
            StepKind::Kern { kern } => *kern == KernStepKind::PullRequest,
            StepKind::Agent { agent_id } => workflow
                .agents
                .iter()
                .any(|agent| &agent.id == agent_id && agent.deliverable == Deliverable::Review),
            StepKind::Approval { .. } => false,
        })
        .flat_map(|step| step.rules.iter().cloned())
        .collect()
}

pub(crate) struct PrTextInput<'a> {
    pub feature_id: &'a str,
    pub workspace_id: &'a str,
    pub repos: &'a [Repository],
    pub title: &'a str,
    pub description: &'a str,
    pub repo_name: &'a str,
    pub files: &'a [String],
    pub working_dir: &'a Path,
    pub rules: &'a [String],
}

/// The Coordinator of the team writes the text, with the first of its models
/// whose provider is installed, logged in and not held by a limit; without
/// one, another provider that is, and last the engine's default provider.
pub(crate) async fn writer(
    shared: &EngineShared,
    feature_id: &str,
    workspace_id: &str,
) -> Option<(Arc<dyn AgentProvider>, Option<String>)> {
    writer_of(shared, feature_id, workspace_id, false).await
}

/// The Coordinator's models, or the Tech Lead's with `tech_lead`, under the
/// same rules as [`writer`].
pub(crate) async fn writer_of(
    shared: &EngineShared,
    feature_id: &str,
    workspace_id: &str,
    tech_lead: bool,
) -> Option<(Arc<dyn AgentProvider>, Option<String>)> {
    let project = shared
        .store
        .thread_of_feature(feature_id)
        .await
        .ok()
        .map(|thread| thread.project_id);
    let team = crate::team_workflow::load(shared, workspace_id, project.as_deref())
        .await
        .ok()?;
    let chain: Vec<(String, Option<String>)> = if tech_lead {
        team.tech_lead()
    } else {
        team.pm()
    }
    .map(|pm| {
        pm.model_chain
            .iter()
            .map(|model| (model.provider.clone(), model.model.clone()))
            .collect()
    })
    .unwrap_or_default();
    let snapshot = shared.providers.list().await;
    let now = shared.clock.now_ms();
    let ready: Vec<String> = snapshot
        .providers
        .iter()
        .filter(|entry| {
            entry.status.installed
                && entry.status.authenticated != agents::AuthState::Unauthenticated
                && shared.usage_limits.blocked_until(&entry.id, now).is_none()
        })
        .map(|entry| entry.id.clone())
        .collect();
    let chosen = pick_writer(&chain, &ready)
        .and_then(|(id, model)| Some((shared.providers.get(&id)?, model)));
    match chosen {
        Some(found) => Some(found),
        None => shared.default_provider().ok().map(|p| (p, None)),
    }
}

/// The first model of `chain` on a ready provider, else the first ready
/// provider with its default model.
fn pick_writer(
    chain: &[(String, Option<String>)],
    ready: &[String],
) -> Option<(String, Option<String>)> {
    chain
        .iter()
        .find(|(provider, _)| ready.contains(provider))
        .cloned()
        .or_else(|| ready.first().map(|provider| (provider.clone(), None)))
}

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "body"],
        "properties": {
            "title": { "type": "string" },
            "body": { "type": "string" }
        }
    })
}

fn instructions(rules: &[String]) -> String {
    let mut text = String::from(
        "You write the title and body of a pull request for finished work. Return only the JSON object. Describe what changed and why, from the task and the list of changed files. Do not include secrets or invent results that were not given to you.\n\n## Rules for the pull request text\n",
    );
    for rule in rules {
        text.push_str(&format!("- {rule}\n"));
    }
    text
}

/// Drafts the text under the step rules, or returns `None` when there is
/// nothing to follow or the turn did not produce a usable answer.
pub(crate) async fn draft(
    shared: &EngineShared,
    input: PrTextInput<'_>,
) -> Option<(String, String)> {
    if input.rules.is_empty() {
        return None;
    }
    let (provider, model) = writer(shared, input.feature_id, input.workspace_id).await?;
    // Without its sandbox profile the session does not run at all.
    let sandbox_profile = shared
        .agent_filesystem_profile(input.repos, input.working_dir, &[])
        .ok()?;
    let request = SessionRequest {
        role: "pr-text".to_owned(),
        sandbox_profile: Some(sandbox_profile),
        working_dir: input.working_dir.to_path_buf(),
        writable_roots: Vec::new(),
        readable_roots: Vec::new(),
        permission_mode: PermissionMode::ReadOnly,
        env_policy: EnvPolicy::minimal(),
        env_overrides: Default::default(),
        instructions: instructions(input.rules),
        output_schema: Some(schema()),
        model,
        effort: None,
        timeout: agents::DEFAULT_TURN_TIMEOUT,
        redactor: shared.redactor.clone(),
        skills: Vec::new(),
    };
    let prompt = format!(
        "Task: {}\n\n{}\n\nRepository: {}\nChanged files:\n{}",
        input.title,
        input.description,
        input.repo_name,
        input
            .files
            .iter()
            .map(|file| format!("- {file}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let session = provider.open_session(request).await.ok()?;
    let policy = shared.idle_policy_of_workspace(input.workspace_id).await;
    let answer = one_turn(Arc::clone(&provider), policy, &session, prompt, schema()).await;
    let _ = provider.close(session).await;
    let value = answer?;
    let title = value
        .get("title")?
        .as_str()?
        .lines()
        .next()?
        .trim()
        .to_owned();
    let body = value.get("body")?.as_str()?.trim().to_owned();
    if title.is_empty() || body.is_empty() {
        return None;
    }
    let title: String = shared
        .redactor
        .redact(&title)
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
    let body: String = shared
        .redactor
        .redact(&body)
        .chars()
        .take(MAX_BODY_CHARS)
        .collect();
    Some((title, body))
}

/// One turn of `session` that must answer with JSON under `schema`.
pub(crate) async fn one_turn(
    provider: Arc<dyn AgentProvider>,
    policy: agents::IdlePolicy,
    session: &agents::SessionHandle,
    prompt: String,
    schema: Value,
) -> Option<Value> {
    let mut turn_input = TurnInput::new(prompt);
    turn_input.output_schema = Some(schema);
    let supervision = Supervision::new(ulid::Ulid::generate().to_string(), policy);
    let mut stream = SupervisedTurn::start(provider, session, turn_input, supervision)
        .await
        .ok()?;
    let mut structured = None;
    while let Some(item) = stream.next().await {
        match item.ok()? {
            AgentEvent::Message {
                structured_output, ..
            } => structured = structured_output.or(structured),
            AgentEvent::TurnCompleted {
                structured_output, ..
            } => {
                structured = structured_output.or(structured);
                break;
            }
            AgentEvent::TurnFailed { .. } => return None,
            _ => {}
        }
    }
    structured
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_writer_skips_models_whose_provider_cannot_run() {
        let chain = vec![
            ("claude".to_owned(), Some("opus".to_owned())),
            ("codex".to_owned(), None),
        ];
        let ready = vec!["codex".to_owned(), "cursor".to_owned()];
        assert_eq!(
            pick_writer(&chain, &ready),
            Some(("codex".to_owned(), None))
        );
        let only_other = vec!["cursor".to_owned()];
        assert_eq!(
            pick_writer(&chain, &only_other),
            Some(("cursor".to_owned(), None))
        );
        assert_eq!(pick_writer(&chain, &[]), None);
    }

    #[test]
    fn instructions_carry_every_rule() {
        let text = instructions(&["Escribí en español".to_owned(), "Sin emojis".to_owned()]);
        assert!(text.contains("- Escribí en español"));
        assert!(text.contains("- Sin emojis"));
    }
}
