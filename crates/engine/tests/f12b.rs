//! F-12b: workflow drafts, delegated commands, setup, evidence and retry budget.
//!
//! Values are synthetic and created in the test. Nothing reads a real `.env`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestKind, AgentRequestResponse, AuthState,
    BoxFuture, FakeProvider, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::{
    EngineConfig, EngineHandle, KernStepContext, KernStepKind, KernStepRunner,
    ProductionKernStepRunner, StepResult, builtin_prompt_for, find_builtin_template,
    parse_and_validate_workflow, pending_manual_checks,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskKind, HumanTaskResponse, REDACTED};
use protocol::{
    Brief, BriefAcceptanceCriterion, BriefAffectedRepo, BriefUseCase, FeatureApplyWorkflowParams,
    FeatureCreateParams, FeatureStatus, FeatureUpdateWorkflowDraftParams, VerificationMethod,
};
use serde_json::{Value, json};
use store::{
    DelegatedCommandRecord, FeaturePlanRecord, InboxFilter, NewRepository, NewWorkspace,
    RepoCommands, RepoStack, RoleSettingRecord, ServicePermissionRecord, Store,
};

const SECRET: &str = "supersecretvalue-for-test";

fn fake_gh_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("git")
        .join("tests")
        .join("fixtures")
        .join("fake-gh.sh")
}

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_temp_repo(dir: &Path, name: &str) -> PathBuf {
    let bare = dir.join(format!("{name}.git"));
    let repo = dir.join(name);
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Engine Test"]);
    git_ok(&repo, &["config", "user.email", "engine@kern.local"]);
    std::fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    repo
}

fn test_git_config(worktrees_root: &Path, gh_state: &Path) -> GitConfig {
    GitConfig::new(worktrees_root)
        .with_gh_bin(fake_gh_path())
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env("FAKE_GH_STATE_DIR", gh_state.to_string_lossy().into_owned())
}

fn event_line(event: &AgentEvent) -> String {
    serde_json::to_string(event).unwrap()
}

fn done(text: &str, structured: Option<Value>) -> String {
    event_line(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: text.to_owned(),
        structured_output: structured,
    })
}

fn brief_json(repos: &[(&str, &str)], statement: &str) -> Value {
    json!({
        "affectedRepos": repos.iter().map(|(name, reason)| json!({
            "repo": name,
            "reason": reason,
            "changes": ["Add the feature"]
        })).collect::<Vec<_>>(),
        "summary": "Implements the requested change.",
        "useCases": [
            {"title": "Primary", "description": "Works end to end", "edgeCase": false},
            {"title": "Empty", "description": "Rejects an empty request", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": statement, "verification": "integration"}
        ],
        "questions": []
    })
}

fn brief_turn(repos: &[(&str, &str)], statement: &str) -> String {
    let brief = brief_json(repos, statement);
    done(&brief.to_string(), Some(brief))
}

/// A brief whose only criterion the user approved as a manual test.
fn manual_brief_turn(repos: &[(&str, &str)], statement: &str) -> String {
    let mut brief = brief_json(repos, statement);
    brief["acceptanceCriteria"][0]["verification"] = json!("manual");
    done(&brief.to_string(), Some(brief))
}

fn request(id: &str, kind: AgentRequestKind, title: &str, payload: Value) -> String {
    event_line(&AgentEvent::Request {
        request_id: id.to_owned(),
        kind,
        title: title.to_owned(),
        details: Some(title.to_owned()),
        payload,
    })
}

fn kern_command(
    id: &str,
    purpose: &str,
    command: &str,
    variables: &[&str],
    sandbox: bool,
) -> String {
    request(
        id,
        AgentRequestKind::Permission,
        command,
        json!({
            "type": "kern.command",
            "requestId": id,
            "purpose": purpose,
            "command": command,
            "variables": variables,
            "criteria": ["AC-1"],
            "sandboxBlocked": sandbox
        }),
    )
}

async fn wait_until<F, Fut>(timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if f().await {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for engine condition"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_task(store: &Store, feature_id: &str, step: &str) -> store::HumanTaskRecord {
    wait_until(Duration::from_secs(8), || async {
        store
            .find_pending_task(feature_id, step)
            .await
            .unwrap()
            .is_some()
    })
    .await;
    store
        .find_pending_task(feature_id, step)
        .await
        .unwrap()
        .unwrap()
}

async fn wait_inbox_title(store: &Store, feature_id: &str, needle: &str) -> store::HumanTaskRecord {
    wait_until(Duration::from_secs(8), || async {
        store
            .list_inbox(InboxFilter {
                workspace_id: None,
                feature_id: Some(feature_id.to_owned()),
            })
            .await
            .unwrap()
            .iter()
            .any(|task| task.title.contains(needle))
    })
    .await;
    store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(feature_id.to_owned()),
        })
        .await
        .unwrap()
        .into_iter()
        .find(|task| task.title.contains(needle))
        .unwrap()
}

async fn answer(
    store: &Store,
    engine: &EngineHandle,
    feature_id: &str,
    task_id: &str,
    option: Option<&str>,
    text: Option<&str>,
) {
    store
        .respond_human_task(
            task_id,
            HumanTaskResponse {
                selected_option: option.map(str::to_owned),
                text: text.map(str::to_owned),
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(feature_id, task_id);
}

struct SeqRunner {
    findings: Mutex<Vec<Option<String>>>,
    calls: AtomicUsize,
}

impl KernStepRunner for SeqRunner {
    fn run(&self, _ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let finding = self.findings.lock().unwrap().get(n).cloned().flatten();
        Box::pin(async move {
            match finding {
                Some(text) => StepResult::Failed {
                    findings: vec![text],
                },
                None => StepResult::Passed {
                    output: Some(json!({"ok": true})),
                },
            }
        })
    }
}

struct RecordTestsRunner {
    inner: Arc<dyn KernStepRunner>,
    store: Store,
}

impl KernStepRunner for RecordTestsRunner {
    fn run(&self, ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        let inner = Arc::clone(&self.inner);
        let store = self.store.clone();
        Box::pin(async move {
            let result = inner.run(ctx.clone(), kind).await;
            if matches!(result, StepResult::Passed { .. }) {
                let rows: Vec<store::VerificationResultRecord> = ctx
                    .repos
                    .iter()
                    .map(|repo| store::VerificationResultRecord {
                        id: store::new_row_id(),
                        feature_id: ctx.feature_id.clone(),
                        repo_id: repo.repo_id.clone(),
                        step_id: ctx.step_id.clone(),
                        cycle: ctx.cycle,
                        check_name: Some("test".to_owned()),
                        command: Some("stub-test".to_owned()),
                        status: "passed".to_owned(),
                        diagnosis: None,
                        log_ref: None,
                        created_at: String::new(),
                    })
                    .collect();
                let _ = store.insert_verification_results(&rows).await;
            }
            result
        })
    }
}

fn install_fake_playwright(data_dir: &Path, report_json: &str) {
    let bin = data_dir.join("browsers/node_modules/.bin/playwright");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    let report_json = report_json.replace('\'', "'\\''");
    let script = format!("#!/bin/sh\nprintf '%s\\n' '{report_json}'\n");
    std::fs::write(&bin, script).unwrap();
    let mut perms = std::fs::metadata(&bin).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&bin, perms).unwrap();
}

type OnTurn = Arc<dyn Fn(&str, &Path, &[PathBuf], usize) + Send + Sync>;
type SessionMap = std::collections::HashMap<String, (String, PathBuf, Vec<PathBuf>)>;

#[derive(Clone)]
struct RecordingProvider {
    inner: FakeProvider,
    sessions: Arc<Mutex<SessionMap>>,
    turns: Arc<Mutex<Vec<(String, String)>>>,
    on_turn: Option<OnTurn>,
}

impl RecordingProvider {
    fn new(inner: FakeProvider) -> Self {
        Self {
            inner,
            sessions: Arc::new(Mutex::new(std::collections::HashMap::new())),
            turns: Arc::new(Mutex::new(Vec::new())),
            on_turn: None,
        }
    }

    fn with_on_turn(
        mut self,
        f: impl Fn(&str, &Path, &[PathBuf], usize) + Send + Sync + 'static,
    ) -> Self {
        self.on_turn = Some(Arc::new(f));
        self
    }

    fn prompts(&self, role: &str) -> Vec<String> {
        self.turns
            .lock()
            .unwrap()
            .iter()
            .filter(|(item, _)| item == role)
            .map(|(_, prompt)| prompt.clone())
            .collect()
    }

    fn responses(&self) -> Vec<AgentRequestResponse> {
        let ids: Vec<String> = self.sessions.lock().unwrap().keys().cloned().collect();
        let mut out = Vec::new();
        for id in ids {
            out.extend(self.inner.request_responses(&id));
        }
        out
    }
}

impl AgentProvider for RecordingProvider {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn display_name(&self) -> &str {
        self.inner.display_name()
    }
    fn models(&self) -> Vec<ProviderModel> {
        self.inner.models()
    }
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        self.inner.status()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let role = request.role.clone();
        let dir = request.working_dir.clone();
        let roots = request.writable_roots.clone();
        let sessions = Arc::clone(&self.sessions);
        let fut = self.inner.open_session(request);
        Box::pin(async move {
            let handle = fut.await?;
            sessions
                .lock()
                .unwrap()
                .insert(handle.id.clone(), (role, dir, roots));
            Ok(handle)
        })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let role = request.role.clone();
        let dir = request.working_dir.clone();
        let roots = request.writable_roots.clone();
        let sessions = Arc::clone(&self.sessions);
        let fut = self.inner.resume_session(session_id, request);
        Box::pin(async move {
            let handle = fut.await?;
            sessions
                .lock()
                .unwrap()
                .insert(handle.id.clone(), (role, dir, roots));
            Ok(handle)
        })
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let (role, dir, roots) = self
            .sessions
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned()
            .unwrap_or_else(|| ("unknown".into(), PathBuf::new(), Vec::new()));
        let count = {
            let mut log = self.turns.lock().unwrap();
            log.push((role.clone(), input.prompt.clone()));
            log.iter().filter(|(item, _)| item == &role).count()
        };
        if let Some(cb) = &self.on_turn {
            cb(&role, &dir, &roots, count);
        }
        self.inner.start_turn(session, input)
    }
    fn steer_turn(
        &self,
        session: &SessionHandle,
        message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.steer_turn(session, message)
    }
    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.interrupt_turn(session)
    }
    fn respond_to_request(
        &self,
        session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.respond_to_request(session, response)
    }
    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.close(session)
    }
}

struct RepoSpec {
    name: &'static str,
    stack: RepoStack,
    commands: RepoCommands,
    env_files: Vec<String>,
}

