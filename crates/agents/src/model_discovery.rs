//! Asks each CLI which models the account can use, without starting a turn.
//!
//! The answers may carry account details, so only model ids, names and effort
//! levels are kept. Any failure leaves the previous catalog in place.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::contract::ProviderModel;
use crate::error::AgentError;
use crate::supervisor::{ProcessSupervisor, SpawnSpec, StdioConfig};
use crate::transport::{DEFAULT_MAX_LINE_BYTES, StdioJsonRpc, StdioJsonl};

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
/// Models change with CLI releases, so asking on every status check is waste.
const CATALOG_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Default)]
struct CatalogState {
    asked_at: Option<Instant>,
    models: Vec<ProviderModel>,
}

/// Last list of models a CLI reported.
#[derive(Debug, Default)]
pub(crate) struct ModelCatalog {
    state: Mutex<CatalogState>,
}

impl ModelCatalog {
    /// The reported models, or `fallback` while the CLI has not answered.
    pub(crate) fn models_or(
        &self,
        fallback: impl FnOnce() -> Vec<ProviderModel>,
    ) -> Vec<ProviderModel> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.models.is_empty() {
            fallback()
        } else {
            state.models.clone()
        }
    }

    /// True when it is time to ask again. Claims the attempt, so a CLI that
    /// fails is not asked on every check either.
    pub(crate) fn claim_refresh(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.asked_at.is_some_and(|at| at.elapsed() < CATALOG_TTL) {
            return false;
        }
        state.asked_at = Some(Instant::now());
        true
    }

    pub(crate) fn store(&self, models: Vec<ProviderModel>) {
        if !models.is_empty() {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.models = models;
        }
    }
}

/// A model of a fallback catalog.
pub(crate) fn fallback_model(id: &str, name: &str, is_default: bool) -> ProviderModel {
    ProviderModel {
        id: id.to_owned(),
        name: name.to_owned(),
        is_default,
        efforts: Vec::new(),
    }
}

fn piped_spec(binary: &Path, args: &[&str]) -> SpawnSpec {
    let mut spec = SpawnSpec::new(binary.to_string_lossy().into_owned(), std::env::temp_dir());
    spec.args = args.iter().map(|arg| (*arg).to_owned()).collect();
    spec.stdin = StdioConfig::Piped;
    spec.stderr = StdioConfig::Null;
    spec
}

pub(crate) async fn discover_claude_models(
    binary: &Path,
    supervisor: &ProcessSupervisor,
) -> Result<Vec<ProviderModel>, AgentError> {
    let mut child = supervisor.spawn(piped_spec(
        binary,
        &[
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
        ],
    ))?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.cancel().await;
        return Err(AgentError::InvalidRequest(
            "claude child stdio was not piped".to_owned(),
        ));
    };
    let mut channel = StdioJsonl::new(stdout, stdin, DEFAULT_MAX_LINE_BYTES);
    let ask = async {
        channel
            .write_json(&json!({
                "type": "control_request",
                "request_id": "kern-models",
                "request": { "subtype": "initialize" }
            }))
            .await?;
        while let Some(message) = channel.read_value().await? {
            if message["type"] == "control_response" {
                return Ok(parse_claude_models(&message["response"]["response"]));
            }
        }
        Ok(Vec::new())
    };
    let result = tokio::time::timeout(DISCOVERY_TIMEOUT, ask).await;
    child.cancel().await;
    result.unwrap_or(Err(AgentError::Timeout(DISCOVERY_TIMEOUT)))
}

