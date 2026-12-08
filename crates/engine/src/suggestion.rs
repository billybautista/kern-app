//! Deterministic workflow suggestion from an approved brief.
//!
//! The Setter already produced the brief. Choosing a template, one Developer
//! per affected repository and an installed provider is a decision Kern makes
//! in code. The result is a draft until `feature.apply_workflow` validates it.

use std::collections::BTreeSet;

use agents::AuthState;
use protocol::{
    Brief, FeatureSuggestWorkflowResult, FeatureUpdateWorkflowDraftParams,
    FeatureUpdateWorkflowDraftResult, WorkflowAssignmentInfo,
};
use store::{Repository, RoleSettingRecord, WorkflowDraftRecord};

use crate::builtin_templates::find_builtin_template;
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::role_assignments::{overlay_role_settings, persist_workflow_assignments};
use crate::workflow_model::{AgentDef, Deliverable, StepKind, Workflow, WorkflowValidationContext};
use crate::workflow_validate::parse_and_validate_workflow;
use crate::workflow_yaml::render_workflow_yaml;

const PROVIDER_ORDER: [&str; 4] = ["claude", "codex", "cursor", "fake"];

pub async fn suggest_workflow(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<FeatureSuggestWorkflowResult, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let brief_rec = shared
        .store
        .get_feature_brief(feature_id, None)
        .await?
        .ok_or_else(|| {
            EngineError::FeatureNotReady(
                "El brief todavía no está aprobado. Aprobá el brief antes de sugerir el workflow."
                    .to_owned(),
            )
        })?;
    if brief_rec.approved_at.is_none() {
        return Err(EngineError::FeatureNotReady(
            "El brief todavía no está aprobado. Aprobá el brief antes de sugerir el workflow."
                .to_owned(),
        ));
    }
    let brief: Brief = serde_json::from_str(&brief_rec.brief_json)?;
    let workspace = shared.store.get_workspace(&feature.workspace_id).await?;
    let settings = shared
        .store
        .list_workspace_role_settings(&feature.workspace_id)
        .await?;
    let eligible = eligible_providers(shared).await?;
    if eligible.is_empty() {
        return Err(EngineError::FeatureNotReady(
            "No hay providers instalados y autenticados. Iniciá sesión en un provider y volvé a pedir la sugerencia.".to_owned(),
        ));
    }

    let template_id = choose_template(&brief, &workspace.repositories);
    let template = find_builtin_template(&template_id)
        .ok_or_else(|| EngineError::NotFound(format!("workflow template '{template_id}'")))?;
    let mut workflow =
        parse_and_validate_workflow(&template.yaml, None).map_err(EngineError::WorkflowInvalid)?;
    let affected = affected_repositories(&brief, &workspace.repositories);
    expand_developers(&mut workflow, &affected);
    overlay_role_settings(&mut workflow, &settings);
    let assignments = assign_providers(&mut workflow, &settings, &eligible)?;
    let yaml = render_workflow_yaml(&workflow);
    let known_repos: BTreeSet<String> = workspace
        .repositories
        .iter()
        .map(|repo| repo.name.clone())
        .collect();
    let ctx = validation_context(&known_repos);
    parse_and_validate_workflow(&yaml, Some(&ctx)).map_err(EngineError::WorkflowInvalid)?;

    let previous = shared.store.get_workflow_draft(feature_id).await?;
    let revision = previous
        .map(|row| row.revision.saturating_add(1))
        .unwrap_or(1);
    let rationale = format!(
        "Plantilla {template_id} para {} repositorio(s) afectado(s).",
        affected.len()
    );
    let assignments_json = serde_json::to_string(&assignments)?;
    shared
        .store
        .save_workflow_draft(&WorkflowDraftRecord {
            feature_id: feature_id.to_owned(),
            revision,
            brief_version: brief_rec.version,
            template_id: template_id.clone(),
            yaml: yaml.clone(),
            rationale: rationale.clone(),
            assignments_json,
            updated_at: now_rfc3339(),
        })
        .await?;

    Ok(FeatureSuggestWorkflowResult {
        revision,
        brief_version: brief_rec.version,
        template_id,
        yaml,
        rationale,
        assignments,
    })
}