struct Started {
    _dir: tempfile::TempDir,
    data_dir: PathBuf,
    store: Store,
    engine: EngineHandle,
    feature_id: String,
    repos: Vec<(String, String, PathBuf)>,
}

async fn launch(
    specs: Vec<RepoSpec>,
    providers: ProviderRegistry,
    yaml: &str,
    setter_id: &str,
    runner: Arc<dyn KernStepRunner>,
    prepare: impl FnOnce(&[(String, PathBuf)]),
    configure: impl FnOnce(&mut EngineConfig),
) -> Started {
    let dir = tempfile::tempdir().unwrap();
    let mut created = Vec::new();
    let mut repositories = Vec::new();
    for spec in specs {
        let path = init_temp_repo(dir.path(), spec.name);
        created.push((spec.name.to_owned(), path.clone()));
        repositories.push(NewRepository {
            name: spec.name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            stack: spec.stack,
            package_manager: None,
            commands: spec.commands,
            port: None,
            env_files: spec.env_files,
        });
    }
    prepare(
        &created
            .iter()
            .map(|(name, path)| (name.clone(), path.clone()))
            .collect::<Vec<_>>(),
    );
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F12b".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories,
        })
        .await
        .unwrap();
    let repos = ws
        .repositories
        .iter()
        .map(|repo| {
            let path = created
                .iter()
                .find(|(name, _)| name == &repo.name)
                .unwrap()
                .1
                .clone();
            (repo.name.clone(), repo.id.clone(), path)
        })
        .collect::<Vec<_>>();
    let data_dir = dir.path().join("kern-data");
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&dir.path().join("worktrees"), &dir.path().join("gh-state")),
    );
    cfg.kern_runner = runner;
    cfg.setter_provider = Some(setter_id.to_owned());
    cfg.data_dir = data_dir.clone();
    cfg.browser_install_command = "true".to_owned();
    cfg.rustup_program = "echo fake-rustup".to_owned();
    configure(&mut cfg);
    let engine = EngineHandle::new(cfg);
    let feature = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id,
            title: "F12b".to_owned(),
            description: "Feature de prueba.".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&feature.id, Some(1))
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&feature.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;
    engine.brief_approve(&feature.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feature.id.clone(),
            yaml: Some(yaml.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feature.id).await.unwrap();
    Started {
        _dir: dir,
        data_dir,
        store,
        engine,
        feature_id: feature.id,
        repos,
    }
}

fn pass_runner() -> Arc<dyn KernStepRunner> {
    Arc::new(SeqRunner {
        findings: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    })
}

fn agent(
    id: &str,
    provider: &str,
    permissions: &str,
    deliverable: &str,
    responsibility: &str,
) -> String {
    format!(
        "  - id: {id}\n    name: {id}\n    provider: {provider}\n    permissions: {permissions}\n    responsibility: {responsibility}\n    deliverable: {deliverable}\n"
    )
}

fn dev_workflow(extra_agents: &str) -> String {
    format!(
        "name: Dev\ndescription: Feature de prueba.\nrepos: setter\nagents:\n{setter}{extra}{dev}steps:\n  - id: setter\n    agent: setter\n  - id: brief_approval\n    approval: brief\n  - id: developer\n    agent: developer\n",
        setter = agent("setter", "setter_p", "read", "brief", "Escribe el brief."),
        extra = extra_agents,
        dev = agent("developer", "dev_p", "write", "code", "Implementa el plan."),
    )
}

fn checks_step(max_cycles: u32) -> String {
    format!(
        "  - id: checks\n    kern: checks\n    on_failure:\n      go_to: developer\n      max_cycles: {max_cycles}\n"
    )
}

fn one_repo(commands: RepoCommands, env_files: Vec<String>) -> Vec<RepoSpec> {
    vec![RepoSpec {
        name: "app",
        stack: RepoStack::Rust,
        commands,
        env_files,
    }]
}

fn authenticated_fake(id: &str, turns: Vec<String>) -> FakeProvider {
    FakeProvider::from_jsonl_turns(turns).with_id(id)
}

#[tokio::test]
async fn suggest_picks_template_developers_and_rejects_a_bad_draft() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Suggest".to_owned(),
            root_path: None,
            repositories: vec![
                NewRepository {
                    name: "api".to_owned(),
                    path: dir.path().join("api").to_string_lossy().into_owned(),
                    stack: RepoStack::Rust,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
                NewRepository {
                    name: "web".to_owned(),
                    path: dir.path().join("web").to_string_lossy().into_owned(),
                    stack: RepoStack::Node,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
                NewRepository {
                    name: "worker".to_owned(),
                    path: dir.path().join("worker").to_string_lossy().into_owned(),
                    stack: RepoStack::Go,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
            ],
        })
        .await
        .unwrap();
    store
        .replace_workspace_role_settings(
            &ws.workspace.id,
            &[RoleSettingRecord {
                role_id: "developer".to_owned(),
                provider_id: "fake".to_owned(),
                model_id: Some("preferred-model".to_owned()),
                permissions: Some("write".to_owned()),
            }],
        )
        .await
        .unwrap();

    let fake = FakeProvider::from_jsonl_turns(Vec::<String>::new())
        .with_id("fake")
        .with_models(vec![
            ProviderModel {
                id: "fake-default".to_owned(),
                name: "Fake Default".to_owned(),
                is_default: true,
                efforts: Vec::new(),
            },
            ProviderModel {
                id: "preferred-model".to_owned(),
                name: "Preferred".to_owned(),
                is_default: false,
                efforts: Vec::new(),
            },
        ]);
    let offline = FakeProvider::from_jsonl_turns(Vec::<String>::new())
        .with_id("offline")
        .with_status(ProviderStatus {
            installed: true,
            version: None,
            authenticated: AuthState::Unauthenticated,
            binary_path: None,
            status_note: None,
        });
    let engine = EngineHandle::new(EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(fake.clone()), Arc::new(offline)]),
        GitConfig::new(dir.path().join("worktrees")),
    ));

    let bare = feature_with_brief(
        &store,
        &ws.workspace.id,
        &[("api", "backend del servicio")],
        "Cambia la API.",
    )
    .await;
    let solo = engine.suggest_workflow(&bare).await.unwrap();
    assert_eq!(solo.template_id, "solo-back");
    assert!(solo.yaml.contains("Solo back"), "{}", solo.yaml);
    assert!(
        solo.assignments
            .iter()
            .any(|item| item.agent_id == "backend")
    );
    assert!(solo.assignments.iter().all(|item| item.provider == "fake"));
    assert!(solo.assignments.iter().all(|item| !item.reason.is_empty()));
    assert!(!solo.yaml.contains("id: qa"));

    let full_id = feature_with_brief(
        &store,
        &ws.workspace.id,
        &[
            ("api", "backend"),
            ("web", "pantalla"),
            ("worker", "worker"),
        ],
        "Tres repos.",
    )
    .await;
    let full = engine.suggest_workflow(&full_id).await.unwrap();
    assert_eq!(full.template_id, "completo");
    assert!(full.yaml.contains("Completo"), "{}", full.yaml);
    for name in ["api", "web", "worker"] {
        assert!(
            full.yaml.contains(&format!("developer-{name}")),
            "missing developer-{name} in {}",
            full.yaml
        );
    }
    let developers: Vec<_> = full
        .assignments
        .iter()
        .filter(|item| item.agent_id.starts_with("developer"))
        .collect();
    assert_eq!(developers.len(), 3);
    assert!(
        developers
            .iter()
            .all(|item| item.model == "preferred-model")
    );
    assert!(
        developers
            .iter()
            .all(|item| item.reason.contains("preferencia"))
    );
    assert!(full.assignments.iter().any(|item| {
        item.agent_id == "setter" && item.model == "fake-default" && item.reason.contains("defecto")
    }));
    assert!(
        full.assignments
            .iter()
            .all(|item| item.provider != "offline")
    );

    let invalid = engine
        .update_workflow_draft(FeatureUpdateWorkflowDraftParams {
            feature_id: full_id.clone(),
            revision: full.revision,
            yaml: "name: [".to_owned(),
        })
        .await
        .unwrap();
    assert!(!invalid.applied);
    assert!(!invalid.issues.is_empty());
    assert_eq!(invalid.revision, full.revision);

    let stale = engine
        .update_workflow_draft(FeatureUpdateWorkflowDraftParams {
            feature_id: full_id.clone(),
            revision: full.revision + 9,
            yaml: full.yaml.clone(),
        })
        .await;
    assert!(stale.is_err());

    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: full_id.clone(),
            yaml: None,
            template_id: None,
            draft_revision: Some(full.revision),
        })
        .await
        .unwrap();
    let applied = store.get_feature_workflow(&full_id).await.unwrap().unwrap();
    fake.set_status(ProviderStatus {
        installed: true,
        version: None,
        authenticated: AuthState::Unauthenticated,
        binary_path: None,
        status_note: None,
    });
    let rejected = engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: full_id.clone(),
            yaml: None,
            template_id: None,
            draft_revision: Some(full.revision),
        })
        .await;
    assert!(rejected.is_err());
    let still = store.get_feature_workflow(&full_id).await.unwrap().unwrap();
    assert_eq!(still.yaml, applied.yaml);

    let empty = feature_row(&store, &ws.workspace.id).await;
    let missing = engine.suggest_workflow(&empty).await;
    assert!(missing.is_err());
    assert!(store.get_feature_workflow(&empty).await.unwrap().is_none());
    assert!(store.get_workflow_draft(&empty).await.unwrap().is_none());
}

async fn feature_row(store: &Store, workspace_id: &str) -> String {
    store
        .create_running_feature_at(
            workspace_id,
            "Sin brief",
            "Nada",
            "setter",
            1_700_000_000_000,
        )
        .await
        .unwrap()
        .0
        .id
}

async fn feature_with_brief(
    store: &Store,
    workspace_id: &str,
    repos: &[(&str, &str)],
    summary: &str,
) -> String {
    let id = feature_row(store, workspace_id).await;
    let brief = Brief {
        affected_repos: repos
            .iter()
            .map(|(name, reason)| BriefAffectedRepo {
                repo: (*name).to_owned(),
                reason: (*reason).to_owned(),
                changes: vec!["Cambio".to_owned()],
            })
            .collect(),
        summary: summary.to_owned(),
        use_cases: vec![BriefUseCase {
            title: "Uso".to_owned(),
            description: "Funciona".to_owned(),
            edge_case: false,
        }],
        acceptance_criteria: vec![BriefAcceptanceCriterion {
            id: "AC-1".to_owned(),
            statement: "El cambio queda cubierto.".to_owned(),
            verification: VerificationMethod::Integration,
        }],
        questions: Vec::new(),
        suggested_template: None,
        suggested_size: None,
        size_reason: None,
        scope_risks: None,
        features_plan: None,
        developer_plan: Vec::new(),
    };
    let record = store
        .create_feature_brief(&id, &serde_json::to_string(&brief).unwrap())
        .await
        .unwrap();
    store
        .approve_feature_brief(&id, record.version)
        .await
        .unwrap();
    id
}

