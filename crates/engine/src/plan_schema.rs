//! Structured technical plan produced by the Architect.
//!
//! The plan is additive to the brief. Environment entries carry names and a
//! purpose, never values.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechnicalPlan {
    pub repos: Vec<RepoPlan>,
    #[serde(default)]
    pub local_setup: Vec<LocalSetup>,
    #[serde(default)]
    pub external_setup: Vec<ExternalSetup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoPlan {
    pub repo: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub likely_files: Vec<String>,
    #[serde(default)]
    pub env_vars: Vec<EnvVarPlan>,
    #[serde(default)]
    pub risks: Vec<String>,
    #[serde(default)]
    pub verification: Vec<VerificationPlan>,
    #[serde(default)]
    pub services: Vec<ServicePlan>,
    /// Work units for the Developer. Empty means one turn for the whole repository.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<PlanTask>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSize {
    Small,
    #[default]
    Normal,
    Delicate,
}

impl TaskSize {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Normal => "normal",
            Self::Delicate => "delicate",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanTask {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub size: TaskSize,
    #[serde(default)]
    pub files: Vec<String>,
    /// Folders or modules the task works in, to tell where tasks can collide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zone: Vec<String>,
    /// What kind of work it is. Without it, no model is recommended by kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<kern_core::TaskKind>,
    /// What a mistake costs. Without it the task is treated as not risky.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<kern_core::TaskRisk>,
    /// What the Architect already found, so the Developer does not explore again.
    #[serde(default)]
    pub context: String,
    /// Tasks of the same repository that must finish first.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Acceptance criteria (`AC-n`) this task proves.
    #[serde(default)]
    pub criteria: Vec<String>,
    /// What to test while working on this task.
    #[serde(default)]
    pub tests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvVarPlan {
    pub name: String,
    pub purpose: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationPlan {
    pub criterion_id: String,
    #[serde(default)]
    pub commands: Vec<String>,
    /// The criterion can only be proven against the real environment. The user
    /// approves this with the plan; the Developer cannot set it.
    #[serde(default)]
    pub needs_real_env: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServicePlan {
    pub id: String,
    pub start: String,
    pub port: u16,
    #[serde(default)]
    pub health_path: Option<String>,
    #[serde(default)]
    pub e2e: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSetup {
    pub action: String,
    pub target: String,
    pub consumer_step: String,
    /// Repository whose worktree the setup acts on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub writes_outside: bool,
    #[serde(default)]
    pub sudo: bool,
    #[serde(default)]
    pub downloads_unnamed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSetup {
    pub requirement: String,
    pub verify: String,
}

pub fn validate_plan_output(value: &Value) -> Result<TechnicalPlan, String> {
    let plan: TechnicalPlan = serde_json::from_value(value.clone())
        .map_err(|err| format!("el plan no tiene la forma esperada: {err}"))?;
    if plan.repos.is_empty() {
        return Err("el plan tiene que incluir al menos un repositorio".to_owned());
    }
    for repo in &plan.repos {
        if repo.repo.trim().is_empty() {
            return Err("cada entrada del plan necesita el nombre del repositorio".to_owned());
        }
        for var in &repo.env_vars {
            if var.name.trim().is_empty() || var.name.contains('=') {
                return Err("las variables de entorno se nombran sin valor y sin '='".to_owned());
            }
        }
        for item in &repo.verification {
            if item.criterion_id.trim().is_empty() {
                return Err("cada verificación del plan necesita un criterionId".to_owned());
            }
        }
        crate::plan_tasks::validate_repo_tasks(repo)?;
    }
    for setup in &plan.local_setup {
        if setup.action.trim().is_empty() || setup.consumer_step.trim().is_empty() {
            return Err("el setup local necesita acción y el paso que lo consume".to_owned());
        }
    }
    for setup in &plan.external_setup {
        if setup.requirement.trim().is_empty() || setup.verify.trim().is_empty() {
            return Err("el setup externo necesita el requisito y cómo verificarlo".to_owned());
        }
    }
    Ok(plan)
}

/// What Kern knows how to prepare. Except for [`LocalAction::Command`], Kern
/// builds the command itself from a validated target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalAction<'a> {
    InstallChromium,
    Dependencies,
    RustTarget(&'a str),
    /// An npm package pinned to a version, installed in Kern's data directory.
    NpmTool(&'a str),
    /// A crate and its version, installed in Kern's data directory.
    CargoTool {
        name: &'a str,
        version: &'a str,
    },
    Command(&'a str),
}

impl<'a> LocalAction<'a> {
    pub fn parse(setup: &'a LocalSetup) -> Result<Self, String> {
        if let Some(command) = setup
            .command
            .as_deref()
            .map(str::trim)
            .filter(|command| !command.is_empty())
        {
            return Ok(Self::Command(command));
        }
        let target = setup.target.as_str();
        let plain = |text: &str, extra: &[char]| {
            text.starts_with(|ch: char| ch.is_ascii_alphanumeric() || extra.contains(&ch))
                && text.chars().all(|ch| {
                    ch.is_ascii_alphanumeric() || "-_.".contains(ch) || extra.contains(&ch)
                })
        };
        let version =
            |text: &str| text.starts_with(|ch: char| ch.is_ascii_digit()) && plain(text, &['+']);
        match setup.action.as_str() {
            "browser.install" if target == "chromium" => Ok(Self::InstallChromium),
            "dependencies.install" => Ok(Self::Dependencies),
            "rust.target" if plain(target, &[]) => Ok(Self::RustTarget(target)),
            "tool.install" => {
                let (manager, package) = target.split_once(':').unwrap_or_default();
                match (manager, package.rsplit_once('@')) {
                    ("npm", Some((name, pinned)))
                        if plain(name, &['@', '/']) && version(pinned) =>
                    {
                        Ok(Self::NpmTool(package))
                    }
                    ("cargo", Some((name, pinned))) if plain(name, &[]) && version(pinned) => {
                        Ok(Self::CargoTool {
                            name,
                            version: pinned,
                        })
                    }
                    _ => Err(format!(
                        "el target de tool.install tiene que ser 'npm:paquete@versión' o 'cargo:crate@versión', no '{target}'"
                    )),
                }
            }
            action => Err(format!(
                "el setup local '{action}' con target '{target}' no existe: usá browser.install (chromium), dependencies.install, rust.target, tool.install o un command"
            )),
        }
    }
}

/// Checks that every local setup can run, and ties it to its repository.
///
/// A setup for a step that does not exist would be skipped in silence.
pub fn resolve_local_setup(
    plan: &mut TechnicalPlan,
    turn_repo: &str,
    repos: &[&str],
    later_steps: &[&str],
) -> Result<(), String> {
    for setup in &mut plan.local_setup {
        if !later_steps.contains(&setup.consumer_step.as_str()) {
            return Err(format!(
                "el consumerStep '{}' no es un paso posterior del workflow; los válidos son: {}",
                setup.consumer_step,
                later_steps.join(", ")
            ));
        }
        let uses_repo = matches!(
            LocalAction::parse(setup)?,
            LocalAction::Dependencies | LocalAction::RustTarget(_) | LocalAction::Command(_)
        );
        match &setup.repo {
            Some(repo) if !repos.contains(&repo.as_str()) => {
                return Err(format!(
                    "el setup local nombra un repositorio inexistente '{repo}'"
                ));
            }
            None if uses_repo => setup.repo = Some(turn_repo.to_owned()),
            _ => {}
        }
    }
    Ok(())
}

/// Pulls a JSON object out of a model message, including a fenced block.
pub fn extract_json_object(text: &str, structured: Option<&Value>) -> Option<Value> {
    if let Some(value) = structured
        && value.is_object()
    {
        return Some(value.clone());
    }
    let trimmed = text.trim();
    if trimmed.starts_with('{')
        && let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && value.is_object()
    {
        return Some(value);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&trimmed[start..=end]).ok()
}

/// Adds the plan of one repository turn to what earlier turns of the step produced.
///
/// The turn is authoritative for its own repository. It only fills in other
/// repositories that nobody planned yet.
pub fn merge_repo_turn(
    mut base: TechnicalPlan,
    turn: TechnicalPlan,
    repo_name: &str,
    repo_id: &str,
) -> TechnicalPlan {
    for entry in turn.repos {
        let own = entry.repo == repo_name || entry.repo == repo_id;
        let existing = base.repos.iter().position(|item| {
            item.repo == entry.repo || (own && (item.repo == repo_name || item.repo == repo_id))
        });
        match existing {
            Some(index) if own => base.repos[index] = entry,
            Some(_) => {}
            None => base.repos.push(entry),
        }
    }
    for setup in turn.local_setup {
        if !base.local_setup.contains(&setup) {
            base.local_setup.push(setup);
        }
    }
    for setup in turn.external_setup {
        if !base.external_setup.contains(&setup) {
            base.external_setup.push(setup);
        }
    }
    base
}

pub fn repo_plan<'a>(
    plan: &'a TechnicalPlan,
    repo_name: &str,
    repo_id: &str,
) -> Option<&'a RepoPlan> {
    plan.repos
        .iter()
        .find(|entry| entry.repo == repo_name || entry.repo == repo_id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn local_setup_needs_a_known_step_repository_and_action() {
        let resolve = |setup: Value| {
            let mut plan = validate_plan_output(&json!({
                "repos": [{"repo": "api"}], "localSetup": [setup]
            }))
            .unwrap();
            resolve_local_setup(&mut plan, "api", &["api", "web"], &["developer-api"])?;
            Ok::<_, String>(plan.local_setup.remove(0))
        };
        let setup = |action: &str, target: &str| json!({"action": action, "target": target, "consumerStep": "developer-api"});
        assert_eq!(
            resolve(setup("rust.target", "wasm32-unknown-unknown"))
                .unwrap()
                .repo
                .as_deref(),
            Some("api")
        );
        for target in ["npm:@scope/tool@1.2.3", "cargo:cargo-nextest@0.9.1"] {
            assert!(resolve(setup("tool.install", target)).is_ok(), "{target}");
        }
        for (action, target) in [
            ("rust.target", "x; rm -rf ."),
            ("rust.target", "--toolchain"),
            ("tool.install", "npm:tool"),
            ("tool.install", "npm:tool@latest"),
            ("tool.install", "npm:tool@1 && id"),
            ("docker.pull", "postgres"),
        ] {
            assert!(resolve(setup(action, target)).is_err(), "{action} {target}");
        }
        let mut wrong_step = setup("browser.install", "chromium");
        wrong_step["consumerStep"] = json!("developer");
        assert!(resolve(wrong_step).unwrap_err().contains("developer-api"));
        let mut wrong_repo = setup("dependencies.install", "web");
        wrong_repo["repo"] = json!("nope");
        assert!(resolve(wrong_repo).is_err());
    }

    #[test]
    fn a_repo_turn_replaces_its_own_entry_and_keeps_the_others() {
        let plan = |value| validate_plan_output(&value).unwrap();
        let merged = merge_repo_turn(
            plan(json!({"repos": [
                {"repo": "api", "steps": ["api por api"]},
                {"repo": "web", "steps": ["web por api"]}
            ]})),
            plan(json!({"repos": [
                {"repo": "web", "steps": ["web por web"]},
                {"repo": "api", "steps": ["api por web"]}
            ]})),
            "web",
            "repo-web",
        );
        assert_eq!(merged.repos.len(), 2);
        assert_eq!(merged.repos[0].steps, vec!["api por api"]);
        assert_eq!(merged.repos[1].steps, vec!["web por web"]);
    }
}