pub async fn update_workflow_draft(
    shared: &EngineShared,
    params: FeatureUpdateWorkflowDraftParams,
) -> Result<FeatureUpdateWorkflowDraftResult, EngineError> {
    let current = shared
        .store
        .get_workflow_draft(&params.feature_id)
        .await?
        .ok_or_else(|| {
            EngineError::FeatureNotReady(
                "No hay un borrador de workflow. Pedí una sugerencia primero.".to_owned(),
            )
        })?;
    if current.revision != params.revision {
        return Err(EngineError::InvalidState(format!(
            "El borrador cambió: la revisión {} no coincide con la revisión actual {}.",
            params.revision, current.revision
        )));
    }
    let feature = shared.store.get_feature(&params.feature_id).await?;
    let workspace = shared.store.get_workspace(&feature.workspace_id).await?;
    let known_repos: BTreeSet<String> = workspace
        .repositories
        .iter()
        .map(|repo| repo.name.clone())
        .collect();
    match parse_and_validate_workflow(&params.yaml, Some(&validation_context(&known_repos))) {
        Ok(_) => {}
        Err(issues) => {
            return Ok(FeatureUpdateWorkflowDraftResult {
                applied: false,
                revision: current.revision,
                yaml: current.yaml,
                issues,
            });
        }
    }
    let revision = current.revision.saturating_add(1);
    shared
        .store
        .save_workflow_draft(&WorkflowDraftRecord {
            revision,
            yaml: params.yaml.clone(),
            updated_at: now_rfc3339(),
            ..current
        })
        .await?;
    Ok(FeatureUpdateWorkflowDraftResult {
        applied: true,
        revision,
        yaml: params.yaml,
        issues: Vec::new(),
    })
}

pub async fn apply_draft(
    shared: &EngineShared,
    feature_id: &str,
    draft_revision: u32,
) -> Result<(), EngineError> {
    let draft = shared
        .store
        .get_workflow_draft(feature_id)
        .await?
        .ok_or_else(|| {
            EngineError::FeatureNotReady("No hay un borrador de workflow para aplicar.".to_owned())
        })?;
    if draft.revision != draft_revision {
        return Err(EngineError::InvalidState(format!(
            "El borrador cambió: la revisión {draft_revision} no coincide con la revisión actual {}.",
            draft.revision
        )));
    }
    let brief = shared
        .store
        .get_feature_brief(feature_id, None)
        .await?
        .ok_or_else(|| {
            EngineError::FeatureNotReady(
                "El brief todavía no está aprobado. Aprobá el brief antes de aplicar el workflow."
                    .to_owned(),
            )
        })?;
    if brief.approved_at.is_none() {
        return Err(EngineError::FeatureNotReady(
            "El brief todavía no está aprobado. Aprobá el brief antes de aplicar el workflow."
                .to_owned(),
        ));
    }
    if brief.version != draft.brief_version {
        return Err(EngineError::BriefVersionStale(
            "El brief cambió desde que se armó el borrador. Generá la sugerencia de nuevo."
                .to_owned(),
        ));
    }
    let feature = shared.store.get_feature(feature_id).await?;
    let workspace = shared.store.get_workspace(&feature.workspace_id).await?;
    let known_repos: BTreeSet<String> = workspace
        .repositories
        .iter()
        .map(|repo| repo.name.clone())
        .collect();
    let workflow =
        parse_and_validate_workflow(&draft.yaml, Some(&validation_context(&known_repos)))
            .map_err(EngineError::WorkflowInvalid)?;
    let eligible = eligible_providers(shared).await?;
    for agent in &workflow.agents {
        if !eligible.iter().any(|item| item.id == agent.provider) {
            return Err(EngineError::FeatureNotReady(format!(
                "El provider {} ya no está instalado o autenticado. Editá el borrador o generá otra sugerencia.",
                agent.provider
            )));
        }
    }
    persist_workflow_assignments(shared, feature_id, &workflow).await?;
    let model_json = serde_json::to_string(&workflow)?;
    shared
        .store
        .save_feature_workflow(
            feature_id,
            &workflow.name,
            "draft",
            &draft.yaml,
            &model_json,
        )
        .await?;
    Ok(())
}

struct Eligible {
    id: String,
    models: Vec<agents::ProviderModel>,
}

