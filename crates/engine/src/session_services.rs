//! Which services the test session of a feature runs, from the plan and the
//! workspace configuration, and whether the user allowed them to start.

use std::path::{Path, PathBuf};

use kern_core::Redactor;
use store::{Repository, Store, WorktreeState};
use verify::ServiceSpec;

use crate::delegated::{
    DATABASE_HOST_VARS, database_host, load_all_env, load_named_env, redactor_with_env,
    resolve_env_files,
};
use crate::error::EngineError;
use crate::evidence::plan_from_json;
use crate::plan_schema::{ServicePlan, TechnicalPlan};
use crate::port_leases::{PortLeases, move_command_port};
use crate::workflow_model::KernStepKind;

/// What one repository of the feature brings to the session.
#[derive(Debug, Clone)]
pub(crate) struct RepoServices {
    pub repo_id: String,
    pub worktree: PathBuf,
    pub services: Vec<ServiceSpec>,
    pub e2e: Option<String>,
    env_files: Vec<String>,
}

/// The services of every repository of the feature. The plan wins; a repository
/// without planned services uses its start command and port.
pub(crate) fn session_services(
    repositories: &[Repository],
    plan: Option<&TechnicalPlan>,
    worktrees: &[(String, PathBuf)],
) -> Vec<RepoServices> {
    let mut repos: Vec<RepoServices> = Vec::new();
    let mut names = Vec::new();
    for (repo_id, worktree) in worktrees {
        let Some(stored) = repositories.iter().find(|repo| &repo.id == repo_id) else {
            continue;
        };
        let mut services = plan
            .map(|plan| services_for(plan, &stored.name, repo_id, worktree))
            .unwrap_or_default();
        if services.is_empty() {
            services.extend(fallback_repo_service(stored, worktree));
        }
        names.push(stored.name.clone());
        repos.push(RepoServices {
            repo_id: repo_id.clone(),
            worktree: worktree.clone(),
            services,
            e2e: e2e_command(stored, plan),
            env_files: resolve_env_files(Path::new(&stored.path), &stored.env_files),
        });
    }
    // Two repositories may call their service `web`. In one session each needs its own name.
    let ids: Vec<(usize, String)> = repos
        .iter()
        .enumerate()
        .flat_map(|(index, repo)| {
            repo.services
                .iter()
                .map(move |item| (index, item.id.clone()))
        })
        .collect();
    for (index, repo) in repos.iter_mut().enumerate() {
        for service in &mut repo.services {
            if ids
                .iter()
                .any(|(other, id)| *other != index && *id == service.id)
            {
                service.id = format!("{}/{}", names[index], service.id);
            }
        }
    }
    repos
}

/// Same as [`session_services`], read from the store.
pub(crate) async fn load_session_services(
    store: &Store,
    feature_id: &str,
    workspace_id: &str,
    worktrees: &[(String, PathBuf)],
    leases: &PortLeases,
) -> Result<Vec<RepoServices>, EngineError> {
    let workspace = store.get_workspace(workspace_id).await?;
    let plan = store
        .latest_feature_plan(feature_id)
        .await?
        .and_then(|record| plan_from_json(&record.plan_json));
    let mut repos = session_services(&workspace.repositories, plan.as_ref(), worktrees);
    assign_ports(&mut repos, feature_id, leases);
    Ok(repos)
}

/// Gives each service the port it listens on in this feature: the declared one
/// when it is free, another one when a different feature holds it. The service
/// learns its port from `PORT` when it moved, and the port of every service of
/// the feature from `KERN_PORT_<ID>`.
fn assign_ports(repos: &mut [RepoServices], feature_id: &str, leases: &PortLeases) {
    for repo in repos.iter_mut() {
        for service in &mut repo.services {
            let declared = service.port;
            let assigned = leases.lease(feature_id, &service.id, declared);
            service.start = move_command_port(&service.start, declared, assigned);
            service.port = assigned;
            if assigned != declared {
                service.env.insert("PORT".to_owned(), assigned.to_string());
            }
        }
    }
    let ports: Vec<(String, u16)> = repos
        .iter()
        .flat_map(|repo| repo.services.iter())
        .map(|service| (port_variable(&service.id), service.port))
        .collect();
    for service in repos.iter_mut().flat_map(|repo| repo.services.iter_mut()) {
        for (name, port) in &ports {
            service.env.insert(name.clone(), port.to_string());
        }
    }
}

fn port_variable(service_id: &str) -> String {
    let name: String = service_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("KERN_PORT_{name}")
}

pub(crate) async fn active_worktrees(
    store: &Store,
    feature_id: &str,
) -> Result<Vec<(String, PathBuf)>, EngineError> {
    Ok(store
        .list_feature_worktrees(feature_id)
        .await?
        .into_iter()
        .filter(|worktree| worktree.state == WorktreeState::Active)
        .map(|worktree| (worktree.repo_id, PathBuf::from(worktree.path)))
        .collect())
}

pub(crate) fn all_services(repos: &[RepoServices]) -> Vec<ServiceSpec> {
    repos
        .iter()
        .flat_map(|repo| repo.services.iter().cloned())
        .collect()
}