#[test]
fn builtin_templates_keep_qa_off_and_an_explicit_step_validates() {
    for id in [
        "completo",
        "solo-back",
        "solo-front",
        "hotfix",
        "investigar",
    ] {
        let template = find_builtin_template(id).unwrap();
        assert!(!template.yaml.contains("\n  - id: qa\n"), "{id}");
        assert!(!template.yaml.contains("agent: qa"), "{id}");
        parse_and_validate_workflow(&template.yaml, None).unwrap();
    }
    let with_qa = "\
name: Con QA
description: QA explícito después del Developer y antes de los checks.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: fake
    permissions: write
    responsibility: Implementa.
    deliverable: code
  - id: qa
    name: QA
    provider: fake
    permissions: write
    responsibility: Tests de navegador.
    deliverable: tests
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: qa
    agent: qa
  - id: checks
    kern: checks
    on_failure:
      go_to: developer
      max_cycles: 1
";
    parse_and_validate_workflow(with_qa, None).unwrap();
    let code = engine::workflow_model::Deliverable::Code;
    let plan = engine::workflow_model::Deliverable::Plan;
    let tests = engine::workflow_model::Deliverable::Tests;
    assert!(builtin_prompt_for("developer-api", code).contains("Kern's Developer"));
    assert!(builtin_prompt_for("architect-generated", plan).contains("Kern's Architect"));
    assert!(builtin_prompt_for("qa-generated", tests).contains("Kern's QA"));
}

#[tokio::test]
async fn delegated_command_redacts_output_and_printenv_still_asks() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![format!(
            "{}\n{}\n{}\n{}\n{}",
            request(
                "q1",
                AgentRequestKind::Question,
                "¿El alcance incluye el worker?",
                json!({})
            ),
            kern_command(
                "uncertain-1",
                "implement",
                "touch kern-uncertain-marker",
                &[],
                false
            ),
            kern_command(
                "env-1",
                "implement",
                "printf '%s' \"$DATABASE_URL\"",
                &["DATABASE_URL"],
                false
            ),
            kern_command("leak-1", "implement", "printenv", &[], false),
            done("listo", None)
        )],
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(
            &[("app", "backend")],
            "Feature passes `stub-test`",
        )],
    );
    let yaml = format!("{}{}", dev_workflow(""), checks_step(1));
    let started = launch(
        one_repo(RepoCommands::default(), vec![".env".to_owned()]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &yaml,
        "setter_p",
        pass_runner(),
        |repos| {
            std::fs::write(
                repos[0].1.join(".env"),
                format!("DATABASE_URL=postgres://user:{SECRET}@db.example.test:5432/app\n"),
            )
            .unwrap();
        },
        |_| {},
    )
    .await;

    let question = wait_task(&started.store, &started.feature_id, "developer").await;
    assert_eq!(question.kind, HumanTaskKind::Question);
    let repo_id = started.repos[0].1.clone();
    started
        .store
        .upsert_delegated_command(&DelegatedCommandRecord {
            id: "uncertain-row".to_owned(),
            feature_id: started.feature_id.clone(),
            request_id: "uncertain-1".to_owned(),
            repo_id: repo_id.clone(),
            step_id: "developer".to_owned(),
            cycle: 1,
            purpose: "implement".to_owned(),
            command: "touch kern-uncertain-marker".to_owned(),
            variable_names_json: "[]".to_owned(),
            criteria_json: r#"["AC-1"]"#.to_owned(),
            status: "running".to_owned(),
            decision: None,
            exit_code: None,
            output_text: None,
            logical_key: None,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            finished_at: None,
        })
        .await
        .unwrap();
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &question.id,
        None,
        Some("Sí, incluye el worker."),
    )
    .await;

    let permission = wait_inbox_title(&started.store, &started.feature_id, "printf").await;
    assert_eq!(permission.kind, HumanTaskKind::Permission);
    assert!(permission.instructions_md.contains("db.example.test"));
    assert!(permission.instructions_md.contains("DATABASE_URL"));
    assert!(!permission.instructions_md.contains(SECRET));
    assert!(!permission.instructions_md.contains("postgres://"));
    let worktrees = started
        .store
        .list_feature_worktrees(&started.feature_id)
        .await
        .unwrap();
    let worktree = PathBuf::from(&worktrees[0].path);
    assert!(!worktree.join("kern-uncertain-marker").exists());
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &permission.id,
        Some("approve_once"),
        None,
    )
    .await;

    let leak = wait_inbox_title(&started.store, &started.feature_id, "printenv").await;
    assert_eq!(leak.kind, HumanTaskKind::Permission);
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &leak.id,
        Some("deny"),
        None,
    )
    .await;

    wait_until(Duration::from_secs(8), || async {
        started
            .store
            .get_delegated_command(&started.feature_id, "leak-1")
            .await
            .unwrap()
            .is_some_and(|row| row.status == "denied")
    })
    .await;
    let uncertain = started
        .store
        .get_delegated_command(&started.feature_id, "uncertain-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(uncertain.status, "running");
    assert!(!worktree.join("kern-uncertain-marker").exists());
    let executed = started
        .store
        .get_delegated_command(&started.feature_id, "env-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(executed.status, "executed");
    let output = executed.output_text.unwrap_or_default();
    assert!(output.contains(REDACTED), "{output}");
    assert!(!output.contains(SECRET), "{output}");
    let texts: String = dev
        .responses()
        .into_iter()
        .filter_map(|response| response.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(texts.contains("incierto"), "{texts}");
    assert!(texts.contains(REDACTED), "{texts}");
    assert!(!texts.contains(SECRET), "{texts}");
}

#[tokio::test]
async fn reused_request_id_with_changed_variables_requires_a_new_decision() {
    let request = |variable: &str| {
        kern_command(
            "reuse",
            "implement",
            "printf permission-test",
            &[variable],
            false,
        )
    };
    let dev = authenticated_fake(
        "dev_p",
        vec![
            format!(
                "{}\n{}\n{}",
                request("FIRST"),
                request("SECOND"),
                done("listo", None)
            ),
            done("listo", None),
        ],
    );
    let setter = authenticated_fake("setter_p", vec![brief_turn(&[("app", "backend")], "Ok")]);
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &dev_workflow(""),
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    let first = wait_inbox_title(&started.store, &started.feature_id, "permission-test").await;
    assert!(first.instructions_md.contains("FIRST"));
    let row = started
        .store
        .get_delegated_command(&started.feature_id, "reuse")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "pending");
    assert_eq!(row.variable_names_json, r#"["FIRST"]"#);
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &first.id,
        Some("deny"),
        None,
    )
    .await;

    let second = wait_inbox_title(&started.store, &started.feature_id, "permission-test").await;
    assert_ne!(first.id, second.id);
    assert!(second.instructions_md.contains("SECOND"));
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &second.id,
        Some("deny"),
        None,
    )
    .await;
}

#[tokio::test]
async fn sandbox_rerun_has_no_task_and_env_test_stays_manual() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![format!(
            "{}\n{}\n{}",
            kern_command("sandbox-1", "sandbox", "printf sandbox-ok", &[], true),
            kern_command("verify-1", "verify", "cargo test", &["DATABASE_URL"], false),
            done(
                "sigo",
                Some(json!({
                    "manualChecks": [{
                        "criterionId": "AC-1",
                        "steps": ["llamá al endpoint"],
                        "expected": "200",
                        "reason": "necesita el .env real"
                    }]
                }))
            )
        )],
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![manual_brief_turn(
            &[("app", "backend")],
            "Pasa `cargo test`",
        )],
    );
    let yaml = format!("{}{}", dev_workflow(""), checks_step(2));
    let started = launch(
        one_repo(RepoCommands::default(), vec![".env".to_owned()]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &yaml,
        "setter_p",
        pass_runner(),
        |repos| {
            std::fs::write(
                repos[0].1.join(".env"),
                format!("DATABASE_URL=postgres://user:{SECRET}@db.example.test:5432/app\n"),
            )
            .unwrap();
        },
        |_| {},
    )
    .await;

    wait_until(Duration::from_secs(8), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;
    let sandbox = started
        .store
        .get_delegated_command(&started.feature_id, "sandbox-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sandbox.status, "executed");
    assert_eq!(sandbox.decision.as_deref(), Some("sandbox"));
    assert!(
        sandbox
            .output_text
            .unwrap_or_default()
            .contains("sandbox-ok")
    );
    let verify = started
        .store
        .get_delegated_command(&started.feature_id, "verify-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(verify.status, "deferred");
    let inbox = started
        .store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(started.feature_id.clone()),
        })
        .await
        .unwrap();
    assert!(
        inbox
            .iter()
            .all(|task| task.kind != HumanTaskKind::Permission)
    );
    let manuals = pending_manual_checks(&started.store, &started.feature_id)
        .await
        .unwrap();
    assert!(manuals.iter().any(|item| item.criterion_id == "AC-1"));
}

#[tokio::test]
async fn check_failure_returns_to_the_repo_that_failed_with_the_full_list() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![done("uno", None), done("dos", None), done("tres", None)],
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(
            &[("api", "backend"), ("web", "pantalla")],
            "Feature passes `stub-test`",
        )],
    );
    let yaml = format!("{}{}", dev_workflow(""), checks_step(2));
    let api_commands = RepoCommands {
        lint: Some("echo api-lint".to_owned()),
        test: Some("echo api-test".to_owned()),
        ..RepoCommands::default()
    };
    let web_commands = RepoCommands {
        lint: Some("echo web-lint".to_owned()),
        typecheck: Some("echo web-types".to_owned()),
        build: Some("echo web-build".to_owned()),
        ..RepoCommands::default()
    };
    let runner = Arc::new(SeqRunner {
        findings: Mutex::new(vec![Some("web|lint|web broke".to_owned())]),
        calls: AtomicUsize::new(0),
    });
    let started = launch(
        vec![
            RepoSpec {
                name: "api",
                stack: RepoStack::Rust,
                commands: api_commands,
                env_files: vec![],
            },
            RepoSpec {
                name: "web",
                stack: RepoStack::Node,
                commands: web_commands,
                env_files: vec![],
            },
        ],
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &yaml,
        "setter_p",
        runner,
        |_| {},
        |cfg| {
            cfg.kern_runner = Arc::new(RecordTestsRunner {
                inner: Arc::clone(&cfg.kern_runner),
                store: cfg.store.clone(),
            });
        },
    )
    .await;
    wait_until(Duration::from_secs(8), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;
    let prompts = dev.prompts("developer");
    assert!(prompts.len() >= 3, "{prompts:?}");
    let repair = prompts.last().unwrap();
    assert!(repair.contains("Name: web"), "{repair}");
    assert!(repair.contains("web broke"), "{repair}");
    assert!(repair.contains("echo web-lint"), "{repair}");
    assert!(repair.contains("echo web-types"), "{repair}");
    assert!(repair.contains("echo web-build"), "{repair}");
    assert!(!repair.contains("echo api-lint"), "{repair}");
}