async fn eligible_providers(shared: &EngineShared) -> Result<Vec<Eligible>, EngineError> {
    let mut ids = shared.providers.provider_ids();
    ids.sort_by_key(|id| {
        PROVIDER_ORDER
            .iter()
            .position(|item| item == id)
            .unwrap_or(PROVIDER_ORDER.len())
    });
    let mut out = Vec::new();
    for id in ids {
        let Some(provider) = shared.providers.get(&id) else {
            continue;
        };
        let status = provider.status().await?;
        if status.installed && status.authenticated == AuthState::Authenticated {
            out.push(Eligible {
                id: provider.id().to_owned(),
                models: provider.models(),
            });
        }
    }
    Ok(out)
}

fn validation_context(known_repos: &BTreeSet<String>) -> WorkflowValidationContext {
    WorkflowValidationContext {
        known_repos: if known_repos.is_empty() {
            None
        } else {
            Some(known_repos.clone())
        },
        known_providers: None,
        resolved_repos: None,
    }
}

fn choose_template(brief: &Brief, repositories: &[Repository]) -> String {
    let affected = affected_repositories(brief, repositories);
    let text = brief_text(brief);
    if let Some(suggested) = brief.suggested_template.as_deref()
        && find_builtin_template(suggested).is_some()
        && suggestion_is_consistent(suggested, &affected, &text)
    {
        return suggested.to_owned();
    }
    match affected.len() {
        0 => "investigar".to_owned(),
        1 => {
            if is_frontend(&affected[0], &text) && !is_backend(&affected[0], &text) {
                "solo-front".to_owned()
            } else if is_backend(&affected[0], &text) {
                "solo-back".to_owned()
            } else if text.contains("hotfix") {
                "hotfix".to_owned()
            } else {
                "investigar".to_owned()
            }
        }
        _ => "completo".to_owned(),
    }
}

fn suggestion_is_consistent(template_id: &str, affected: &[Repository], text: &str) -> bool {
    match template_id {
        "solo-back" => affected.len() == 1 && affected.iter().any(|repo| is_backend(repo, text)),
        "solo-front" => affected.len() == 1 && affected.iter().any(|repo| is_frontend(repo, text)),
        "completo" => affected.len() >= 2,
        "hotfix" => text.contains("hotfix") || affected.len() == 1,
        "investigar" => affected.is_empty() || text.contains("investig"),
        _ => false,
    }
}

fn affected_repositories(brief: &Brief, repositories: &[Repository]) -> Vec<Repository> {
    let mut out = Vec::new();
    for item in &brief.affected_repos {
        if let Some(repo) = repositories
            .iter()
            .find(|repo| repo.name == item.repo || repo.id == item.repo)
            && !out
                .iter()
                .any(|existing: &Repository| existing.id == repo.id)
        {
            out.push(repo.clone());
        }
    }
    out
}

fn brief_text(brief: &Brief) -> String {
    let mut parts = vec![brief.summary.clone()];
    for repo in &brief.affected_repos {
        parts.push(repo.reason.clone());
        parts.extend(repo.changes.clone());
    }
    parts.join(" ").to_lowercase()
}

fn is_backend(repo: &Repository, text: &str) -> bool {
    matches!(
        repo.stack,
        store::RepoStack::Rust | store::RepoStack::Go | store::RepoStack::Python
    ) || text.contains("backend")
        || text.contains("api")
}

fn is_frontend(repo: &Repository, text: &str) -> bool {
    matches!(repo.stack, store::RepoStack::Node | store::RepoStack::Expo)
        || text.contains("frontend")
        || text.contains(" ui")
        || text.contains("pantalla")
}

