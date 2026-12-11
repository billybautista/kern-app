//! Local setup runs before the step that needs it. External setup waits on the user.
//!
//! A completed setup is reused from its checkpoint. A pnpm install that aborts
//! because there is no terminal is cleaned and retried once, without spending a cycle.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents::filesystem_sandbox::ShellResource;
use kern_core::{HumanTaskKind, HumanTaskOption, HumanTaskStatus};
use protocol::FeatureEventKind;
use serde_json::json;
use store::{SetupRunRecord, WorktreeState};
use tokio::sync::mpsc;
use verify::{CancelToken, ShellRequest, run_shell};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_runner::{
    RunnerCommand, TaskWaitOutcome, emit_feature_event, wait_for_task_resolution,
};
use crate::feature_summary::{
    block_feature_with_keyed_technical_task, feature_to_summary, task_record_to_protocol,
};
use crate::plan_schema::{LocalAction, LocalSetup, TechnicalPlan, validate_plan_output};
use crate::setup_rescue::{Advice, Attempt, Failure};
use crate::work_queue::{Halt, acquire_heavy};
use crate::workflow_model::Deliverable;

const SETUP_TIMEOUT: Duration = Duration::from_secs(180);
/// Chromium and toolchains are large downloads.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);
/// Installs the runner and its matching Chromium. It runs inside
/// `<data_dir>/browsers`, and the npm cache stays there too.
pub const BROWSER_INSTALL_COMMAND: &str = "npm install --prefix . --cache ./npm-cache --no-save --no-audit --no-fund @playwright/test@1.65.2 && ./node_modules/.bin/playwright install chromium";
const PNPM_NO_TTY: &str = "ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY";

/// Tools a plan asks for, inside Kern's data directory.
pub const TOOLS_DIR: &str = "tools";

/// `PATH` with the installed tools first, or nothing when there are none.
pub(crate) fn tools_env(data_dir: &Path) -> BTreeMap<String, String> {
    let tools = data_dir.join(TOOLS_DIR);
    if !tools.is_dir() {
        return BTreeMap::new();
    }
    let host = std::env::var_os("PATH").unwrap_or_default();
    let paths = [tools.join("bin"), tools.join("node_modules/.bin")]
        .into_iter()
        .chain(std::env::split_paths(&host));
    std::env::join_paths(paths)
        .ok()
        .map(|path| ("PATH".to_owned(), path.to_string_lossy().into_owned()))
        .into_iter()
        .collect()
}

pub enum SetupGate {
    Continue,
    Paused,
    Stop,
}