#[tokio::test]
async fn missing_evidence_returns_to_the_developer_and_does_not_enable_qa() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![done("primero", None), done("segundo", None)],
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(&[("app", "backend")], "Pasa `cargo test`")],
    );
    let yaml = format!(
        "{}{}  - id: delivery_approval\n    approval: delivery\n",
        dev_workflow(""),
        checks_step(2)
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    wait_until(Duration::from_secs(8), || async {
        dev.prompts("developer").len() >= 2
    })
    .await;
    let repair = dev.prompts("developer").last().cloned().unwrap();
    assert!(repair.contains("Falta evidencia"), "{repair}");
    assert!(repair.contains("cargo test"), "{repair}");
    assert!(dev.prompts("qa").is_empty());
    let inbox = started
        .store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(started.feature_id.clone()),
        })
        .await
        .unwrap();
    assert!(
        inbox
            .iter()
            .all(|task| task.kind != HumanTaskKind::DeliveryApproval)
    );
}

#[tokio::test]
async fn distinct_failures_repair_until_the_cap_and_resume_renews_only_when_asked() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        (0..6).map(|n| done(&format!("turno {n}"), None)).collect(),
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(
            &[("app", "backend")],
            "Feature passes `stub-test`",
        )],
    );
    let commands = RepoCommands {
        lint: Some("echo lint-cmd".to_owned()),
        typecheck: Some("echo type-cmd".to_owned()),
        test: Some("echo test-cmd".to_owned()),
        build: Some("echo build-cmd".to_owned()),
        ..RepoCommands::default()
    };
    let runner = Arc::new(SeqRunner {
        findings: Mutex::new(vec![
            Some("app|lint|missing semicolon".to_owned()),
            Some("app|typecheck|wrong type".to_owned()),
            Some("app|build|link error".to_owned()),
            Some("app|docs|missing page".to_owned()),
        ]),
        calls: AtomicUsize::new(0),
    });
    let yaml = format!("{}{}", dev_workflow(""), checks_step(1));
    let started = launch(
        one_repo(commands, vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &yaml,
        "setter_p",
        runner,
        |_| {},
        |cfg| {
            cfg.kern_runner = Arc::new(RecordTestsRunner {
                inner: Arc::clone(&cfg.kern_runner),
                store: cfg.store.clone(),
            });
        },
    )
    .await;
    wait_until(Duration::from_secs(8), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Blocked
    })
    .await;
    assert_eq!(dev.prompts("developer").len(), 4);
    let budget = started
        .store
        .get_step_budget(&started.feature_id, "checks")
        .await
        .unwrap()
        .unwrap();
    assert!(budget.blocked);
    assert_eq!(budget.cause.as_deref(), Some("cycle_cap"));
    let cycles_before = started
        .store
        .get_step_cycles(&started.feature_id)
        .await
        .unwrap();
    let fresh = EngineHandle::new(EngineConfig::new(
        started.store.clone(),
        ProviderRegistry::new(vec![]),
        GitConfig::new(started.data_dir.join("unused")),
    ));
    fresh.resume_all_on_startup().await.unwrap();
    assert_eq!(
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status,
        FeatureStatus::Blocked
    );
    assert_eq!(
        started
            .store
            .get_step_cycles(&started.feature_id)
            .await
            .unwrap(),
        cycles_before
    );
    started
        .engine
        .resume_feature(&started.feature_id)
        .await
        .unwrap();
    wait_until(Duration::from_secs(8), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;
    let prompts = dev.prompts("developer");
    assert!(prompts.len() >= 5, "{prompts:?}");
    let resumed = &prompts[4];
    assert!(resumed.contains("missing page"), "{resumed}");
    assert!(resumed.contains("echo lint-cmd"), "{resumed}");
    assert!(resumed.contains("echo type-cmd"), "{resumed}");
    assert!(resumed.contains("echo test-cmd"), "{resumed}");
    assert!(resumed.contains("echo build-cmd"), "{resumed}");
    let cycles_after = started
        .store
        .get_step_cycles(&started.feature_id)
        .await
        .unwrap();
    assert!(
        cycles_after.get("checks").copied().unwrap_or(0)
            > cycles_before.get("checks").copied().unwrap_or(0)
    );
}

#[tokio::test]
async fn local_setup_installs_chromium_external_setup_waits_and_outside_write_asks() {
    let browser = boot_plan(json!({
        "repos": [{"repo": "app", "steps": ["implementar"], "likelyFiles": ["src/lib.rs"], "risks": ["bajo"]}],
        "localSetup": [{"action": "browser.install", "target": "chromium", "consumerStep": "developer"}]
    }))
    .await;
    wait_until(Duration::from_secs(8), || async {
        browser
            .data_dir
            .join("browsers")
            .join("chromium.ok")
            .is_file()
    })
    .await;
    let events = browser
        .store
        .list_feature_events(&browser.feature_id)
        .await
        .unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "setup" && event.payload_json.contains("Instalando Chromium")
    }));
    let inbox = browser
        .store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(browser.feature_id.clone()),
        })
        .await
        .unwrap();
    assert!(
        inbox
            .iter()
            .all(|task| task.kind != HumanTaskKind::Permission)
    );

    let external = boot_plan(json!({
        "repos": [{"repo": "app", "steps": ["implementar"]}],
        "externalSetup": [{"requirement": "Cuenta de terceros", "verify": "Iniciá sesión y confirmá el acceso"}]
    }))
    .await;
    let task = wait_task(&external.store, &external.feature_id, "developer").await;
    assert_eq!(task.kind, HumanTaskKind::MissingSetup);
    assert!(
        task.instructions_md
            .contains("Iniciá sesión y confirmá el acceso")
    );

    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("written-outside");
    let command = format!("touch {}", target.display());
    let gated = boot_plan(json!({
        "repos": [{"repo": "app", "steps": ["implementar"]}],
        "localSetup": [{
            "action": "command",
            "target": "outside",
            "consumerStep": "developer",
            "command": command
        }]
    }))
    .await;
    let permission = wait_inbox_title(&gated.store, &gated.feature_id, "alcance").await;
    assert_eq!(permission.kind, HumanTaskKind::Permission);
    assert!(!target.exists());
    answer(
        &gated.store,
        &gated.engine,
        &gated.feature_id,
        &permission.id,
        Some("deny"),
        None,
    )
    .await;
    wait_until(Duration::from_secs(5), || async {
        gated
            .engine
            .get_feature(&gated.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Blocked
    })
    .await;
    assert!(!target.exists());

    let failed = boot_plan(json!({
        "repos": [{"repo": "app", "steps": ["implementar"]}],
        "localSetup": [{
            "action": "command",
            "target": "broken",
            "consumerStep": "developer",
            "command": "echo boom-setup && exit 1"
        }]
    }))
    .await;
    wait_until(Duration::from_secs(8), || async {
        failed
            .engine
            .get_feature(&failed.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Blocked
    })
    .await;
    let events = failed
        .store
        .list_feature_events(&failed.feature_id)
        .await
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| { event.kind == "setup" && event.payload_json.contains("boom-setup") })
    );
}

async fn boot_plan(plan: Value) -> Started {
    let started = plan_awaiting_approval(plan).await;
    approve_plan(&started).await;
    started
}

async fn approve_plan(started: &Started) {
    let plan_task = wait_task(&started.store, &started.feature_id, "plan_approval").await;
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &plan_task.id,
        Some("approve"),
        None,
    )
    .await;
}

async fn plan_awaiting_approval(plan: Value) -> Started {
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(
            &[("app", "backend")],
            "Feature passes `stub-test`",
        )],
    );
    let architect = authenticated_fake("arch_p", vec![done(&plan.to_string(), Some(plan))]);
    let dev = authenticated_fake("dev_p", vec![done("hecho", None)]);
    let yaml = format!(
        "name: Plan\ndescription: Plan de prueba.\nrepos: setter\nagents:\n{}{}{}steps:\n  - id: setter\n    agent: setter\n  - id: brief_approval\n    approval: brief\n  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n  - id: developer\n    agent: developer\n{}",
        agent("setter", "setter_p", "read", "brief", "Brief."),
        agent("architect", "arch_p", "read", "plan", "Plan."),
        agent("developer", "dev_p", "write", "code", "Implementa."),
        checks_step(1)
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(architect), Arc::new(dev)]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    wait_task(&started.store, &started.feature_id, "plan_approval").await;
    started
}

#[tokio::test]
async fn an_interrupted_setup_command_is_not_repeated_without_a_new_decision() {
    use sha2::{Digest, Sha256};

    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("ran-again");
    let setup = json!({
        "action": "command",
        "target": "tool",
        "consumerStep": "developer",
        "repo": "app",
        "command": format!("touch {}", target.display())
    });
    let started = plan_awaiting_approval(json!({
        "repos": [{"repo": "app", "steps": ["implementar"]}],
        "localSetup": [setup.clone()]
    }))
    .await;
    // What `kernd` leaves behind when it dies while the command runs.
    let parsed: engine::plan_schema::LocalSetup = serde_json::from_value(setup).unwrap();
    let key = format!(
        "local-v2:{}",
        hex::encode(Sha256::digest(serde_json::to_vec(&parsed).unwrap()))
    );
    started
        .store
        .save_setup_run(&store::SetupRunRecord {
            feature_id: started.feature_id.clone(),
            setup_key: key,
            consumer_step: "developer".to_owned(),
            status: "running".to_owned(),
            log_text: Some("1".to_owned()),
            finished_at: None,
        })
        .await
        .unwrap();
    approve_plan(&started).await;

    let permission = wait_inbox_title(&started.store, &started.feature_id, "interrumpi").await;
    assert_eq!(permission.kind, HumanTaskKind::Permission);
    assert!(!target.exists());
}