fn expand_developers(workflow: &mut Workflow, affected: &[Repository]) {
    if affected.len() <= 1 {
        return;
    }
    let Some(index) = workflow
        .agents
        .iter()
        .position(|agent| agent.deliverable == Deliverable::Code)
    else {
        return;
    };
    let base = workflow.agents[index].clone();
    let mut created = Vec::new();
    for repo in affected {
        let slug = slug(&repo.name);
        let mut agent = base.clone();
        agent.id = format!("{}-{slug}", base.id);
        agent.name = format!("{} ({})", base.name, repo.name);
        agent.repos = Some(vec![repo.name.clone()]);
        created.push(agent);
    }
    let first_id = created[0].id.clone();
    let old_id = base.id.clone();
    workflow.agents.splice(index..=index, created);
    let mut new_steps = Vec::new();
    for step in &workflow.steps {
        if matches!(&step.kind, StepKind::Agent { agent_id } if agent_id == &old_id) {
            let ids: Vec<String> = workflow
                .agents
                .iter()
                .filter(|agent| agent.deliverable == Deliverable::Code)
                .map(|agent| agent.id.clone())
                .collect();
            for id in ids {
                let mut clone = step.clone();
                clone.id = id.clone();
                clone.kind = StepKind::Agent { agent_id: id };
                new_steps.push(clone);
            }
        } else {
            let mut clone = step.clone();
            if let Some(on_failure) = &mut clone.on_failure
                && on_failure.go_to == old_id
            {
                on_failure.go_to.clone_from(&first_id);
            }
            new_steps.push(clone);
        }
    }
    workflow.steps = new_steps;
}

fn assign_providers(
    workflow: &mut Workflow,
    settings: &[RoleSettingRecord],
    eligible: &[Eligible],
) -> Result<Vec<WorkflowAssignmentInfo>, EngineError> {
    let mut assignments = Vec::new();
    for agent in &mut workflow.agents {
        let setting = setting_for(settings, &agent.id);
        let (chosen, from_preference) = choose_provider(agent, setting, eligible)?;
        let preference_model = setting.and_then(|row| row.model_id.clone());
        let (model, used_preference) = choose_model(chosen, preference_model.as_deref());
        let reason = if from_preference && used_preference {
            format!(
                "{} está instalado y autenticado; el modelo {model} es la preferencia del rol.",
                chosen.id
            )
        } else if used_preference {
            format!(
                "{} está instalado y autenticado; el modelo {model} es la preferencia del workspace.",
                chosen.id
            )
        } else {
            format!(
                "{} está instalado y autenticado; el modelo {model} es el modelo por defecto del provider.",
                chosen.id
            )
        };
        agent.provider.clone_from(&chosen.id);
        agent.model = Some(model.clone());
        assignments.push(WorkflowAssignmentInfo {
            agent_id: agent.id.clone(),
            repo_id: agent
                .repos
                .as_ref()
                .and_then(|repos| repos.first().cloned()),
            provider: chosen.id.clone(),
            model,
            reason,
        });
    }
    Ok(assignments)
}

fn choose_provider<'a>(
    agent: &AgentDef,
    setting: Option<&RoleSettingRecord>,
    eligible: &'a [Eligible],
) -> Result<(&'a Eligible, bool), EngineError> {
    if let Some(setting) = setting
        && let Some(found) = eligible.iter().find(|item| item.id == setting.provider_id)
    {
        return Ok((found, true));
    }
    if let Some(found) = eligible.iter().find(|item| item.id == agent.provider) {
        return Ok((found, false));
    }
    eligible.first().map(|item| (item, false)).ok_or_else(|| {
        EngineError::FeatureNotReady(
            "No hay providers instalados y autenticados. Iniciá sesión en un provider y volvé a pedir la sugerencia.".to_owned(),
        )
    })
}

fn choose_model(provider: &Eligible, preference: Option<&str>) -> (String, bool) {
    if let Some(preference) = preference
        && provider.models.iter().any(|model| model.id == preference)
    {
        return (preference.to_owned(), true);
    }
    if let Some(model) = provider
        .models
        .iter()
        .find(|model| model.is_default)
        .or_else(|| provider.models.first())
    {
        return (model.id.clone(), false);
    }
    ("default".to_owned(), false)
}

fn setting_for<'a>(
    settings: &'a [RoleSettingRecord],
    agent_id: &str,
) -> Option<&'a RoleSettingRecord> {
    settings
        .iter()
        .filter(|setting| {
            agent_id == setting.role_id || agent_id.starts_with(&format!("{}-", setting.role_id))
        })
        .max_by_key(|setting| setting.role_id.len())
}

fn now_rfc3339() -> String {
    let dt = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.millisecond(),
    )
}

fn slug(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "repo".to_owned()
    } else {
        trimmed.to_owned()
    }
}