pub(crate) async fn discover_codex_models(
    binary: &Path,
    supervisor: &ProcessSupervisor,
) -> Result<Vec<ProviderModel>, AgentError> {
    let mut child = supervisor.spawn(piped_spec(binary, &["app-server"]))?;
    // The channels stay alive until the answer: dropping them closes the reader.
    let (rpc, _channels) = match StdioJsonRpc::from_child(&mut child, DEFAULT_MAX_LINE_BYTES) {
        Ok(pair) => pair,
        Err(err) => {
            child.cancel().await;
            return Err(err);
        }
    };
    let ask = async {
        let client = json!({
            "clientInfo": {
                "name": "kern",
                "title": "Kern",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        rpc.request("initialize", Some(client), DISCOVERY_TIMEOUT)
            .await?;
        rpc.notify("initialized", Some(json!({}))).await?;
        let list = rpc
            .request("model/list", Some(json!({})), DISCOVERY_TIMEOUT)
            .await?;
        Ok(parse_codex_models(&list))
    };
    let result = tokio::time::timeout(DISCOVERY_TIMEOUT, ask).await;
    child.cancel().await;
    result.unwrap_or(Err(AgentError::Timeout(DISCOVERY_TIMEOUT)))
}

pub(crate) async fn discover_cursor_models(
    binary: &Path,
    supervisor: &ProcessSupervisor,
) -> Result<Vec<ProviderModel>, AgentError> {
    let mut spec = piped_spec(binary, &["models"]);
    spec.stdin = StdioConfig::Null;
    let output = supervisor.run_to_output(spec, DISCOVERY_TIMEOUT).await?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    Ok(parse_cursor_models(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

/// `agy acp` lists a model once per effort (`claude-sonnet-5-5-high`), so the
/// suffix is folded back into the efforts of one model.
pub(crate) async fn discover_antigravity_models(
    binary: &Path,
    supervisor: &ProcessSupervisor,
) -> Result<Vec<ProviderModel>, AgentError> {
    let mut spec = piped_spec(binary, &["acp"]);
    spec.stdout = StdioConfig::Piped;
    let mut child = supervisor.spawn(spec)?;
    let (rpc, _channels) = match StdioJsonRpc::from_child(&mut child, DEFAULT_MAX_LINE_BYTES) {
        Ok(pair) => pair,
        Err(err) => {
            child.cancel().await;
            return Err(err);
        }
    };
    let ask = async {
        rpc.request(
            "initialize",
            Some(json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false,
                },
            })),
            DISCOVERY_TIMEOUT,
        )
        .await?;
        let created = rpc
            .request(
                "session/new",
                Some(json!({ "cwd": std::env::temp_dir(), "mcpServers": [] })),
                DISCOVERY_TIMEOUT,
            )
            .await?;
        Ok(parse_antigravity_models(&created["models"]))
    };
    let result = tokio::time::timeout(DISCOVERY_TIMEOUT, ask).await;
    child.cancel().await;
    result.unwrap_or(Err(AgentError::Timeout(DISCOVERY_TIMEOUT)))
}

const ANTIGRAVITY_EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];

fn split_antigravity_effort(model_id: &str) -> (&str, Option<&'static str>) {
    for effort in ANTIGRAVITY_EFFORTS {
        if let Some(family) = model_id
            .strip_suffix(effort)
            .and_then(|rest| rest.strip_suffix('-'))
        {
            return (family, Some(effort));
        }
    }
    (model_id, None)
}

fn parse_antigravity_models(models: &Value) -> Vec<ProviderModel> {
    let current = text(models, "currentModelId")
        .map(|id| split_antigravity_effort(id).0)
        .unwrap_or_default();
    let mut grouped: Vec<ProviderModel> = Vec::new();
    for entry in list(models, "availableModels") {
        let Some(model_id) = text(entry, "modelId") else {
            continue;
        };
        let (family, effort) = split_antigravity_effort(model_id);
        let index = match grouped.iter().position(|model| model.id == family) {
            Some(index) => index,
            None => {
                let name = text(entry, "name").unwrap_or(family);
                let name = match (effort, name.rsplit_once(" (")) {
                    (Some(_), Some((base, tail))) if tail.ends_with(')') => base,
                    _ => name,
                };
                grouped.push(ProviderModel {
                    id: family.to_owned(),
                    name: name.to_owned(),
                    is_default: family == current,
                    efforts: Vec::new(),
                });
                grouped.len() - 1
            }
        };
        if let Some(effort) = effort {
            grouped[index].efforts.push(effort.to_owned());
        }
    }
    for model in &mut grouped {
        model.efforts.sort_by_key(|effort| {
            ANTIGRAVITY_EFFORTS
                .iter()
                .position(|known| known == effort)
                .unwrap_or(usize::MAX)
        });
    }
    grouped
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|text| !text.trim().is_empty())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// `default` is an alias of another entry: that entry is the default one.
fn parse_claude_models(response: &Value) -> Vec<ProviderModel> {
    let entries = list(response, "models");
    let default = entries
        .iter()
        .find(|entry| entry["value"] == "default")
        .and_then(|entry| text(entry, "resolvedModel"));
    entries
        .iter()
        .filter(|entry| entry["value"] != "default")
        .filter_map(|entry| {
            let id = text(entry, "value")?;
            Some(ProviderModel {
                id: id.to_owned(),
                name: text(entry, "displayName").unwrap_or(id).to_owned(),
                is_default: default.is_some() && text(entry, "resolvedModel") == default,
                efforts: list(entry, "supportedEffortLevels")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
}

fn parse_codex_models(response: &Value) -> Vec<ProviderModel> {
    list(response, "data")
        .iter()
        .filter(|entry| entry["hidden"] != true)
        .filter_map(|entry| {
            let id = text(entry, "model").or_else(|| text(entry, "id"))?;
            Some(ProviderModel {
                id: id.to_owned(),
                name: text(entry, "displayName").unwrap_or(id).to_owned(),
                is_default: entry["isDefault"] == true,
                efforts: list(entry, "supportedReasoningEfforts")
                    .iter()
                    .filter_map(|effort| text(effort, "reasoningEffort"))
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
}

/// Lines such as `  - gpt-5` or `  * grok-4 (default)`. The CLI does not say
/// which efforts each model takes, so none is offered.
fn parse_cursor_models(output: &str) -> Vec<ProviderModel> {
    output
        .lines()
        .skip_while(|line| !line.trim().eq_ignore_ascii_case("available models:"))
        .filter_map(|line| {
            let line = line.trim();
            let entry = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))?;
            let id = entry.split_whitespace().next()?;
            (id != "default").then(|| fallback_model(id, id, entry.ends_with("(default)")))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn claude_default_alias_marks_the_model_it_resolves_to() {
        let models = parse_claude_models(&json!({
            "account": { "email": "someone@example.com" },
            "models": [
                { "value": "default", "resolvedModel": "big-2", "displayName": "Default" },
                { "value": "big", "resolvedModel": "big-2", "displayName": "Big 2",
                  "supportedEffortLevels": ["low", "high"] },
                { "value": "small", "resolvedModel": "small-1", "displayName": "Small 1" }
            ]
        }));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "big");
        assert!(models[0].is_default);
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert!(!models[1].is_default);
        assert!(models[1].efforts.is_empty());
    }

    #[test]
    fn antigravity_efforts_fold_into_one_model() {
        let models = parse_antigravity_models(&json!({
            "currentModelId": "gemini-4-neon-high",
            "availableModels": [
                { "modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)" },
                { "modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)" },
                { "modelId": "gemini-4-neon-xhigh", "name": "Gemini 4 Neon (XHigh)" },
                { "modelId": "gemini-pro-orchestrator", "name": "Orchestrator (Carbon)" }
            ]
        }));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gemini-4-neon");
        assert_eq!(models[0].name, "Gemini 4 Neon");
        assert!(models[0].is_default);
        assert_eq!(models[0].efforts, ["low", "high", "xhigh"]);
        assert_eq!(models[1].id, "gemini-pro-orchestrator");
        assert_eq!(models[1].name, "Orchestrator (Carbon)");
        assert!(models[1].efforts.is_empty());
    }

    #[test]
    fn codex_hidden_models_are_left_out() {
        let models = parse_codex_models(&json!({ "data": [
            { "id": "a", "model": "a", "displayName": "A", "isDefault": true, "hidden": false,
              "supportedReasoningEfforts": [{ "reasoningEffort": "low", "description": "" }] },
            { "id": "b", "model": "b", "displayName": "B", "isDefault": false, "hidden": true,
              "supportedReasoningEfforts": [] }
        ]}));
        assert_eq!(models.len(), 1);
        assert_eq!((models[0].id.as_str(), models[0].is_default), ("a", true));
        assert_eq!(models[0].efforts, ["low"]);
    }

    #[test]
    fn cursor_list_ignores_the_account_lines() {
        let models = parse_cursor_models(
            "You are logged in.\n- not a model\n\nDefault model: m-2\n\nAvailable models:\n  - default\n  * m-2 (default)\n  - m-1\n",
        );
        let ids: Vec<_> = models
            .iter()
            .map(|model| (model.id.as_str(), model.is_default))
            .collect();
        assert_eq!(ids, [("m-2", true), ("m-1", false)]);
        assert!(parse_cursor_models("unknown command").is_empty());
    }

    #[test]
    fn a_failed_answer_keeps_the_last_catalog() {
        let catalog = ModelCatalog::default();
        assert!(catalog.claim_refresh());
        assert!(!catalog.claim_refresh());
        catalog.store(vec![fallback_model("new", "New", true)]);
        catalog.store(Vec::new());
        assert_eq!(catalog.models_or(Vec::new)[0].id, "new");
    }
}