#[tokio::test]
async fn an_architect_without_a_plan_for_its_repo_does_not_finish_the_step() {
    for answer_text in [
        "Todavía no tengo un plan.",
        r#"{"repos":[{"repo":"otro","steps":["x"]}]}"#,
        r#"{"repos":[{"repo":"app"}],"localSetup":[{"action":"browser.install","target":"chromium","consumerStep":"developer"}]}"#,
    ] {
        let setter = authenticated_fake(
            "setter_p",
            vec![brief_turn(&[("app", "backend")], "Pasa `cargo test`")],
        );
        let architect = RecordingProvider::new(authenticated_fake(
            "arch_p",
            vec![done(answer_text, None), done(answer_text, None)],
        ));
        let yaml = format!(
            "name: Plan\ndescription: Plan de prueba.\nrepos: setter\nagents:\n{}{}steps:\n  - id: setter\n    agent: setter\n  - id: brief_approval\n    approval: brief\n  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n",
            agent("setter", "setter_p", "read", "brief", "Brief."),
            agent("architect", "arch_p", "read", "plan", "Plan."),
        );
        let started = launch(
            one_repo(RepoCommands::default(), vec![]),
            ProviderRegistry::new(vec![Arc::new(setter), Arc::new(architect.clone())]),
            &yaml,
            "setter_p",
            pass_runner(),
            |_| {},
            |_| {},
        )
        .await;
        wait_until(Duration::from_secs(8), || async {
            started
                .engine
                .get_feature(&started.feature_id)
                .await
                .unwrap()
                .status
                == FeatureStatus::Blocked
        })
        .await;
        // It was asked to correct the answer once.
        let prompts = architect.prompts("architect");
        assert_eq!(prompts.len(), 2);
        assert!(prompts[0].contains("- `plan_approval`"), "{}", prompts[0]);
        assert!(
            started
                .store
                .find_pending_task(&started.feature_id, "plan_approval")
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn an_unjustified_manual_report_does_not_open_the_evidence_gate() {
    let dev = authenticated_fake(
        "dev_p",
        vec![done(
            "sigo",
            Some(json!({
                "manualChecks": [
                    {"criterionId": "AC-1", "steps": ["a mano"], "expected": "ok", "reason": "sin test"},
                    {"criterionId": "AC-9", "steps": ["inventado"], "expected": "ok", "reason": "x"}
                ]
            })),
        )],
    );
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(&[("app", "backend")], "El endpoint responde")],
    );
    let yaml = format!(
        "{}{}  - id: delivery_approval\n    approval: delivery\n",
        dev_workflow(""),
        checks_step(1)
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    wait_until(Duration::from_secs(8), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Blocked
    })
    .await;
    assert!(
        started
            .store
            .find_pending_task(&started.feature_id, "delivery_approval")
            .await
            .unwrap()
            .is_none()
    );
    let pending = pending_manual_checks(&started.store, &started.feature_id)
        .await
        .unwrap();
    assert!(pending.iter().all(|item| item.criterion_id == "AC-1"));
}

#[tokio::test]
async fn dependencies_are_installed_once_before_the_developer_starts() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&seen);
    let dev = RecordingProvider::new(authenticated_fake("dev_p", vec![done("hecho", None)]))
        .with_on_turn(move |role, dir, _, _| {
            if role == "developer" {
                observed
                    .lock()
                    .unwrap()
                    .push(std::fs::read_to_string(dir.join("installed.log")).unwrap_or_default());
            }
        });
    let setter = authenticated_fake(
        "setter_p",
        vec![manual_brief_turn(&[("app", "backend")], "Pasa `stub-test`")],
    );
    let yaml = format!("{}{}", dev_workflow(""), checks_step(1));
    let commands = RepoCommands {
        install: Some("echo installed >> installed.log".to_owned()),
        ..RepoCommands::default()
    };
    let started = launch(
        one_repo(commands, vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    wait_until(Duration::from_secs(8), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;
    assert_eq!(*seen.lock().unwrap(), vec!["installed\n".to_owned()]);
    let worktrees = started
        .store
        .list_feature_worktrees(&started.feature_id)
        .await
        .unwrap();
    let log = Path::new(&worktrees[0].path).join("installed.log");
    assert_eq!(std::fs::read_to_string(log).unwrap(), "installed\n");
    let events = started
        .store
        .list_feature_events(&started.feature_id)
        .await
        .unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "setup" && event.payload_json.contains("Instalando dependencias")
    }));
}

#[tokio::test]
async fn the_e2e_command_configured_for_the_repository_runs() {
    let dev = authenticated_fake("dev_p", vec![done("hecho", None)]);
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(&[("app", "backend")], "Pasa `echo e2e --ran`")],
    );
    let yaml = format!(
        "{}  - id: functional_tests\n    kern: functional_tests\n    on_failure:\n      go_to: developer\n      max_cycles: 1\n",
        dev_workflow("")
    );
    let commands = RepoCommands {
        e2e: Some("echo e2e --ran".to_owned()),
        ..RepoCommands::default()
    };
    let started = launch(
        one_repo(commands, vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |cfg| {
            cfg.kern_runner = ProductionKernStepRunner::new(
                cfg.store.clone(),
                cfg.data_dir.clone(),
                cfg.redactor.clone(),
            );
        },
    )
    .await;
    wait_until(Duration::from_secs(10), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;
    let results = started
        .store
        .list_feature_verification_results(&started.feature_id)
        .await
        .unwrap();
    assert!(results.iter().any(|result| {
        result.command.as_deref() == Some("echo e2e --ran") && result.status == "passed"
    }));
}

#[tokio::test]
async fn qa_reverts_product_edits_and_keeps_tagged_tests_as_evidence() {
    let dev = RecordingProvider::new(authenticated_fake("dev_p", vec![done("dev", None)]))
        .with_on_turn(|role, dir, _, _| {
            if role == "developer" {
                std::fs::write(dir.join("feature.rs"), "pub fn feature() {}\n").unwrap();
            }
        });
    let qa = RecordingProvider::new(authenticated_fake("qa_p", vec![done("qa", None)]))
        .with_on_turn(|role, dir, roots, _| {
            if role == "qa" {
                std::fs::write(dir.join("src-evil.rs"), "qa\n").unwrap();
                if let Some(private_dir) = roots.iter().find(|root| {
                    root.components()
                        .any(|component| component.as_os_str() == "qa")
                }) {
                    std::fs::create_dir_all(private_dir).unwrap();
                    std::fs::write(
                        private_dir.join("home.spec.ts"),
                        "test('@AC-1', () => {})\n",
                    )
                    .unwrap();
                }
            }
        });
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(&[("app", "pantalla")], "La pantalla carga")],
    );
    let yaml = format!(
        "name: QA\ndescription: QA explícito.\nrepos: setter\nagents:\n{}{}{}steps:\n  - id: setter\n    agent: setter\n  - id: brief_approval\n    approval: brief\n  - id: developer\n    agent: developer\n  - id: qa\n    agent: qa\n{}  - id: delivery_approval\n    approval: delivery\n",
        agent("setter", "setter_p", "read", "brief", "Brief."),
        agent("developer", "dev_p", "write", "code", "Implementa."),
        agent("qa", "qa_p", "write", "tests", "Tests."),
        checks_step(1)
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(dev.clone()),
            Arc::new(qa.clone()),
        ]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |cfg| {
            install_fake_playwright(
                &cfg.data_dir,
                r#"{"suites":[{"title":"home.spec.ts","specs":[{"title":"loads @AC-1","tags":["AC-1"],"tests":[{"results":[{"status":"passed","duration":10}]}]}]}]}"#,
            );
        },
    )
    .await;
    let delivery = wait_task(&started.store, &started.feature_id, "delivery_approval").await;
    assert_eq!(delivery.kind, HumanTaskKind::DeliveryApproval);
    assert!(qa.prompts("qa").len() == 1);
    let private_dir = engine::qa_session::private_tests_dir(
        &started.data_dir,
        &started.feature_id,
        &started.repos[0].1,
    );
    assert!(qa.prompts("qa")[0].contains(&private_dir.display().to_string()));
    // QA needs the browser even when no Architect planned it.
    assert!(started.data_dir.join("browsers/chromium.ok").is_file());
    let worktrees = started
        .store
        .list_feature_worktrees(&started.feature_id)
        .await
        .unwrap();
    let worktree = PathBuf::from(&worktrees[0].path);
    assert!(worktree.join("feature.rs").is_file());
    assert!(!worktree.join("src-evil.rs").exists());
    let evidence = started
        .store
        .list_criterion_evidence(&started.feature_id)
        .await
        .unwrap();
    assert!(
        evidence
            .iter()
            .any(|row| row.criterion_id == "AC-1" && row.status == "PASSED")
    );
}

#[tokio::test]
async fn manual_checks_reach_the_post_pr_checklist_without_a_permission_task() {
    let dev = RecordingProvider::new(authenticated_fake(
        "claude",
        vec![
            format!(
                "{}\n{}",
                kern_command(
                    "verify-env",
                    "verify",
                    "cargo test",
                    &["DATABASE_URL"],
                    false
                ),
                done(
                    "sigo",
                    Some(json!({
                        "manualChecks": [{
                            "criterionId": "AC-1",
                            "steps": ["llamá al endpoint de salud"],
                            "expected": "responde 200",
                            "reason": "necesita el .env real"
                        }]
                    }))
                )
            ),
            done("review", Some(json!({"findings": []}))),
        ],
    ))
    .with_on_turn(|role, dir, _, _| {
        if role == "backend" {
            std::fs::write(dir.join("feature.rs"), "pub fn feature() {}\n").unwrap();
        }
    });
    dev.inner.share_turns_across_sessions();
    let setter = authenticated_fake(
        "setter_p",
        vec![manual_brief_turn(
            &[("app", "backend")],
            "El endpoint de salud responde contra la base real",
        )],
    );
    let template = find_builtin_template("solo-back").unwrap();
    let started = launch(
        one_repo(RepoCommands::default(), vec![".env".to_owned()]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &template.yaml,
        "setter_p",
        pass_runner(),
        |repos| {
            std::fs::write(
                repos[0].1.join(".env"),
                format!("DATABASE_URL=postgres://user:{SECRET}@db.example.test:5432/app\n"),
            )
            .unwrap();
        },
        |_| {},
    )
    .await;
    let delivery = wait_task(&started.store, &started.feature_id, "delivery_approval").await;
    let permissions = started
        .store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(started.feature_id.clone()),
        })
        .await
        .unwrap();
    assert!(
        permissions
            .iter()
            .all(|task| task.kind != HumanTaskKind::Permission)
    );
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &delivery.id,
        Some("approve"),
        None,
    )
    .await;
    let manual = wait_task(&started.store, &started.feature_id, "manual_verification").await;
    assert_eq!(manual.kind, HumanTaskKind::ManualVerification);
    assert!(
        manual.instructions_md.contains("AC-1"),
        "{}",
        manual.instructions_md
    );
    assert!(
        manual.instructions_md.contains("Pasos:"),
        "{}",
        manual.instructions_md
    );
    assert!(
        manual.instructions_md.contains("Resultado esperado:"),
        "{}",
        manual.instructions_md
    );
    assert!(
        manual.instructions_md.contains("necesita el .env real")
            || manual.instructions_md.contains("entorno real"),
        "{}",
        manual.instructions_md
    );
    assert!(!manual.instructions_md.contains(SECRET));
}