pub(crate) async fn prepare_before_step(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    deliverable: Option<Deliverable>,
    needs_dependencies: bool,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<SetupGate, EngineError> {
    if needs_dependencies {
        match install_dependencies(shared, feature_id, step_id, None, cmd_rx).await? {
            SetupGate::Continue => {}
            other => return Ok(other),
        }
    }
    if let Some(plan) = load_plan(shared, feature_id).await? {
        match prepare_from_plan(shared, feature_id, step_id, deliverable, &plan, cmd_rx).await? {
            SetupGate::Continue => {}
            other => return Ok(other),
        }
    }
    Ok(SetupGate::Continue)
}

/// Runs each repository's install command once per worktree. Installing again
/// after an interruption is safe, so a leftover `running` row is simply retried.
async fn install_dependencies(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    only: Option<&str>,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<SetupGate, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let workspace = shared.store.feature_workspace(&feature.id).await?;
    'worktrees: for worktree in shared.store.list_feature_worktrees(feature_id).await? {
        if worktree.state != WorktreeState::Active {
            continue;
        }
        let Some(repo) = workspace
            .repositories
            .iter()
            .find(|repo| repo.id == worktree.repo_id)
            .filter(|repo| only.is_none_or(|name| repo.name == name || repo.id == name))
        else {
            continue;
        };
        let Some(command) = repo
            .commands
            .install
            .as_deref()
            .filter(|command| !command.trim().is_empty())
        else {
            continue;
        };
        let key = format!("dependencies:{}:{}", repo.id, worktree.path);
        if let Some(existing) = shared.store.get_setup_run(feature_id, &key).await?
            && existing.status == "done"
        {
            continue;
        }
        let worktree_path = Path::new(&worktree.path);
        // Installs already tried, and the one to run next with its folder.
        let mut attempts: Vec<Attempt> = Vec::new();
        let mut next = Some((command.to_owned(), String::new()));
        if let Some(manifest) = missing_manifest(command, worktree_path) {
            // Without the manifest anywhere, the code is not in the base: no
            // agent can fix that.
            if !crate::setup_rescue::manifest_below(worktree_path, manifest).await {
                block_feature_with_keyed_technical_task(
                    shared,
                    feature_id,
                    step_id,
                    &format!("technical:{key}"),
                    &format!(
                        "La base de '{}' ({}) no tiene {manifest}: el código del repo no está commiteado y subido. Commitealo, subilo a {} y tocá Reanudar.",
                        repo.name, worktree.base_branch, worktree.base_branch
                    ),
                )
                .await?;
                return Ok(SetupGate::Stop);
            }
            attempts.push(Attempt {
                command: command.to_owned(),
                folder: String::new(),
                log: format!("The root of the worktree has no {manifest}."),
            });
            next = None;
        }
        let mut rescues = 0;
        let mut diagnosis = None;
        loop {
            if let Some((run_command, folder)) = next.take() {
                let cwd = if folder.is_empty() {
                    worktree_path.to_path_buf()
                } else {
                    match crate::setup_rescue::accepted_folder(worktree_path, &folder).await {
                        Some(cwd) => cwd,
                        None => break,
                    }
                };
                // Installing is heavy: wait for a slot before the run counts as started.
                let heavy = match acquire_heavy(shared, feature_id, cmd_rx).await? {
                    Ok(permit) => permit,
                    Err(Halt::Paused) => return Ok(SetupGate::Paused),
                    Err(Halt::Cancelled) => return Ok(SetupGate::Stop),
                };
                save_setup(shared, feature_id, &key, step_id, "running", None).await?;
                let message = if rescues == 0 {
                    format!("Instalando dependencias de {}…", repo.name)
                } else if folder.is_empty() {
                    format!("Probando `{run_command}` en {}…", repo.name)
                } else {
                    format!("Probando `{run_command}` en {}/{folder}…", repo.name)
                };
                emit_feature_event(
                    shared,
                    feature_id,
                    FeatureEventKind::Setup,
                    json!({
                        "phase": "start",
                        "action": "dependencies.install",
                        "message": message,
                    }),
                )
                .await?;
                let result = install_with_repairs(shared, &cwd, &run_command).await;
                drop(heavy);
                let (status, log) = match &result {
                    Ok(log) => ("done", shared.redactor.redact(log)),
                    Err(log) => ("failed", shared.redactor.redact(log)),
                };
                save_setup(shared, feature_id, &key, step_id, status, Some(log.clone())).await?;
                emit_feature_event(
                    shared,
                    feature_id,
                    FeatureEventKind::Setup,
                    json!({ "phase": status, "action": "dependencies.install", "log": log }),
                )
                .await?;
                if result.is_ok() {
                    continue 'worktrees;
                }
                attempts.push(Attempt {
                    command: run_command,
                    folder,
                    log,
                });
            }
            if rescues == crate::setup_rescue::MAX_RESCUES {
                break;
            }
            rescues += 1;
            emit_feature_event(
                shared,
                feature_id,
                FeatureEventKind::Setup,
                json!({
                    "phase": "start",
                    "action": "dependencies.rescue",
                    "message": format!("Revisando por qué falló la instalación de {}…", repo.name),
                }),
            )
            .await?;
            let advice = crate::setup_rescue::advise(
                shared,
                Failure {
                    feature_id,
                    workspace_id: &feature.workspace_id,
                    repos: &workspace.repositories,
                    repo_name: &repo.name,
                    worktree: worktree_path,
                    attempts: &attempts,
                },
            )
            .await;
            match advice {
                Some(Advice::Retry {
                    command,
                    folder,
                    diagnosis: found,
                }) => {
                    diagnosis = Some(found);
                    next = Some((command, folder));
                }
                Some(Advice::Stop { diagnosis: found }) => {
                    diagnosis = Some(found);
                    break;
                }
                None => break,
            }
        }
        let log = attempts
            .last()
            .map(|attempt| attempt.log.as_str())
            .unwrap_or_default();
        let reason = match diagnosis {
            Some(diagnosis) => format!(
                "La instalación de dependencias de '{}' falló.\n\n{diagnosis}\n\n{log}",
                repo.name
            ),
            None => format!(
                "La instalación de dependencias de '{}' falló: {log}",
                repo.name
            ),
        };
        block_feature_with_keyed_technical_task(
            shared,
            feature_id,
            step_id,
            &format!("technical:{key}"),
            &reason,
        )
        .await?;
        return Ok(SetupGate::Stop);
    }
    Ok(SetupGate::Continue)
}

/// The file the install `command` needs, when the worktree at `dir` lacks it.
/// Only for the package managers whose manifest is certain.
fn missing_manifest(command: &str, dir: &Path) -> Option<&'static str> {
    let manifest = match command.split_whitespace().next()? {
        "pnpm" | "npm" | "yarn" | "bun" => "package.json",
        "cargo" => "Cargo.toml",
        "go" => "go.mod",
        "bundle" => "Gemfile",
        "composer" => "composer.json",
        _ => return None,
    };
    (!dir.join(manifest).exists()).then_some(manifest)
}