/// Whether the suite of `repo` runs against the session.
pub(crate) fn suite_uses_services(
    kind: KernStepKind,
    repo: &RepoServices,
    repos: &[RepoServices],
) -> bool {
    match kind {
        KernStepKind::FunctionalTests => {
            repo.e2e.is_some() && repos.iter().any(|item| !item.services.is_empty())
        }
        KernStepKind::BrowserTests => !repo.services.is_empty(),
        _ => false,
    }
}

/// Repository that declares the service `id` of the session.
pub(crate) fn owner_of<'a>(repos: &'a [RepoServices], id: &str) -> Option<&'a str> {
    repos
        .iter()
        .find(|repo| repo.services.iter().any(|service| service.id == id))
        .map(|repo| repo.repo_id.as_str())
}

/// Services the user allowed, with the env of their own repository, and a redactor
/// that masks all of it. The test suites never receive these values.
#[derive(Debug, Clone)]
pub(crate) struct ApprovedServices {
    pub specs: Vec<ServiceSpec>,
    pub redactor: Redactor,
}

pub(crate) enum ServiceRefusal {
    Denied,
    Ask { host: String },
}

pub(crate) const SERVICES_DENIED: &str = "El usuario no autorizó levantar las apps.";

pub(crate) async fn approve_services(
    store: &Store,
    feature_id: &str,
    repos: &[RepoServices],
    redactor: &Redactor,
) -> Result<Result<ApprovedServices, ServiceRefusal>, EngineError> {
    let mut redactor = redactor.clone();
    let mut specs = Vec::new();
    for repo in repos.iter().filter(|repo| !repo.services.is_empty()) {
        match service_gate(store, feature_id, &repo.env_files).await? {
            ServiceGate::Approved => {}
            ServiceGate::Denied => return Ok(Err(ServiceRefusal::Denied)),
            ServiceGate::Ask { host } => return Ok(Err(ServiceRefusal::Ask { host })),
        }
        let mut services = repo.services.clone();
        redactor = give_env_to_services(&mut services, &redactor, &repo.env_files);
        specs.extend(services);
    }
    Ok(Ok(ApprovedServices { specs, redactor }))
}

enum ServiceGate {
    Approved,
    Denied,
    Ask { host: String },
}

/// Hosts the user approved for a feature, in one text column.
pub(crate) const HOST_SEPARATOR: &str = ", ";

/// The approval covers the database hosts the user saw. A repository that points
/// to another database asks again.
async fn service_gate(
    store: &Store,
    feature_id: &str,
    env_files: &[String],
) -> Result<ServiceGate, EngineError> {
    let values = load_named_env(env_files, &DATABASE_HOST_VARS.map(str::to_owned));
    let host = database_host(&values);
    Ok(match store.get_service_permission(feature_id).await? {
        Some(record) if record.status == "denied" => ServiceGate::Denied,
        Some(record)
            if record.status == "approved"
                && (values.is_empty()
                    || record
                        .host
                        .as_deref()
                        .unwrap_or_default()
                        .split(HOST_SEPARATOR)
                        .any(|approved| approved == host)) =>
        {
            ServiceGate::Approved
        }
        _ => ServiceGate::Ask { host },
    })
}

fn give_env_to_services(
    services: &mut [ServiceSpec],
    redactor: &Redactor,
    env_files: &[String],
) -> Redactor {
    let env = load_all_env(env_files);
    // What Kern decided about the ports wins over the files.
    for service in services {
        let mut merged = env.clone();
        merged.append(&mut service.env);
        service.env = merged;
    }
    redactor_with_env(redactor, env_files)
}

/// The workspace configuration wins; the plan is the alternative.
fn e2e_command(repo: &Repository, plan: Option<&TechnicalPlan>) -> Option<String> {
    repo.commands
        .e2e
        .clone()
        .filter(|command| !command.trim().is_empty())
        .or_else(|| {
            plan?
                .repos
                .iter()
                .find(|item| item.repo == repo.name || item.repo == repo.id)?
                .services
                .iter()
                .find_map(|service| service.e2e.clone())
        })
}

fn services_for(
    plan: &TechnicalPlan,
    repo_name: &str,
    repo_id: &str,
    worktree: &Path,
) -> Vec<ServiceSpec> {
    let Some(repo) = plan
        .repos
        .iter()
        .find(|item| item.repo == repo_name || item.repo == repo_id)
    else {
        return Vec::new();
    };
    repo.services
        .iter()
        .map(|service| service_spec(service, worktree))
        .collect()
}

fn fallback_repo_service(repo: &Repository, worktree: &Path) -> Option<ServiceSpec> {
    let start = repo
        .commands
        .start
        .as_deref()
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty())?;
    let port = repo.port?;
    Some(ServiceSpec {
        id: repo.name.clone(),
        worktree: worktree.to_path_buf(),
        start: start.to_owned(),
        port,
        // Browser suites open the app itself; a web app has no `/health` by convention.
        health_path: "/".to_owned(),
        env: Default::default(),
    })
}

