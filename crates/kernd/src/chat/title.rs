//! A short title for a new session, written by the model after the first
//! message. Until it arrives the session carries the title the app made from the
//! message; if the model does not answer, that one stays.

use std::path::PathBuf;
use std::sync::Arc;

use agents::{
    AgentEvent, AgentProvider, IdlePolicy, PermissionMode, SessionRequest, SupervisedTurn,
    Supervision, TurnInput,
};
use kern_core::EnvPolicy;
use serde_json::{Value, json};
use store::ChatRecord;
use ulid::Ulid;

use super::{ChatShared, chat_summary_from_store, publish_chat_updated};

const MAX_TITLE_CHARS: usize = 60;
const MAX_MESSAGE_CHARS: usize = 2_000;
/// A title is a few words: the turn gets little time before the plain one stays.
const TITLE_TIMEOUT_SECONDS: u64 = 60;

const INSTRUCTIONS: &str = "You name a conversation from its first message. Write a short title that sums up what the user asks for: a noun phrase of 3 to 7 words, in the language of the message, like \"Portal cliente: horas y facturas por link\". No quotes, no final period, no emojis. Do not answer the message and do not use tools. Return only the JSON object.";

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title"],
        "properties": { "title": { "type": "string" } }
    })
}

/// Names the chat in the background; the first turn does not wait for it.
pub(super) fn spawn_title(shared: &ChatShared, chat: ChatRecord, first_message: String) {
    let shared = shared.clone();
    tokio::spawn(async move {
        let Some(title) = write_title(&shared, &chat, &first_message).await else {
            return;
        };
        let Ok(updated) = shared.store.update_chat_title(&chat.id, &title).await else {
            return;
        };
        publish_chat_updated(
            &shared.events,
            chat_summary_from_store(updated, &shared.secrets),
        );
    });
}

/// A cheap model of the provider when it offers one; otherwise the chat's own.
fn model_for_title(provider: &Arc<dyn AgentProvider>, chat: &ChatRecord) -> Option<String> {
    provider
        .models()
        .into_iter()
        .find(|model| {
            let id = model.id.to_ascii_lowercase();
            ["haiku", "mini", "flash", "lite"]
                .iter()
                .any(|cheap| id.contains(cheap))
        })
        .map(|model| model.id)
        .or_else(|| chat.model.clone())
}

async fn write_title(shared: &ChatShared, chat: &ChatRecord, message: &str) -> Option<String> {
    let provider = shared.providers.get(&chat.provider)?;
    let working_dir = PathBuf::from(&chat.working_dir);
    // The titling session reads nothing of the project: its profile has no
    // readable roots beyond its own directory.
    let profile = agents::filesystem_sandbox::provider_profile(
        &shared.data_dir,
        &[],
        &[],
        &[],
        std::slice::from_ref(&working_dir),
        &[],
    )
    .ok()?;
    let request = SessionRequest {
        role: "chat-title".to_owned(),
        working_dir,
        writable_roots: Vec::new(),
        readable_roots: Vec::new(),
        sandbox_profile: Some(profile),
        permission_mode: PermissionMode::ReadOnly,
        env_policy: EnvPolicy::minimal(),
        env_overrides: Default::default(),
        instructions: INSTRUCTIONS.to_owned(),
        output_schema: Some(schema()),
        model: model_for_title(&provider, chat),
        effort: None,
        timeout: std::time::Duration::from_secs(TITLE_TIMEOUT_SECONDS),
        redactor: shared.secrets.redactor(),
        skills: Vec::new(),
    };
    let session = provider.open_session(request).await.ok()?;
    let prompt: String = shared
        .secrets
        .redact(message)
        .chars()
        .take(MAX_MESSAGE_CHARS)
        .collect();
    let answer = one_turn(Arc::clone(&provider), &session, prompt).await;
    let _ = provider.close(session).await;
    clean_title(&answer?)
}

async fn one_turn(
    provider: Arc<dyn AgentProvider>,
    session: &agents::SessionHandle,
    prompt: String,
) -> Option<String> {
    let mut input = TurnInput::new(prompt);
    input.output_schema = Some(schema());
    input.timeout = Some(std::time::Duration::from_secs(TITLE_TIMEOUT_SECONDS));
    let policy = IdlePolicy::with_timeout(std::time::Duration::from_secs(TITLE_TIMEOUT_SECONDS));
    let supervision = Supervision::new(Ulid::generate().to_string(), policy);
    let mut stream = SupervisedTurn::start(provider, session, input, supervision)
        .await
        .ok()?;
    let mut text = None;
    while let Some(item) = stream.next().await {
        match item.ok()? {
            AgentEvent::Message {
                text: said,
                structured_output,
                ..
            } => text = Some(title_of(structured_output, &said)),
            AgentEvent::TurnCompleted {
                final_text,
                structured_output,
                ..
            } => {
                if structured_output.is_some() || text.is_none() {
                    text = Some(title_of(structured_output, &final_text));
                }
                break;
            }
            AgentEvent::TurnFailed { .. } => return None,
            _ => {}
        }
    }
    text
}

/// The `title` of the structured answer, or the plain text of a provider that
/// does not do structured output.
fn title_of(structured: Option<Value>, plain: &str) -> String {
    structured
        .as_ref()
        .and_then(|value| value.get("title"))
        .and_then(Value::as_str)
        .map_or_else(|| plain.to_owned(), str::to_owned)
}

/// One clean line: no quotes, no final period, within the limit.
fn clean_title(raw: &str) -> Option<String> {
    let line = raw.lines().find(|line| !line.trim().is_empty())?;
    let line = line
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '“' | '”' | '«' | '»'))
        .trim_end_matches(['.', '。'])
        .trim();
    if line.is_empty() {
        return None;
    }
    let title: String = line.chars().take(MAX_TITLE_CHARS).collect();
    Some(title.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_strips_quotes_and_the_final_period() {
        assert_eq!(
            clean_title("\"Portal cliente: horas y facturas por link.\"").as_deref(),
            Some("Portal cliente: horas y facturas por link")
        );
    }

    #[test]
    fn clean_title_takes_the_first_line_with_text() {
        assert_eq!(
            clean_title("\n\nSecciones de docs\nextra").as_deref(),
            Some("Secciones de docs")
        );
    }

    #[test]
    fn clean_title_rejects_an_empty_answer() {
        assert_eq!(clean_title("  \n \"\" "), None);
    }

    #[test]
    fn clean_title_is_cut_to_the_limit() {
        let long = "palabra ".repeat(30);
        let title = clean_title(&long).unwrap_or_default();
        assert!(title.chars().count() <= MAX_TITLE_CHARS);
    }

    #[test]
    fn title_of_prefers_the_structured_answer() {
        assert_eq!(
            title_of(Some(json!({ "title": "Uno" })), "dos"),
            "Uno".to_owned()
        );
        assert_eq!(title_of(None, "dos"), "dos".to_owned());
    }
}