async fn prepare_from_plan(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    deliverable: Option<Deliverable>,
    plan: &TechnicalPlan,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<SetupGate, EngineError> {
    if deliverable == Some(Deliverable::Code) {
        for setup in &plan.external_setup {
            let key = format!("external:{}", setup.requirement);
            if let Some(gate) =
                ensure_external(shared, feature_id, step_id, &key, setup, cmd_rx).await?
            {
                return Ok(gate);
            }
        }
    }
    for setup in plan
        .local_setup
        .iter()
        .filter(|item| item.consumer_step == step_id)
    {
        use sha2::{Digest, Sha256};
        let key = format!(
            "local-v2:{}",
            hex::encode(Sha256::digest(serde_json::to_vec(setup)?))
        );
        match run_local_setup(shared, feature_id, step_id, &key, setup, cmd_rx).await? {
            SetupGate::Continue => {}
            other => return Ok(other),
        }
    }
    Ok(SetupGate::Continue)
}

async fn ensure_external(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    key: &str,
    setup: &crate::plan_schema::ExternalSetup,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Option<SetupGate>, EngineError> {
    if let Some(existing) = shared.store.get_setup_run(feature_id, key).await?
        && existing.status == "done"
    {
        return Ok(None);
    }
    let logical_key = format!("setup:{key}");
    let task_id = if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?
    {
        existing.id
    } else {
        let created = shared
            .store
            .create_human_task_with_key(
                store::NewHumanTask {
                    feature_id: feature_id.to_owned(),
                    step: step_id.to_owned(),
                    kind: HumanTaskKind::MissingSetup,
                    title: format!("Setup externo: {}", setup.requirement),
                    instructions_md: format!(
                        "{}\n\nCómo verificarlo: {}",
                        setup.requirement, setup.verify
                    ),
                    options: vec![HumanTaskOption {
                        id: "done".to_owned(),
                        label: "Ya está listo".to_owned(),
                        description: None,
                    }],
                    expected_response: "Confirmá cuando el setup externo esté listo.".to_owned(),
                },
                Some(&logical_key),
                Some(&shared.redactor),
            )
            .await?;
        shared
            .events
            .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
                created.task.clone(),
            )));
        shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &created.feature,
            )));
        created.task.id
    };
    if shared.store.get_human_task(&task_id).await?.status == HumanTaskStatus::Resolved {
        save_setup(shared, feature_id, key, step_id, "done", None).await?;
        return Ok(None);
    }
    match wait_for_task_resolution(shared, &task_id, cmd_rx).await? {
        TaskWaitOutcome::Resolved(_) => {
            save_setup(shared, feature_id, key, step_id, "done", None).await?;
            Ok(None)
        }
        TaskWaitOutcome::Paused => Ok(Some(SetupGate::Paused)),
        TaskWaitOutcome::Cancelled => Ok(Some(SetupGate::Stop)),
    }
}