#[tokio::test]
async fn service_permission_shows_only_the_host_and_an_occupied_port_stays_up() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("app");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        repo.join(".env"),
        format!("DATABASE_URL=postgres://user:{SECRET}@db.example.test:5432/app\n"),
    )
    .unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Services".to_owned(),
            root_path: None,
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![".env".to_owned()],
            }],
        })
        .await
        .unwrap();
    let feature_id = feature_row(&store, &ws.workspace.id).await;
    let repo_id = ws.repositories[0].id.clone();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let started = dir.path().join("started");
    let plan = json!({
        "repos": [{
            "repo": "app",
            "steps": ["levantar"],
            "services": [{
                "id": "web",
                "start": format!("touch {}", started.display()),
                "port": port,
                "healthPath": "/health",
                "e2e": "printf ran"
            }]
        }]
    });
    store
        .save_feature_plan(&FeaturePlanRecord {
            feature_id: feature_id.clone(),
            step_id: "functional_tests".to_owned(),
            cycle: 1,
            plan_json: plan.to_string(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        })
        .await
        .unwrap();
    let runner = ProductionKernStepRunner::new(
        store.clone(),
        dir.path().join("data"),
        kern_core::Redactor::new(),
    );
    let ctx = KernStepContext {
        feature_id: feature_id.clone(),
        step_id: "functional_tests".to_owned(),
        cycle: 1,
        repos: vec![engine::KernStepRepo {
            repo_id: repo_id.clone(),
            repo_name: "app".to_owned(),
            worktree_path: repo.clone(),
            branch: "main".to_owned(),
            base_branch: "main".to_owned(),
        }],
        ..KernStepContext::default()
    };
    let first = runner.run(ctx.clone(), KernStepKind::FunctionalTests).await;
    match first {
        StepResult::NeedsServicePermission { host } => {
            assert_eq!(host, "db.example.test");
            assert!(!host.contains(SECRET));
        }
        other => panic!("expected a service permission, got {other:?}"),
    }
    assert!(!started.exists());
    store
        .save_service_permission(&ServicePermissionRecord {
            feature_id: feature_id.clone(),
            status: "denied".to_owned(),
            host: Some("db.example.test".to_owned()),
            decided_at: "2026-01-01T00:00:00Z".to_owned(),
        })
        .await
        .unwrap();
    let denied = runner.run(ctx.clone(), KernStepKind::FunctionalTests).await;
    assert!(matches!(denied, StepResult::Blocked { .. }), "{denied:?}");
    assert!(!started.exists());
    store
        .save_service_permission(&ServicePermissionRecord {
            feature_id: feature_id.clone(),
            status: "approved".to_owned(),
            host: Some("db.example.test".to_owned()),
            decided_at: "2026-01-01T00:00:01Z".to_owned(),
        })
        .await
        .unwrap();
    let occupied = runner.run(ctx, KernStepKind::FunctionalTests).await;
    match occupied {
        // Nothing the Developer can fix: it goes to the user with the port number.
        StepResult::Blocked { reason } => {
            assert!(reason.contains("ocupado"), "{reason}");
            assert!(reason.contains(&port.to_string()), "{reason}");
        }
        other => panic!("expected an occupied port, got {other:?}"),
    }
    assert!(!started.exists());
    assert!(
        std::net::TcpStream::connect_timeout(
            &listener.local_addr().unwrap(),
            Duration::from_millis(500)
        )
        .is_ok()
    );
    drop(listener);
}

#[tokio::test]
async fn test_user_file_is_private_and_responses_only_return_names() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Users".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap();
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![]),
        GitConfig::new(dir.path().join("worktrees")),
    );
    cfg.data_dir = dir.path().join("data");
    let engine = EngineHandle::new(cfg);
    let names = engine
        .set_test_users(
            &ws.workspace.id,
            &[("TEST_USER".to_owned(), format!("user-{SECRET}"))],
        )
        .await
        .unwrap();
    assert_eq!(names, vec!["TEST_USER".to_owned()]);
    assert!(!names.iter().any(|name| name.contains(SECRET)));
    let listed = engine.list_test_user_names(&ws.workspace.id).await.unwrap();
    assert_eq!(listed, vec!["TEST_USER".to_owned()]);
    let path = dir
        .path()
        .join("data")
        .join(format!("{}.test.env", ws.workspace.id));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
    let body = std::fs::read_to_string(&path).unwrap();
    assert!(body.contains(SECRET));
    let dump = Command::new("sqlite3")
        .arg(dir.path().join("kern.db"))
        .arg("SELECT workspace_id, name FROM workspace_test_users;")
        .output()
        .unwrap();
    let dump = String::from_utf8_lossy(&dump.stdout);
    assert!(dump.contains("TEST_USER"), "{dump}");
    assert!(!dump.contains(SECRET), "{dump}");
    let left = engine
        .remove_test_user_names(&ws.workspace.id, &["TEST_USER".to_owned()])
        .await
        .unwrap();
    assert!(left.is_empty());
}