fn service_spec(service: &ServicePlan, worktree: &Path) -> ServiceSpec {
    ServiceSpec {
        id: service.id.clone(),
        worktree: worktree.to_path_buf(),
        start: service.start.clone(),
        port: service.port,
        health_path: service
            .health_path
            .clone()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/health".to_owned()),
        env: Default::default(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::plan_schema::RepoPlan;

    #[tokio::test]
    async fn service_approval_covers_only_the_hosts_the_user_saw() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let workspace = store
            .create_workspace(store::NewWorkspace {
                name: "Hosts".to_owned(),
                root_path: None,
                repositories: Vec::new(),
            })
            .await
            .unwrap();
        let feature_id = store
            .create_running_feature_at(&workspace.workspace.id, "t", "d", "setter", 1)
            .await
            .unwrap()
            .0
            .id;
        let env_file = |name: &str, host: &str| {
            let path = dir.path().join(name);
            std::fs::write(
                &path,
                format!("DATABASE_HOST={host}\nAPP_KEY=app-key-value\n"),
            )
            .unwrap();
            vec![path.display().to_string()]
        };
        let seen = env_file("a.env", "a.example.test");
        let unseen = env_file("b.env", "b.example.test");
        store
            .save_service_permission(&store::ServicePermissionRecord {
                feature_id: feature_id.clone(),
                status: "approved".to_owned(),
                host: Some("a.example.test".to_owned()),
                decided_at: String::new(),
            })
            .await
            .unwrap();
        assert!(matches!(
            service_gate(&store, &feature_id, &seen).await.unwrap(),
            ServiceGate::Approved
        ));
        assert!(matches!(
            service_gate(&store, &feature_id, &[]).await.unwrap(),
            ServiceGate::Approved
        ));
        assert!(matches!(
            service_gate(&store, &feature_id, &unseen).await.unwrap(),
            ServiceGate::Ask { host } if host == "b.example.test"
        ));

        let mut services = vec![ServiceSpec {
            id: "web".to_owned(),
            worktree: dir.path().to_path_buf(),
            start: "true".to_owned(),
            port: 1,
            health_path: "/".to_owned(),
            env: Default::default(),
        }];
        let redactor = give_env_to_services(&mut services, &Redactor::new(), &seen);
        assert_eq!(
            services[0].env.get("APP_KEY").map(String::as_str),
            Some("app-key-value")
        );
        assert!(
            !redactor
                .redact("boot app-key-value")
                .contains("app-key-value")
        );
    }

    fn repo_plan(repo: &str, service: &str, port: u16) -> RepoPlan {
        RepoPlan {
            repo: repo.to_owned(),
            steps: vec!["ui".to_owned()],
            likely_files: Vec::new(),
            env_vars: Vec::new(),
            risks: Vec::new(),
            verification: Vec::new(),
            services: vec![ServicePlan {
                id: service.to_owned(),
                start: "pnpm dev".to_owned(),
                port,
                health_path: Some("/".to_owned()),
                e2e: None,
            }],
            tasks: Vec::new(),
        }
    }

    fn repository(name: &str, start: Option<&str>, port: Option<u16>) -> Repository {
        Repository {
            id: format!("{name}-id"),
            workspace_id: "ws".to_owned(),
            name: name.to_owned(),
            path: format!("/repos/{name}"),
            stack: store::RepoStack::Node,
            package_manager: None,
            commands: store::RepoCommands {
                start: start.map(str::to_owned),
                ..store::RepoCommands::default()
            },
            port,
            env_files: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn one_session_has_the_services_of_every_repository_with_their_own_names() {
        let plan = TechnicalPlan {
            repos: vec![
                repo_plan("web", "app", 5173),
                repo_plan("admin", "app", 5174),
            ],
            local_setup: Vec::new(),
            external_setup: Vec::new(),
        };
        let repositories = [
            repository("web", None, None),
            repository("admin", None, None),
            repository("api", Some("cargo run"), Some(4000)),
            repository("docs", None, None),
        ];
        let worktrees: Vec<(String, PathBuf)> = repositories
            .iter()
            .map(|repo| (repo.id.clone(), PathBuf::from("/wt").join(&repo.name)))
            .collect();
        let repos = session_services(&repositories, Some(&plan), &worktrees);
        let services: Vec<(String, u16)> = all_services(&repos)
            .into_iter()
            .map(|service| (service.id, service.port))
            .collect();
        assert_eq!(
            services,
            vec![
                ("web/app".to_owned(), 5173),
                ("admin/app".to_owned(), 5174),
                ("api".to_owned(), 4000),
            ]
        );
        assert_eq!(owner_of(&repos, "admin/app"), Some("admin-id"));
        assert!(suite_uses_services(
            KernStepKind::BrowserTests,
            &repos[0],
            &repos
        ));
        assert!(
            !suite_uses_services(KernStepKind::BrowserTests, &repos[3], &repos)
                && !suite_uses_services(KernStepKind::FunctionalTests, &repos[0], &repos),
            "nothing to open and no e2e command"
        );
    }
}