async fn run_local_setup(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    key: &str,
    setup: &LocalSetup,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<SetupGate, EngineError> {
    let previous = shared.store.get_setup_run(feature_id, key).await?;
    if previous.as_ref().is_some_and(|run| run.status == "done") {
        return Ok(SetupGate::Continue);
    }
    let action = match LocalAction::parse(setup) {
        Ok(LocalAction::Dependencies) => {
            return install_dependencies(
                shared,
                feature_id,
                step_id,
                setup.repo.as_deref(),
                cmd_rx,
            )
            .await;
        }
        action => action,
    };
    // A `running` row keeps its attempt number. Kern's own installs are safe to
    // repeat, so only free commands need a new decision after an interruption.
    let interrupted = previous
        .as_ref()
        .filter(|run| run.status == "running")
        .map(|run| {
            run.log_text
                .as_deref()
                .and_then(|text| text.parse::<u32>().ok())
                .unwrap_or(1)
        });
    let attempt = interrupted.map_or(1, |previous| previous.saturating_add(1));
    let command = match action {
        Ok(LocalAction::Command(command)) => Some(command),
        _ => None,
    };
    let reason = if interrupted.is_some() && command.is_some() {
        Some("el intento anterior se interrumpió y pudo quedar a medias")
    } else if setup.sudo {
        Some("necesita sudo")
    } else if setup.writes_outside {
        Some("escribe fuera del directorio de datos y del worktree")
    } else if setup.downloads_unnamed {
        Some("descarga algo que el plan no nombra")
    } else if command.is_some_and(|command| {
        command_reaches_outside(command)
            || previous
                .as_ref()
                .is_some_and(|run| run.status == NEEDS_PERMISSION)
    }) {
        Some(OUT_OF_SCOPE)
    } else {
        None
    };
    let mut approved = false;
    if let Some(why) = reason {
        let retry = interrupted.is_some().then_some(attempt);
        match ask_setup_permission(shared, feature_id, step_id, key, setup, why, retry, cmd_rx)
            .await?
        {
            SetupGate::Continue => approved = true,
            other => return Ok(other),
        }
    }
    // The command is heavy: wait for a slot before the run counts as started.
    let mut heavy = match acquire_heavy(shared, feature_id, cmd_rx).await? {
        Ok(permit) => Some(permit),
        Err(Halt::Paused) => return Ok(SetupGate::Paused),
        Err(Halt::Cancelled) => return Ok(SetupGate::Stop),
    };
    save_setup(
        shared,
        feature_id,
        key,
        step_id,
        "running",
        Some(attempt.to_string()),
    )
    .await?;
    emit_feature_event(
        shared,
        feature_id,
        FeatureEventKind::Setup,
        json!({
            "phase": "start",
            "action": setup.action,
            "message": setup_start_message(setup),
        }),
    )
    .await?;
    let cwd = setup_dir(shared, feature_id, setup).await?;
    let result = match (action, cwd) {
        (Err(err), _) | (_, Err(err)) => Err(err),
        (Ok(action), Ok(cwd)) => match action {
            LocalAction::InstallChromium => {
                install_browser(&shared.data_dir, &shared.browser_install_command).await
            }
            LocalAction::RustTarget(target) => add_rust_target(shared, &cwd, target).await,
            LocalAction::NpmTool(package) => {
                let command = format!(
                    "npm install --prefix . --cache ./npm-cache --no-audit --no-fund {package}"
                );
                install_tool(shared, &command).await
            }
            LocalAction::CargoTool { name, version } => {
                install_tool(
                    shared,
                    &format!("cargo install --root . --locked --version {version} {name}"),
                )
                .await
            }
            LocalAction::Dependencies => Ok(String::new()),
            LocalAction::Command(command) if approved => {
                run_approved_setup(shared, &cwd, command).await
            }
            LocalAction::Command(command) => {
                match run_confined_setup(shared, &cwd, command).await {
                    // The profile stopped it: it needs more than Kern may give alone.
                    Err(log) if blocked_by_scope(&log) => {
                        // Waiting for the user must not hold the slot.
                        drop(heavy.take());
                        save_setup(
                            shared,
                            feature_id,
                            key,
                            step_id,
                            NEEDS_PERMISSION,
                            Some(shared.redactor.redact(&log)),
                        )
                        .await?;
                        match ask_setup_permission(
                            shared,
                            feature_id,
                            step_id,
                            key,
                            setup,
                            OUT_OF_SCOPE,
                            None,
                            cmd_rx,
                        )
                        .await?
                        {
                            SetupGate::Continue => {}
                            other => return Ok(other),
                        }
                        heavy = match acquire_heavy(shared, feature_id, cmd_rx).await? {
                            Ok(permit) => Some(permit),
                            Err(Halt::Paused) => return Ok(SetupGate::Paused),
                            Err(Halt::Cancelled) => return Ok(SetupGate::Stop),
                        };
                        save_setup(
                            shared,
                            feature_id,
                            key,
                            step_id,
                            "running",
                            Some(attempt.to_string()),
                        )
                        .await?;
                        run_approved_setup(shared, &cwd, command).await
                    }
                    other => other,
                }
            }
        },
    };
    drop(heavy);
    match result {
        Ok(log) => {
            let log = shared.redactor.redact(&log);
            save_setup(shared, feature_id, key, step_id, "done", Some(log.clone())).await?;
            emit_feature_event(
                shared,
                feature_id,
                FeatureEventKind::Setup,
                json!({ "phase": "done", "action": setup.action, "log": log }),
            )
            .await?;
            Ok(SetupGate::Continue)
        }
        Err(log) => {
            let log = shared.redactor.redact(&log);
            save_setup(
                shared,
                feature_id,
                key,
                step_id,
                "failed",
                Some(log.clone()),
            )
            .await?;
            emit_feature_event(
                shared,
                feature_id,
                FeatureEventKind::Setup,
                json!({ "phase": "failed", "action": setup.action, "log": log }),
            )
            .await?;
            block_feature_with_keyed_technical_task(
                shared,
                feature_id,
                step_id,
                &format!("technical:setup:{key}"),
                &format!("El setup local falló: {log}"),
            )
            .await?;
            Ok(SetupGate::Stop)
        }
    }
}

const NEEDS_PERMISSION: &str = "needs_permission";
const OUT_OF_SCOPE: &str =
    "el comando sale del alcance que Kern puede confinar: rutas externas, red o permisos";

/// Asks first for what clearly leaves the worktree and Kern's tools. The profile
/// still confines everything this misses.
fn command_reaches_outside(command: &str) -> bool {
    crate::delegated::command_exposes(command)
        || command
            .split(|ch: char| ch.is_whitespace() || "\"'=;()&|<>".contains(ch))
            .any(|token| {
                token == "sudo"
                    || token == ".."
                    || token.starts_with('~')
                    || token.starts_with("../")
                    || token.contains("/../")
                    || (token.starts_with('/')
                        && !["/bin/", "/usr/bin/", "/dev/null"]
                            .iter()
                            .any(|prefix| token.starts_with(prefix)))
            })
}

fn blocked_by_scope(log: &str) -> bool {
    let lower = log.to_ascii_lowercase();
    crate::delegated::output_is_sandbox_block(log)
        || [
            "could not resolve",
            "couldn't resolve",
            "enotfound",
            "eai_again",
            "nodename nor servname",
            "network is unreachable",
        ]
        .iter()
        .any(|text| lower.contains(text))
}

/// Worktree of the setup's repository, or Kern's tools when it names none.
async fn setup_dir(
    shared: &EngineShared,
    feature_id: &str,
    setup: &LocalSetup,
) -> Result<Result<PathBuf, String>, EngineError> {
    let Some(name) = &setup.repo else {
        return Ok(private_setup_dir(&shared.data_dir, TOOLS_DIR));
    };
    let feature = shared.store.get_feature(feature_id).await?;
    let workspace = shared.store.feature_workspace(&feature.id).await?;
    let repo = workspace
        .repositories
        .iter()
        .find(|repo| &repo.name == name || &repo.id == name);
    let worktree = shared
        .store
        .list_feature_worktrees(feature_id)
        .await?
        .into_iter()
        .find(|worktree| {
            worktree.state == WorktreeState::Active
                && repo.is_some_and(|repo| repo.id == worktree.repo_id)
        });
    Ok(worktree
        .map(|worktree| PathBuf::from(worktree.path))
        .ok_or_else(|| format!("El repositorio '{name}' no tiene un worktree activo.")))
}

/// Runs a command that may only write to `writable` and its own scratch directory.
async fn run_in_profile(
    shared: &EngineShared,
    cwd: &Path,
    writable: &[&Path],
    command: &str,
    resource: ShellResource,
    extra_env: &[(&str, &Path)],
    timeout: Duration,
) -> Result<String, String> {
    let scratch = tempfile::tempdir().map_err(|err| err.to_string())?;
    let mut roots = writable.to_vec();
    roots.push(scratch.path());
    let profile = agents::filesystem_sandbox::shell_profile(
        &roots,
        &[cwd],
        std::slice::from_ref(&shared.data_dir),
        resource,
    )
    .map_err(|err| err.to_string())?;
    let mut env =
        agents::filesystem_sandbox::toolchain_env(scratch.path()).map_err(|err| err.to_string())?;
    env.extend(tools_env(&shared.data_dir));
    for (name, path) in [("HOME", scratch.path()), ("TMPDIR", scratch.path())]
        .iter()
        .chain(extra_env)
    {
        env.insert((*name).to_owned(), path.to_string_lossy().into_owned());
    }
    run_setup_command_with(
        cwd,
        command,
        &shared.redactor,
        &env,
        timeout,
        Some(&profile),
    )
    .await
}

async fn run_confined_setup(
    shared: &EngineShared,
    cwd: &Path,
    command: &str,
) -> Result<String, String> {
    let tools = private_setup_dir(&shared.data_dir, TOOLS_DIR)?;
    run_in_profile(
        shared,
        cwd,
        &[cwd, &tools],
        command,
        ShellResource::Restricted,
        &[],
        SETUP_TIMEOUT,
    )
    .await
}

/// The toolchain comes from the repository's `rust-toolchain` file. Only rustup's
/// own directory is writable.
async fn add_rust_target(
    shared: &EngineShared,
    cwd: &Path,
    target: &str,
) -> Result<String, String> {
    let rustup = agents::filesystem_sandbox::rustup_home()
        .ok_or_else(|| "No se encontró el directorio de rustup.".to_owned())?;
    run_in_profile(
        shared,
        cwd,
        &[&rustup],
        &format!("{} target add {target}", shared.rustup_program),
        ShellResource::Download,
        &[],
        DOWNLOAD_TIMEOUT,
    )
    .await
}

async fn install_tool(shared: &EngineShared, command: &str) -> Result<String, String> {
    let tools = private_setup_dir(&shared.data_dir, TOOLS_DIR)?;
    // Cargo needs a home it can download to. The user's cache stays read-only.
    let cargo_home = tempfile::tempdir_in(&tools).map_err(|err| err.to_string())?;
    run_in_profile(
        shared,
        &tools,
        &[&tools],
        command,
        ShellResource::Download,
        &[("CARGO_HOME", cargo_home.path())],
        DOWNLOAD_TIMEOUT,
    )
    .await
}

async fn run_approved_setup(
    shared: &EngineShared,
    cwd: &Path,
    command: &str,
) -> Result<String, String> {
    let profile = agents::filesystem_sandbox::approved_setup_profile(
        &shared.data_dir,
        &shared.git_config.worktrees_root,
        cwd,
    )
    .map_err(|err| err.to_string())?;
    run_setup_command_with(
        cwd,
        command,
        &shared.redactor,
        &tools_env(&shared.data_dir),
        SETUP_TIMEOUT,
        Some(&profile),
    )
    .await
}

fn setup_start_message(setup: &LocalSetup) -> String {
    if matches!(LocalAction::parse(setup), Ok(LocalAction::InstallChromium)) {
        "Instalando Chromium de Playwright…".to_owned()
    } else {
        format!("Preparando {}…", setup.target)
    }
}

#[allow(clippy::too_many_arguments)]
async fn ask_setup_permission(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    key: &str,
    setup: &LocalSetup,
    why: &str,
    retry: Option<u32>,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<SetupGate, EngineError> {
    let logical_key = match retry {
        Some(attempt) => format!("setup-permission:{key}:retry-{attempt}"),
        None => format!("setup-permission:{key}"),
    };
    let task_id = if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?
    {
        existing.id
    } else {
        let created = shared
            .store
            .create_human_task_with_key(
                store::NewHumanTask {
                    feature_id: feature_id.to_owned(),
                    step: step_id.to_owned(),
                    kind: HumanTaskKind::Permission,
                    title: format!("Permitir setup local ({why})"),
                    instructions_md: format!(
                        "Acción: {}\nDestino: {}\nComando: {}\nMotivo: {why}",
                        setup.action,
                        setup.target,
                        setup.command.as_deref().unwrap_or("(sin comando)")
                    ),
                    options: vec![
                        HumanTaskOption {
                            id: "approve_once".to_owned(),
                            label: "Permitir".to_owned(),
                            description: None,
                        },
                        HumanTaskOption {
                            id: "deny".to_owned(),
                            label: "Denegar".to_owned(),
                            description: None,
                        },
                    ],
                    expected_response: "Permití o denegá este setup.".to_owned(),
                },
                Some(&logical_key),
                Some(&shared.redactor),
            )
            .await?;
        shared
            .events
            .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
                created.task.clone(),
            )));
        created.task.id
    };
    let task = shared.store.get_human_task(&task_id).await?;
    let response = if task.status == HumanTaskStatus::Resolved {
        task.response.unwrap_or_default()
    } else {
        match wait_for_task_resolution(shared, &task_id, cmd_rx).await? {
            TaskWaitOutcome::Resolved(task) => task.response.unwrap_or_default(),
            TaskWaitOutcome::Paused => return Ok(SetupGate::Paused),
            TaskWaitOutcome::Cancelled => return Ok(SetupGate::Stop),
        }
    };
    if !crate::delegated::is_approval(response.selected_option.as_deref()) {
        block_feature_with_keyed_technical_task(
            shared,
            feature_id,
            step_id,
            &format!("technical:setup-denied:{key}"),
            "El usuario no autorizó el setup local.",
        )
        .await?;
        return Ok(SetupGate::Stop);
    }
    Ok(SetupGate::Continue)
}

