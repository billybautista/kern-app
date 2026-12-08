//! JSON-RPC handlers for `workflow.templates`, `workflow.validate` and `workflow.save_template`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use engine::{WorkflowValidationContext, builtin_templates, parse_and_validate_workflow};
use protocol::{
    RpcError, WorkflowSaveTemplateParams, WorkflowTemplateInfo, WorkflowTemplateSource,
    WorkflowTemplatesParams, WorkflowTemplatesResult, WorkflowValidateParams,
    WorkflowValidateResult,
};
use serde_json::{Value, json};
use store::Repository;

use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};

const MAX_TEMPLATE_SLUG_LEN: usize = 64;

pub async fn handle_templates(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: WorkflowTemplatesParams = parse_params(params)?;
    let mut templates: Vec<WorkflowTemplateInfo> = builtin_templates();

    let repos: Vec<Repository> = match params.repo_id {
        Some(ref repo_id) => {
            let repo = ctx
                .store
                .get_repository_by_id(repo_id)
                .await
                .map_err(|e| map_store_error(e, &ctx.secrets))?;
            vec![repo]
        }
        None => ctx
            .store
            .list_all_repositories()
            .await
            .map_err(|e| map_store_error(e, &ctx.secrets))?,
    };

    let repo_templates = tokio::task::spawn_blocking(move || read_repo_templates(&repos))
        .await
        .map_err(|err| RpcError::internal_error(err.to_string()))?;

    templates.extend(repo_templates);
    to_value(&WorkflowTemplatesResult { templates })
}

pub async fn handle_validate(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: WorkflowValidateParams = parse_params(params)?;

    let validation_ctx = match params.workspace_id {
        Some(ref ws_id) => {
            let ws = ctx
                .store
                .get_workspace(ws_id)
                .await
                .map_err(|e| map_store_error(e, &ctx.secrets))?;
            let known_repos: BTreeSet<String> =
                ws.repositories.iter().map(|r| r.name.clone()).collect();
            let provider_ids: BTreeSet<String> = ctx.providers.provider_ids().into_iter().collect();
            Some(WorkflowValidationContext {
                known_repos: if known_repos.is_empty() {
                    None
                } else {
                    Some(known_repos)
                },
                known_providers: if provider_ids.is_empty() {
                    None
                } else {
                    Some(provider_ids)
                },
                resolved_repos: None,
            })
        }
        None => None,
    };

    let result = match parse_and_validate_workflow(&params.yaml, validation_ctx.as_ref()) {
        Ok(workflow) => WorkflowValidateResult {
            valid: true,
            errors: Vec::new(),
            summary: Some(workflow.summary()),
        },
        Err(errors) => WorkflowValidateResult {
            valid: false,
            errors,
            summary: None,
        },
    };

    to_value(&result)
}

pub async fn handle_save_template(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: WorkflowSaveTemplateParams = parse_params(params)?;
    let slug = validate_template_slug(&params.name)?;

    let repo = ctx
        .store
        .get_repository_by_id(&params.repo_id)
        .await
        .map_err(|e| map_store_error(e, &ctx.secrets))?;

    // Validate YAML before touching the filesystem.
    let workflow = parse_and_validate_workflow(&params.yaml, None).map_err(|errors| {
        RpcError::workflow_invalid("el workflow YAML no es válido")
            .with_data(json!({ "errors": errors }))
    })?;

    let overwrite = params.overwrite.unwrap_or(false);
    let repo_path = PathBuf::from(&repo.path);
    let slug_for_write = slug.clone();
    let yaml_for_write = params.yaml.clone();

    tokio::task::spawn_blocking(move || {
        write_repo_template(&repo_path, &slug_for_write, &yaml_for_write, overwrite)
    })
    .await
    .map_err(|err| RpcError::internal_error(err.to_string()))??;

    to_value(&WorkflowTemplateInfo {
        id: slug,
        name: workflow.name,
        description: workflow.description,
        source: WorkflowTemplateSource::Repo,
        repo_id: Some(repo.id),
        yaml: params.yaml,
    })
}

/// Validates a template filename slug, rejecting path traversal, separators,
/// dots, whitespace, and empty strings.
pub fn validate_template_slug(raw: &str) -> Result<String, RpcError> {
    if raw.is_empty() || raw.len() > MAX_TEMPLATE_SLUG_LEN {
        return Err(RpcError::invalid_params(
            "invalid template name: must be 1..=64 ASCII characters ([a-zA-Z0-9_-])",
        ));
    }
    if raw.starts_with('-')
        || raw.contains("..")
        || raw.contains('/')
        || raw.contains('\\')
        || !raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(RpcError::invalid_params(format!(
            "invalid template name '{raw}': only [a-zA-Z0-9_-] allowed without path separators or '..'"
        )));
    }
    Ok(raw.to_ascii_lowercase())
}

fn read_repo_templates(repos: &[Repository]) -> Vec<WorkflowTemplateInfo> {
    let mut out = Vec::new();
    for repo in repos {
        let dir = Path::new(&repo.path).join(".kern").join("workflows");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut yaml_files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml"))
            })
            .collect();
        yaml_files.sort();

        for path in yaml_files {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(yaml) = std::fs::read_to_string(&path) else {
                continue;
            };
            let (name, description) = match parse_and_validate_workflow(&yaml, None) {
                Ok(wf) => (wf.name, wf.description),
                Err(_) => (stem.to_owned(), String::new()),
            };
            out.push(WorkflowTemplateInfo {
                id: stem.to_owned(),
                name,
                description,
                source: WorkflowTemplateSource::Repo,
                repo_id: Some(repo.id.clone()),
                yaml,
            });
        }
    }
    out
}

fn write_repo_template(
    repo_path: &Path,
    slug: &str,
    yaml: &str,
    overwrite: bool,
) -> Result<(), RpcError> {
    let workflows_dir = repo_path.join(".kern").join("workflows");
    let target = workflows_dir.join(format!("{slug}.yaml"));

    if target.exists() && !overwrite {
        return Err(RpcError::already_exists(format!(
            "workflow template '{slug}' already exists (pass overwrite: true to replace)"
        )));
    }

    std::fs::create_dir_all(&workflows_dir).map_err(|err| {
        RpcError::internal_error(format!(
            "failed to create {}: {err}",
            workflows_dir.display()
        ))
    })?;

    // Verify canonicalized parent stays under repo_path to prevent symlink traversal.
    if let (Ok(canon_repo), Ok(canon_dir)) = (
        std::fs::canonicalize(repo_path),
        std::fs::canonicalize(&workflows_dir),
    ) && !canon_dir.starts_with(&canon_repo)
    {
        return Err(RpcError::invalid_path(
            "workflow template directory escapes repository root",
        ));
    }

    std::fs::write(&target, yaml)
        .map_err(|err| RpcError::internal_error(format!("failed to write template: {err}")))?;
    Ok(())
}