#[tokio::test]
async fn non_developer_agents_cannot_run_delegated_commands_or_sandbox_retries() {
    let probe = tempfile::tempdir().unwrap();
    let m1 = probe.path().join("arch-req");
    let m2 = probe.path().join("arch-eperm");
    let m3 = probe.path().join("arch-structured");

    let architect_turn = format!(
        "{}\n{}\n{}\n{}",
        kern_command(
            "arch-cmd-1",
            "sandbox",
            &format!("touch {}", m1.display()),
            &[],
            true
        ),
        event_line(&AgentEvent::ToolStarted {
            call_id: "call-eperm".to_owned(),
            name: "shell".to_owned(),
            input: json!({ "command": format!("touch {}", m2.display()) }),
        }),
        event_line(&AgentEvent::ToolFinished {
            call_id: "call-eperm".to_owned(),
            name: "shell".to_owned(),
            output: json!("Operation not permitted (EPERM)"),
            is_error: true,
        }),
        done(
            "plan",
            Some(json!({
                "repos": [{"repo": "app", "steps": ["implementar"]}],
                "requests": [{
                    "requestId": "arch-cmd-3",
                    "purpose": "sandbox",
                    "command": format!("touch {}", m3.display()),
                    "variables": [],
                    "sandboxBlocked": true
                }]
            }))
        )
    );
    let setter = authenticated_fake("setter_p", vec![brief_turn(&[("app", "backend")], "Ok")]);
    let architect = RecordingProvider::new(authenticated_fake("arch_p", vec![architect_turn]));
    let dev = authenticated_fake("dev_p", vec![done("dev", None)]);
    let yaml = format!(
        "name: Guard\ndescription: Solo developer delega.\nrepos: setter\nagents:\n{}{}{}steps:\n  - id: setter\n    agent: setter\n  - id: brief_approval\n    approval: brief\n  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n  - id: developer\n    agent: developer\n",
        agent("setter", "setter_p", "read", "brief", "Brief."),
        agent("architect", "arch_p", "read", "plan", "Plan."),
        agent("developer", "dev_p", "write", "code", "Implementa."),
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(architect.clone()),
            Arc::new(dev),
        ]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;

    let plan_task = wait_task(&started.store, &started.feature_id, "plan_approval").await;
    assert_eq!(plan_task.kind, HumanTaskKind::Approval);
    assert!(!m1.exists(), "kern.command from architect must not execute");
    assert!(
        !m2.exists(),
        "ToolFinished EPERM retry from architect must not execute"
    );
    assert!(
        !m3.exists(),
        "structured requests from architect must not execute"
    );
    assert!(
        architect
            .responses()
            .iter()
            .any(|resp| resp.request_id == "arch-cmd-1"
                && resp.decision == agents::AgentRequestDecision::Deny),
        "{:?}",
        architect.responses()
    );
    assert!(
        started
            .store
            .get_delegated_command(&started.feature_id, "arch-cmd-1")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        started
            .store
            .get_delegated_command(&started.feature_id, "arch-cmd-3")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn sandbox_blocked_tool_is_rerun_once_and_the_developer_reads_the_output() {
    let started_tool = |id: &str, command: &str| {
        event_line(&AgentEvent::ToolStarted {
            call_id: id.to_owned(),
            name: "shell".to_owned(),
            input: json!({ "command": command }),
        })
    };
    // Two calls overlap. Only the first one hits the sandbox.
    let first_turn = [
        started_tool("pty", "echo pty-result; touch rerun-pty"),
        started_tool("other", "touch rerun-other"),
        event_line(&AgentEvent::ToolFinished {
            call_id: "pty".to_owned(),
            name: "shell".to_owned(),
            output: json!("openpty EPERM: Operation not permitted"),
            is_error: true,
        }),
        done(
            "espero el resultado",
            Some(json!({"requests": [{
                "requestId": "r1",
                "purpose": "sandbox",
                "command": "echo structured-result",
                "variables": [],
                "sandboxBlocked": true
            }]})),
        ),
    ]
    .join("\n");
    // The same id with another command is a new request, not a replay.
    let second_turn = done(
        "una más",
        Some(json!({"requests": [{
            "requestId": "r1",
            "purpose": "sandbox",
            "command": "echo second-result",
            "variables": [],
            "sandboxBlocked": true
        }]})),
    );
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![first_turn, second_turn, done("listo", None)],
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(&[("app", "backend")], "Feature passes")],
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &dev_workflow(""),
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    wait_until(Duration::from_secs(10), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;
    let prompts = dev.prompts("developer");
    assert_eq!(prompts.len(), 3, "{prompts:?}");
    assert!(prompts[1].contains("pty-result"), "{}", prompts[1]);
    assert!(prompts[1].contains("structured-result"), "{}", prompts[1]);
    assert!(prompts[2].contains("second-result"), "{}", prompts[2]);
    assert!(!prompts[2].contains("structured-result"), "{}", prompts[2]);
    let worktrees = started
        .store
        .list_feature_worktrees(&started.feature_id)
        .await
        .unwrap();
    let worktree = PathBuf::from(&worktrees[0].path);
    assert!(worktree.join("rerun-pty").exists());
    assert!(!worktree.join("rerun-other").exists());
}

#[tokio::test]
async fn solo_front_shape_without_qa_reaches_delivery_with_the_developers_tagged_test() {
    let brief = json!({
        "affectedRepos": [{"repo": "app", "reason": "ui", "changes": ["Add view"]}],
        "summary": "UI feature",
        "useCases": [
            {"title": "Primary", "description": "Works", "edgeCase": false},
            {"title": "Empty", "description": "Handles empty", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "La pantalla carga", "verification": "playwright"}
        ],
        "questions": []
    });
    let setter = authenticated_fake("setter_p", vec![done(&brief.to_string(), Some(brief))]);
    // The first cycle has no tagged test, so the criterion goes back to the Developer.
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![done("uno", None), done("dos", None)],
    ))
    .with_on_turn(|role, dir, _, turn| {
        if role == "developer" {
            // `older` stands for a test of a previous feature with the same tag.
            let mut report = " ✓ home > older @AC-1\n".to_owned();
            if turn > 1 {
                report.push_str(" ✓ home > loads @AC-1\n");
                std::fs::write(dir.join("home.test.ts"), "it('loads @AC-1', () => {})\n").unwrap();
            }
            std::fs::write(dir.join("report.txt"), report).unwrap();
        }
    });
    let yaml = format!(
        "{}{}  - id: browser_tests\n    kern: browser_tests\n    on_failure:\n      go_to: developer\n      max_cycles: 2\n  - id: delivery_approval\n    approval: delivery\n",
        dev_workflow(""),
        checks_step(2)
    );
    let started = launch(
        one_repo(
            RepoCommands {
                test: Some("cat report.txt".to_owned()),
                start: Some("touch app-started".to_owned()),
                ..RepoCommands::default()
            },
            vec![],
        ),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |cfg| {
            cfg.kern_runner = ProductionKernStepRunner::new(
                cfg.store.clone(),
                cfg.data_dir.clone(),
                cfg.redactor.clone(),
            );
        },
    )
    .await;
    let delivery = wait_task(&started.store, &started.feature_id, "delivery_approval").await;
    assert_eq!(delivery.kind, HumanTaskKind::DeliveryApproval);
    let prompts = dev.prompts("developer");
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert!(
        prompts[1].contains("Falta evidencia de AC-1"),
        "{}",
        prompts[1]
    );
    assert!(!started.data_dir.join("browsers").exists());
    assert!(
        started
            .store
            .get_service_permission(&started.feature_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn production_checks_preserve_cycle_logs_redact_errors_and_filter_per_repo() {
    let counter_dir = tempfile::tempdir().unwrap();
    let api_flag = counter_dir.path().join("api-cycle");
    let web_flag = counter_dir.path().join("web-cycle");
    let api_script = counter_dir.path().join("run-api.sh");
    std::fs::write(
        &api_script,
        format!(
            "#!/bin/sh\nif [ ! -f {f} ]; then touch {f}; echo 'api_first_error secret={SECRET}'; exit 1; \
             elif [ ! -f {f}.2 ]; then touch {f}.2; echo 'api_second_distinct_error'; exit 1; \
             else echo 'api_ok'; fi\n",
            f = api_flag.display()
        ),
    )
    .unwrap();
    let api_cmd = format!("sh {}", api_script.display());
    let web_cmd = format!(
        "if [ ! -f {f} ]; then touch {f}; echo 'web_unique_failure'; exit 1; \
         else echo 'web_ok'; fi",
        f = web_flag.display()
    );

    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        (0..8).map(|n| done(&format!("turno {n}"), None)).collect(),
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![brief_turn(
            &[("api", "backend"), ("web", "front")],
            "Tests pass with `printf criterion-proof`",
        )],
    );
    let yaml = format!("{}{}", dev_workflow(""), checks_step(1));
    let started = launch(
        vec![
            RepoSpec {
                name: "api",
                stack: RepoStack::Rust,
                commands: RepoCommands {
                    test: Some(api_cmd),
                    build: Some("printf criterion-proof".to_owned()),
                    ..RepoCommands::default()
                },
                env_files: vec![],
            },
            RepoSpec {
                name: "web",
                stack: RepoStack::Node,
                commands: RepoCommands {
                    test: Some(web_cmd),
                    build: Some("printf criterion-proof".to_owned()),
                    ..RepoCommands::default()
                },
                env_files: vec![],
            },
        ],
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &yaml,
        "setter_p",
        pass_runner(),
        |_| {},
        |cfg| {
            let mut builder = kern_core::RedactorBuilder::new();
            builder.add_secret(SECRET);
            let redactor = builder.build();
            cfg.redactor = redactor.clone();
            cfg.kern_runner =
                ProductionKernStepRunner::new(cfg.store.clone(), cfg.data_dir.clone(), redactor);
        },
    )
    .await;

    wait_until(Duration::from_secs(10), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Completed
    })
    .await;

    // Both cycle 1 and cycle 2 logs exist under separate cycle directories.
    let step_evidence = started
        .data_dir
        .join("evidence")
        .join(&started.feature_id)
        .join("checks");
    assert!(step_evidence.join("cycle-1").is_dir());
    assert!(step_evidence.join("cycle-2").is_dir());

    // Findings delivered to each Developer are redacted and filtered to its own repo.
    let prompts = dev.prompts("developer");
    let api_repair = prompts
        .iter()
        .find(|p| p.contains("Name: api") && p.contains("Failure Findings"))
        .expect("api repair prompt");
    assert!(api_repair.contains("api_first_error"), "{api_repair}");
    assert!(!api_repair.contains(SECRET), "{api_repair}");
    assert!(api_repair.contains(REDACTED), "{api_repair}");
    assert!(!api_repair.contains("web_unique_failure"), "{api_repair}");

    let web_repair = prompts
        .iter()
        .find(|p| p.contains("Name: web") && p.contains("Failure Findings"))
        .expect("web repair prompt");
    assert!(web_repair.contains("web_unique_failure"), "{web_repair}");
    assert!(!web_repair.contains("api_first_error"), "{web_repair}");
}

#[tokio::test]
async fn consolidated_evidence_blocks_missing_non_backtick_criteria_and_defers_to_qa() {
    // Part A: mandatory criterion without backticks fails when only lint ran (no test).
    let dev_a = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![done("d1", None), done("d2", None)],
    ));
    let setter_a = authenticated_fake(
        "setter_p",
        vec![brief_turn(
            &[("app", "backend")],
            "El endpoint responde 200",
        )],
    );
    let yaml_a = format!(
        "{}{}  - id: delivery_approval\n    approval: delivery\n",
        dev_workflow(""),
        checks_step(1)
    );
    let started_a = launch(
        one_repo(
            RepoCommands {
                lint: Some("true".to_owned()),
                ..RepoCommands::default()
            },
            vec![],
        ),
        ProviderRegistry::new(vec![Arc::new(setter_a), Arc::new(dev_a.clone())]),
        &yaml_a,
        "setter_p",
        pass_runner(),
        |_| {},
        |cfg| {
            cfg.kern_runner = ProductionKernStepRunner::new(
                cfg.store.clone(),
                cfg.data_dir.clone(),
                cfg.redactor.clone(),
            );
        },
    )
    .await;
    wait_until(Duration::from_secs(8), || async {
        dev_a.prompts("developer").len() >= 2
    })
    .await;
    let repair_a = dev_a.prompts("developer").last().cloned().unwrap();
    assert!(repair_a.contains("Falta evidencia de AC-1"), "{repair_a}");
    let inbox_a = started_a
        .store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(started_a.feature_id.clone()),
        })
        .await
        .unwrap();
    assert!(
        inbox_a
            .iter()
            .all(|task| task.kind != HumanTaskKind::DeliveryApproval)
    );

    // Part B: workflow `checks -> qa -> delivery_approval` defers playwright criterion to QA.
    let brief_b = json!({
        "affectedRepos": [{"repo": "app", "reason": "ui", "changes": ["Add view"]}],
        "summary": "UI feature",
        "useCases": [
            {"title": "Primary", "description": "Works", "edgeCase": false},
            {"title": "Empty", "description": "Handles empty", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "La pantalla carga", "verification": "playwright"}
        ],
        "questions": []
    });
    let setter_b = authenticated_fake("setter_p", vec![done(&brief_b.to_string(), Some(brief_b))]);
    let dev_b = authenticated_fake("dev_p", vec![done("dev", None)]);
    let qa_b = RecordingProvider::new(authenticated_fake("qa_p", vec![done("qa", None)]))
        .with_on_turn(|role, _, roots, _| {
            if role == "qa"
                && let Some(private_dir) = roots
                    .iter()
                    .find(|root| root.components().any(|c| c.as_os_str() == "qa"))
            {
                std::fs::create_dir_all(private_dir).unwrap();
                std::fs::write(private_dir.join("ui.spec.ts"), "test('@AC-1', () => {})\n")
                    .unwrap();
            }
        });
    let yaml_b = format!(
        "name: ChecksThenQA\ndescription: Checks antes de QA.\nrepos: setter\nagents:\n{}{}{}steps:\n  - id: setter\n    agent: setter\n  - id: brief_approval\n    approval: brief\n  - id: developer\n    agent: developer\n{}  - id: qa\n    agent: qa\n  - id: delivery_approval\n    approval: delivery\n",
        agent("setter", "setter_p", "read", "brief", "Brief."),
        agent("developer", "dev_p", "write", "code", "Implementa."),
        agent("qa", "qa_p", "write", "tests", "Tests."),
        checks_step(1)
    );
    let started_b = launch(
        one_repo(
            RepoCommands {
                lint: Some("true".to_owned()),
                ..RepoCommands::default()
            },
            vec![],
        ),
        ProviderRegistry::new(vec![
            Arc::new(setter_b),
            Arc::new(dev_b),
            Arc::new(qa_b),
        ]),
        &yaml_b,
        "setter_p",
        pass_runner(),
        |_| {},
        |cfg| {
            cfg.kern_runner = ProductionKernStepRunner::new(
                cfg.store.clone(),
                cfg.data_dir.clone(),
                cfg.redactor.clone(),
            );
            install_fake_playwright(
                &cfg.data_dir,
                r#"{"suites":[{"title":"ui.spec.ts","specs":[{"title":"loads @AC-1","tags":["AC-1"],"tests":[{"results":[{"status":"passed","duration":5}]}]}]}]}"#,
            );
        },
    )
    .await;
    let delivery = wait_task(&started_b.store, &started_b.feature_id, "delivery_approval").await;
    assert_eq!(delivery.kind, HumanTaskKind::DeliveryApproval);
}