fn private_setup_dir(data_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let directory = data_dir.join(name);
    fs::create_dir_all(&directory).map_err(|err| err.to_string())?;
    let data_root = data_dir.canonicalize().map_err(|err| err.to_string())?;
    let effective = directory.canonicalize().map_err(|err| err.to_string())?;
    if effective != data_root.join(name) {
        return Err("El destino del setup debe estar dentro del directorio de datos.".to_owned());
    }
    Ok(directory)
}

pub async fn install_browser(data_dir: &Path, command: &str) -> Result<String, String> {
    let browsers = private_setup_dir(data_dir, "browsers")?;
    let marker = browsers.join("chromium.ok");
    if marker.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return Ok(format!(
            "Chromium ya estaba instalado en {}",
            browsers.display()
        ));
    }
    let scratch = tempfile::tempdir_in(&browsers).map_err(|err| err.to_string())?;
    let profile = agents::filesystem_sandbox::shell_profile(
        &[&browsers, scratch.path()],
        &[],
        &[],
        ShellResource::Download,
    )
    .map_err(|err| err.to_string())?;
    let mut env = BTreeMap::from([(
        "PLAYWRIGHT_BROWSERS_PATH".to_owned(),
        browsers.display().to_string(),
    )]);
    for key in ["HOME", "TMPDIR"] {
        env.insert(
            key.to_owned(),
            scratch.path().to_string_lossy().into_owned(),
        );
    }
    let log = run_setup_command_with(
        &browsers,
        command,
        &kern_core::Redactor::new(),
        &env,
        DOWNLOAD_TIMEOUT,
        Some(&profile),
    )
    .await?;
    use std::io::Write as _;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(mut file) => file.write_all(b"ok").map_err(|err| err.to_string())?,
        Err(err)
            if err.kind() == io::ErrorKind::AlreadyExists
                && marker.symlink_metadata().is_ok_and(|meta| meta.is_file()) => {}
        Err(err) => return Err(err.to_string()),
    }
    Ok(log)
}