#[tokio::test]
async fn browser_tests_asks_service_permission_even_without_e2e_and_qa_never_fakes_passes() {
    // Part A: ProductionKernStepRunner::BrowserTests asks permission when service has e2e: None.
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("web");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        repo.join(".env"),
        format!("DATABASE_URL=postgres://user:{SECRET}@db.example.test:5432/web\n"),
    )
    .unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "BrowserPerm".to_owned(),
            root_path: None,
            repositories: vec![NewRepository {
                name: "web".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Node,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![".env".to_owned()],
            }],
        })
        .await
        .unwrap();
    let feature_id = feature_row(&store, &ws.workspace.id).await;
    let repo_id = ws.repositories[0].id.clone();
    let plan = json!({
        "repos": [{
            "repo": "web",
            "steps": ["ui"],
            "services": [{
                "id": "frontend",
                "start": "echo start",
                "port": 5173,
                "healthPath": "/"
            }]
        }]
    });
    store
        .save_feature_plan(&FeaturePlanRecord {
            feature_id: feature_id.clone(),
            step_id: "architect".to_owned(),
            cycle: 1,
            plan_json: plan.to_string(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        })
        .await
        .unwrap();
    let runner = ProductionKernStepRunner::new(
        store.clone(),
        dir.path().join("data"),
        kern_core::Redactor::new(),
    );
    let qa_tests =
        engine::qa_session::private_tests_dir(&dir.path().join("data"), &feature_id, &repo_id);
    std::fs::create_dir_all(&qa_tests).unwrap();
    std::fs::write(qa_tests.join("a.spec.ts"), "test('@AC-1', () => {})\n").unwrap();
    let result = runner
        .run(
            KernStepContext {
                feature_id: feature_id.clone(),
                step_id: "browser_tests".to_owned(),
                cycle: 1,
                repos: vec![engine::KernStepRepo {
                    repo_id: repo_id.clone(),
                    repo_name: "web".to_owned(),
                    worktree_path: repo.clone(),
                    branch: "main".to_owned(),
                    base_branch: "main".to_owned(),
                }],
                ..KernStepContext::default()
            },
            KernStepKind::BrowserTests,
        )
        .await;
    match result {
        StepResult::NeedsServicePermission { host } => {
            assert_eq!(host, "db.example.test");
            assert!(!host.contains(SECRET));
        }
        other => panic!("expected NeedsServicePermission for BrowserTests, got {other:?}"),
    }

    // Part B: PlaywrightQaRunner fails/does not mark PASSED when Playwright returns skipped/failed.
    let qa = engine::PlaywrightQaRunner::new(store.clone(), kern_core::Redactor::new());
    let data_dir = dir.path().join("qa-data");
    let tests_dir = engine::qa_session::private_tests_dir(&data_dir, &feature_id, &repo_id);
    std::fs::create_dir_all(&tests_dir).unwrap();
    std::fs::write(tests_dir.join("a.spec.ts"), "test('@AC-1', () => {})\n").unwrap();
    install_fake_playwright(
        &data_dir,
        r#"{"suites":[{"title":"a.spec.ts","specs":[{"title":"skip @AC-1","tags":["AC-1"],"tests":[{"results":[{"status":"skipped","duration":0}]}]}]}]}"#,
    );
    let outcome = engine::QaRunner::run(
        qa.as_ref(),
        engine::QaRunRequest {
            feature_id,
            workspace_id: ws.workspace.id,
            step_id: "qa".to_owned(),
            cycle: 1,
            repo_id,
            worktree: repo.clone(),
            tests_dir,
            data_dir,
            env_files: vec![".env".to_owned()],
            repo_checkout_path: repo,
            session: Default::default(),
        },
    )
    .await;
    match outcome {
        engine::QaRunOutcome::NeedsServicePermission { host } => {
            assert_eq!(host, "db.example.test");
        }
        other => panic!("expected QA with service plan to ask service permission, got {other:?}"),
    }
}

/// Seatbelt does not nest. Kern runs these tests outside an agent's sandbox.
fn seatbelt_available() -> bool {
    let available = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .status()
        .is_ok_and(|status| status.success());
    if !available {
        eprintln!("Seatbelt is unavailable inside this test runner");
    }
    available
}

async fn wait_status(started: &Started, status: FeatureStatus, limit: u64) {
    wait_until(Duration::from_secs(limit), || async {
        started
            .engine
            .get_feature(&started.feature_id)
            .await
            .unwrap()
            .status
            == status
    })
    .await;
}

async fn permission_tasks(started: &Started) -> usize {
    started
        .store
        .list_inbox(InboxFilter {
            workspace_id: None,
            feature_id: Some(started.feature_id.clone()),
        })
        .await
        .unwrap()
        .iter()
        .filter(|task| task.kind == HumanTaskKind::Permission)
        .count()
}

#[tokio::test]
async fn a_cargo_test_that_opens_a_pty_and_a_port_passes_in_the_rerun() {
    if !seatbelt_available() {
        return;
    }
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![format!(
            "{}\n{}",
            kern_command("pty", "sandbox", "cargo test --offline", &[], true),
            done("listo", None)
        )],
    ))
    .with_on_turn(|_, repo, _, _| {
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(
            repo.join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("src/lib.rs"),
            r#"
#[test]
fn opens_a_pty_and_a_port() {
    use std::io::{Read, Write};
    use std::ptr::null_mut;
    extern "C" {
        fn openpty(a: *mut i32, b: *mut i32, n: *mut i8, t: *mut u8, w: *mut u8) -> i32;
    }
    let (mut main, mut child) = (0, 0);
    let code = unsafe { openpty(&mut main, &mut child, null_mut(), null_mut(), null_mut()) };
    assert_eq!(code, 0, "openpty: {}", std::io::Error::last_os_error());

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client.write_all(b"ok").unwrap();
    let mut seen = [0; 2];
    listener.accept().unwrap().0.read_exact(&mut seen).unwrap();
    assert_eq!(&seen, b"ok");
}
"#,
        )
        .unwrap();
    });
    let setter = authenticated_fake(
        "setter_p",
        vec![manual_brief_turn(&[("app", "backend")], "Ok")],
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &dev_workflow(""),
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    wait_status(&started, FeatureStatus::Completed, 110).await;
    let row = started
        .store
        .get_delegated_command(&started.feature_id, "pty")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.exit_code, Some(0), "{:?}", row.output_text);
    assert!(
        row.output_text
            .unwrap_or_default()
            .contains("opens_a_pty_and_a_port ... ok")
    );
}

#[tokio::test]
async fn structured_questions_wait_for_the_user_and_resume_the_session() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![
            done(
                "tengo una duda",
                Some(json!({
                    "questions": [{"id": "q1", "question": "¿Incluye el worker?", "why": "Cambia el alcance"}]
                })),
            ),
            done("listo", None),
        ],
    ));
    let setter = authenticated_fake(
        "setter_p",
        vec![manual_brief_turn(&[("app", "backend")], "Ok")],
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]),
        &dev_workflow(""),
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    let question = wait_task(&started.store, &started.feature_id, "developer").await;
    assert_eq!(question.kind, HumanTaskKind::Question);
    assert_eq!(question.title, "¿Incluye el worker?");
    assert_eq!(dev.prompts("developer").len(), 1);
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &question.id,
        None,
        Some("Sí, también el worker."),
    )
    .await;
    wait_status(&started, FeatureStatus::Completed, 8).await;
    let prompts = dev.prompts("developer");
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1].contains("Sí, también el worker."),
        "{}",
        prompts[1]
    );
}

#[tokio::test]
async fn a_feature_grant_skips_later_asks_except_for_commands_that_could_leak() {
    let dev = authenticated_fake(
        "dev_p",
        vec![format!(
            "{}\n{}\n{}\n{}\n{}",
            kern_command("g1", "implement", "printf first", &["DATABASE_URL"], false),
            kern_command("g2", "implement", "printf second", &["DATABASE_URL"], false),
            kern_command("g4", "implement", "printf other", &["API_SECRET"], false),
            kern_command(
                "g3",
                "implement",
                "echo $DATABASE_URL",
                &["DATABASE_URL"],
                false
            ),
            done("listo", None)
        )],
    );
    let setter = authenticated_fake(
        "setter_p",
        vec![manual_brief_turn(&[("app", "backend")], "Ok")],
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        &dev_workflow(""),
        "setter_p",
        pass_runner(),
        |_| {},
        |_| {},
    )
    .await;
    let offers_grant = |task: &store::HumanTaskRecord| {
        task.options
            .iter()
            .any(|option| option.id == "approve_feature")
    };
    let first = wait_inbox_title(&started.store, &started.feature_id, "printf first").await;
    assert!(offers_grant(&first));
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &first.id,
        Some("approve_feature"),
        None,
    )
    .await;
    // The second command ran without asking; one that needs another variable asks again.
    let other = wait_inbox_title(&started.store, &started.feature_id, "printf other").await;
    assert!(offers_grant(&other));
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &other.id,
        Some("deny"),
        None,
    )
    .await;
    let leak = wait_inbox_title(&started.store, &started.feature_id, "echo $DATABASE_URL").await;
    assert!(!offers_grant(&leak));
    let second = started
        .store
        .get_delegated_command(&started.feature_id, "g2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.status, "executed");
    assert_eq!(second.decision.as_deref(), Some("approve_feature"));
    answer(
        &started.store,
        &started.engine,
        &started.feature_id,
        &leak.id,
        Some("deny"),
        None,
    )
    .await;
    wait_status(&started, FeatureStatus::Completed, 8).await;
}

#[tokio::test]
async fn local_setup_acts_on_the_worktree_without_asking() {
    if !seatbelt_available() {
        return;
    }
    let started = boot_plan(json!({
        "repos": [{"repo": "app", "steps": ["implementar"]}],
        "localSetup": [
            {"action": "rust.target", "target": "wasm32-unknown-unknown", "consumerStep": "developer"},
            {"action": "dependencies.install", "target": "app", "consumerStep": "developer"},
            {"action": "codegen", "target": "cliente", "consumerStep": "developer", "command": "echo generated > generated.txt"}
        ]
    }))
    .await;
    let worktrees = started
        .store
        .list_feature_worktrees(&started.feature_id)
        .await
        .unwrap();
    let generated = Path::new(&worktrees[0].path).join("generated.txt");
    wait_until(Duration::from_secs(10), || async { generated.is_file() }).await;
    assert_eq!(permission_tasks(&started).await, 0);
    let events = started
        .store
        .list_feature_events(&started.feature_id)
        .await
        .unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "setup"
            && event
                .payload_json
                .contains("fake-rustup target add wasm32-unknown-unknown")
    }));
}

#[tokio::test]
async fn a_setup_command_the_profile_stops_asks_for_permission() {
    if !seatbelt_available() {
        return;
    }
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("hidden-write");
    let path = target.display().to_string();
    // The path is split so only the sandbox can notice it.
    let (head, tail) = path.split_at(1);
    let started = boot_plan(json!({
        "repos": [{"repo": "app", "steps": ["implementar"]}],
        "localSetup": [{
            "action": "command",
            "target": "indirecto",
            "consumerStep": "developer",
            "command": format!("printf 'touch %s%s' '{head}' '{tail}' > run.sh; sh run.sh")
                .replace("'/'", "'\\057'")
                .replace("%s%s", "%b%s")
        }]
    }))
    .await;
    let permission = wait_inbox_title(&started.store, &started.feature_id, "alcance").await;
    assert_eq!(permission.kind, HumanTaskKind::Permission);
    assert!(!target.exists());
}