pub async fn supervised_install(
    worktree: &Path,
    command: &str,
    redactor: &kern_core::Redactor,
) -> Result<String, String> {
    supervised_install_in(worktree, command, redactor, &BTreeMap::new()).await
}

/// Like [`supervised_install`], with `env` added to the install's environment.
async fn supervised_install_in(
    worktree: &Path,
    command: &str,
    redactor: &kern_core::Redactor,
    env: &BTreeMap<String, String>,
) -> Result<String, String> {
    let run = |command: String| async move {
        run_setup_command_with(
            worktree,
            &command,
            redactor,
            env,
            git::DEFAULT_INSTALL_TIMEOUT,
            None,
        )
        .await
    };
    let first = run(command.to_owned()).await;
    let Err(output) = first else {
        return first;
    };
    if !output.contains(PNPM_NO_TTY) {
        return Err(output);
    }
    remove_contained_node_modules(worktree).map_err(|err| err.to_string())?;
    run(strip_frozen_install(command)).await
}

/// What a failed install says about fixing it without an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallRepair {
    /// `node_modules` was left half-written or corrupt: delete it, install again.
    CleanReinstall,
    /// The package manager itself is missing: Kern installs it among its tools.
    MissingTool(&'static str),
    None,
}

/// Package managers Kern can install among its own tools with npm.
const NPM_TOOLS: [&str; 2] = ["pnpm", "yarn"];

/// Signs, in an install's output, of a `node_modules` that is broken rather
/// than of a problem in the project.
const BROKEN_MODULES: [&str; 6] = [
    "ENOTEMPTY",
    "EEXIST",
    "EINTEGRITY",
    "ERR_PNPM_TARBALL_INTEGRITY",
    "ERR_PNPM_ENOENT",
    "Cannot read properties of null",
];

pub(crate) fn install_repair(command: &str, output: &str) -> InstallRepair {
    let program = command
        .split_whitespace()
        .find(|word| !word.contains('='))
        .unwrap_or_default();
    if let Some(tool) = NPM_TOOLS.iter().find(|tool| **tool == program) {
        let missing = [
            format!("{tool}: command not found"),
            format!("{tool}: not found"),
            format!("command not found: {tool}"),
        ];
        if missing.iter().any(|sign| output.contains(sign.as_str())) {
            return InstallRepair::MissingTool(tool);
        }
    }
    if BROKEN_MODULES.iter().any(|sign| output.contains(sign)) {
        return InstallRepair::CleanReinstall;
    }
    InstallRepair::None
}

/// Installs the dependencies with Kern's tools on `PATH`, and fixes by itself
/// what needs no agent: a broken `node_modules` or a missing pnpm or yarn.
async fn install_with_repairs(
    shared: &EngineShared,
    cwd: &Path,
    command: &str,
) -> Result<String, String> {
    let redactor = &shared.redactor;
    let first = supervised_install_in(cwd, command, redactor, &tools_env(&shared.data_dir)).await;
    let Err(output) = first else {
        return first;
    };
    match install_repair(command, &output) {
        InstallRepair::CleanReinstall => {
            remove_contained_node_modules(cwd).map_err(|err| err.to_string())?;
            supervised_install_in(cwd, command, redactor, &tools_env(&shared.data_dir))
                .await
                .map_err(|again| {
                    format!("{output}\n\nKern borró node_modules y volvió a instalar:\n{again}")
                })
        }
        InstallRepair::MissingTool(tool) => {
            let install =
                format!("npm install --prefix . --cache ./npm-cache --no-audit --no-fund {tool}");
            install_tool(shared, &install).await.map_err(|log| {
                format!("{output}\n\nKern no pudo instalar {tool} entre sus herramientas: {log}")
            })?;
            supervised_install_in(cwd, command, redactor, &tools_env(&shared.data_dir)).await
        }
        InstallRepair::None => Err(output),
    }
}

pub fn strip_frozen_install(command: &str) -> String {
    command
        .replace("CI=true", "")
        .replace("--frozen-lockfile", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Deletes `node_modules` directories that live inside `root`.
///
/// Symlinks are removed as links. Nothing outside `root` is deleted.
pub fn remove_contained_node_modules(root: &Path) -> io::Result<()> {
    fn walk(root: &Path, dir: &Path) -> io::Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if !path.starts_with(root) {
                continue;
            }
            let file_type = entry.file_type()?;
            if entry.file_name() == "node_modules" {
                remove_tree_nofollow(&path, file_type.is_symlink())?;
                continue;
            }
            if file_type.is_dir() && !file_type.is_symlink() {
                walk(root, &path)?;
            }
        }
        Ok(())
    }
    walk(root, root)
}

fn remove_tree_nofollow(path: &Path, is_symlink: bool) -> io::Result<()> {
    if is_symlink || path.is_symlink() {
        return fs::remove_file(path);
    }
    if path.is_dir() {
        let entries = fs::read_dir(path)?;
        for entry in entries {
            let entry = entry?;
            let child = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                fs::remove_file(&child)?;
            } else if file_type.is_dir() {
                remove_tree_nofollow(&child, false)?;
            } else {
                fs::remove_file(&child)?;
            }
        }
        fs::remove_dir(path)?;
    } else if path.exists() || path.symlink_metadata().is_ok() {
        fs::remove_file(path)?;
    }
    Ok(())
}

async fn run_setup_command_with(
    cwd: &Path,
    command: &str,
    redactor: &kern_core::Redactor,
    allowed_env: &BTreeMap<String, String>,
    timeout: Duration,
    sandbox_profile: Option<&str>,
) -> Result<String, String> {
    let host_env = std::env::vars().collect();
    let output = run_shell(
        ShellRequest {
            command,
            cwd,
            allowed_env,
            host_env: &host_env,
            redactor,
            timeout,
            sandbox_profile,
        },
        &CancelToken::new(),
    )
    .await
    .map_err(|err| err.to_string())?;
    if output.timed_out {
        return Err(format!("timeout\n{}", output.output));
    }
    if output.exit_code == Some(0) {
        Ok(output.output)
    } else {
        Err(output.output)
    }
}

async fn load_plan(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<TechnicalPlan>, EngineError> {
    let Some(record) = shared.store.latest_feature_plan(feature_id).await? else {
        return Ok(None);
    };
    let value = serde_json::from_str(&record.plan_json)?;
    Ok(Some(
        validate_plan_output(&value).map_err(EngineError::InvalidState)?,
    ))
}

async fn save_setup(
    shared: &EngineShared,
    feature_id: &str,
    key: &str,
    step_id: &str,
    status: &str,
    log_text: Option<String>,
) -> Result<(), EngineError> {
    shared
        .store
        .save_setup_run(&SetupRunRecord {
            feature_id: feature_id.to_owned(),
            setup_key: key.to_owned(),
            consumer_step: step_id.to_owned(),
            status: status.to_owned(),
            log_text,
            finished_at: Some(now_stamp()),
        })
        .await?;
    Ok(())
}

fn now_stamp() -> String {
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

pub fn browser_marker(data_dir: &Path) -> PathBuf {
    data_dir.join("browsers").join("chromium.ok")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_missing_pnpm_or_yarn_is_installed_and_a_broken_node_modules_is_cleaned() {
        assert_eq!(
            install_repair("pnpm install", "sh: pnpm: command not found"),
            InstallRepair::MissingTool("pnpm")
        );
        assert_eq!(
            install_repair(
                "CI=true yarn install --frozen-lockfile",
                "/bin/sh: yarn: not found"
            ),
            InstallRepair::MissingTool("yarn")
        );
        assert_eq!(
            install_repair("npm ci", "npm ERR! code ENOTEMPTY rename node_modules/.x"),
            InstallRepair::CleanReinstall
        );
        assert_eq!(
            install_repair(
                "pnpm install",
                "ERR_PNPM_TARBALL_INTEGRITY  Got unexpected checksum"
            ),
            InstallRepair::CleanReinstall
        );
        // npm is not installed by Kern, and a project error is the project's.
        assert_eq!(
            install_repair("npm install", "sh: npm: command not found"),
            InstallRepair::None
        );
        assert_eq!(
            install_repair(
                "pnpm install",
                "ERR_PNPM_NO_MATCHING_VERSION  No matching version"
            ),
            InstallRepair::None
        );
    }

    #[test]
    fn names_the_manifest_the_install_command_needs() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            missing_manifest("pnpm install", dir.path()),
            Some("package.json")
        );
        assert_eq!(
            missing_manifest("cargo fetch", dir.path()),
            Some("Cargo.toml")
        );
        assert_eq!(
            missing_manifest("go mod download", dir.path()),
            Some("go.mod")
        );
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(
            missing_manifest("pnpm install --frozen-lockfile", dir.path()),
            None
        );
    }

    #[test]
    fn unknown_install_commands_are_left_to_run() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(missing_manifest("make deps", dir.path()), None);
        assert_eq!(missing_manifest("cd web && pnpm install", dir.path()), None);
        assert_eq!(missing_manifest("  ", dir.path()), None);
    }

    #[test]
    fn node_modules_cleanup_stays_inside_the_worktree() {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        let outside = root.path().join("outside");
        fs::create_dir_all(work.join("node_modules").join("pkg")).unwrap();
        fs::create_dir_all(work.join("vendor").join("node_modules")).unwrap();
        fs::create_dir_all(outside.join("node_modules")).unwrap();
        fs::write(work.join("keep.txt"), "keep").unwrap();
        fs::write(work.join("node_modules").join("pkg").join("index.js"), "x").unwrap();
        fs::write(work.join("vendor").join("node_modules").join("a.js"), "a").unwrap();
        fs::write(outside.join("secret"), "secret").unwrap();
        fs::write(outside.join("node_modules").join("keep.js"), "k").unwrap();
        fs::create_dir_all(work.join("nested")).unwrap();
        symlink(outside.join("node_modules"), work.join("linked_modules")).unwrap();
        symlink(
            outside.join("node_modules"),
            work.join("nested").join("node_modules"),
        )
        .unwrap();

        remove_contained_node_modules(&work).unwrap();

        assert!(!work.join("node_modules").exists());
        assert!(!work.join("vendor").join("node_modules").exists());
        assert!(!work.join("nested").join("node_modules").exists());
        assert_eq!(fs::read_to_string(work.join("keep.txt")).unwrap(), "keep");
        assert!(work.join("linked_modules").exists());
        assert_eq!(
            fs::read_to_string(outside.join("secret")).unwrap(),
            "secret"
        );
        assert_eq!(
            fs::read_to_string(outside.join("node_modules").join("keep.js")).unwrap(),
            "k"
        );
    }

    #[test]
    fn strip_frozen_install_removes_ci_and_frozen_lockfile() {
        assert_eq!(
            strip_frozen_install("CI=true pnpm install --frozen-lockfile"),
            "pnpm install"
        );
    }

    #[tokio::test]
    async fn browser_install_keeps_the_browsers_path_for_every_command_in_the_chain() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("with space");
        install_browser(
            &data_dir,
            "true && printf '%s' \"$PLAYWRIGHT_BROWSERS_PATH\" > seen",
        )
        .await
        .unwrap();
        let browsers = data_dir.join("browsers");
        assert_eq!(
            fs::read_to_string(browsers.join("seen")).unwrap(),
            browsers.display().to_string()
        );
        assert!(browser_marker(&data_dir).is_file());
    }

    #[tokio::test]
    async fn pnpm_no_tty_cleans_and_retries_once_without_ci() {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        fs::create_dir_all(work.join("node_modules")).unwrap();
        fs::write(work.join("keep.txt"), "keep").unwrap();
        let script = root.path().join("install.sh");
        fs::write(
            &script,
            "#!/bin/sh\nif [ -d node_modules ]; then\n  echo ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY\n  exit 1\nfi\nif [ \"$CI\" = true ]; then\n  echo still-ci\n  exit 2\nfi\necho retried\n",
        )
        .unwrap();
        let command = format!("CI=true sh {} --frozen-lockfile", script.display());
        let log = supervised_install(&work, &command, &kern_core::Redactor::new())
            .await
            .unwrap();
        assert!(log.contains("retried"), "{log}");
        assert!(!work.join("node_modules").exists());
        assert_eq!(fs::read_to_string(work.join("keep.txt")).unwrap(), "keep");
    }
}
