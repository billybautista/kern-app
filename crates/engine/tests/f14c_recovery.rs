//! F-14c: interrupted write turns run again, any technical block can be
//! resumed, and agents the previous `kernd` left alive are stopped at startup.
//!
//! The tests look at the persisted state each time the engine or the scripted
//! provider rings one hub, and again every few milliseconds for what rings nothing.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, AuthState, BoxFuture, ErrorClass,
    FakeProvider, LedgerEntry, ProcessIdentity, ProcessLedger, ProviderCapabilities, ProviderModel,
    ProviderRegistry, ProviderStatus, RedactedEventSender, SessionHandle, SessionId,
    SessionRequest, TurnInput, TurnStream,
};
use engine::work_queue::WorkLimits;
use engine::{
    CrashPoint, EngineConfig, EngineEvents, EngineHandle, FeatureNotification, KernStepContext,
    KernStepKind, KernStepRunner, StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskKind, HumanTaskResponse};
use protocol::{FeatureApplyWorkflowParams, FeatureCreateParams, FeatureStatus};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use tokio::sync::{Notify, Semaphore};

// --- repository fixtures ---

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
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

fn git_config(root: &Path) -> GitConfig {
    GitConfig::new(root.join("worktrees"))
        .with_gh_bin(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../git/tests/fixtures/fake-gh.sh"),
        )
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env(
            "FAKE_GH_STATE_DIR",
            root.join("gh-state").to_string_lossy().into_owned(),
        )
}

const DEV_WF: &str = "\
name: Recovery
description: Developer and checks.
repos: setter
agents:
  - id: setter
    name: setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: developer
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: checks
    kern: checks
    on_failure:
      go_to: developer
      max_cycles: 2
";

/// A developer step with no failure rule: a failed turn blocks the feature.
const DEV_ONLY_WF: &str = "\
name: Recovery
description: Developer only.
repos: setter
agents:
  - id: setter
    name: setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: developer
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
";

const COMMIT_WF: &str = "\
name: Recovery
description: Developer, checks, delivery and commit.
repos: setter
agents:
  - id: setter
    name: setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: developer
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: checks
    kern: checks
    on_failure:
      go_to: developer
      max_cycles: 2
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
";

fn brief_value() -> Value {
    json!({
        "affectedRepos": [{"repo": "app", "reason": "Cambia app", "changes": ["Algo"]}],
        "summary": "Implementa el cambio pedido.",
        "useCases": [
            {"title": "Principal", "description": "Funciona", "edgeCase": false},
            {"title": "Vacío", "description": "Rechaza vacío", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "Uno", "verification": "manual"}
        ],
        "questions": []
    })
}

fn completed_turn(value: &Value) -> String {
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: value.to_string(),
        structured_output: Some(value.clone()),
    })
    .unwrap()
}

fn brief_turn() -> String {
    completed_turn(&brief_value())
}

fn invalid_brief_turn() -> String {
    completed_turn(&json!({"summary": 42}))
}

// --- the hub that wakes the tests ---

#[derive(Default)]
struct Hub(Notify);

struct HubEvents(Arc<Hub>);

impl EngineEvents for HubEvents {
    fn publish(&self, _notification: FeatureNotification) {
        self.0.0.notify_waiters();
    }
}

async fn until<F, Fut>(hub: &Hub, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let wait = async {
        loop {
            let ring = hub.0.notified();
            tokio::pin!(ring);
            ring.as_mut().enable();
            if condition().await {
                return;
            }
            // Some state changes ring nothing: look again shortly.
            tokio::select! {
                () = &mut ring => {}
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("the condition never held");
}

// --- the scripted provider ---

#[derive(Clone)]
enum Behavior {
    Reply(String),
    /// Stay open until the engine interrupts the turn.
    Hold,
    /// The provider fails the turn.
    Fail(String),
    /// Reply once the test lets one gated turn through.
    Gated(String),
}

struct TurnCall {
    role: String,
}

#[derive(Clone, Debug)]
struct SessionSeen {
    role: String,
    resumed: bool,
}

struct ScriptInner {
    id: String,
    hub: Arc<Hub>,
    behave: Box<dyn Fn(&TurnCall) -> Behavior + Send + Sync>,
    sessions: Mutex<Vec<SessionSeen>>,
    session_roles: Mutex<std::collections::HashMap<String, String>>,
    turns: Mutex<Vec<(String, String)>>,
    gate: Semaphore,
    interrupted: Notify,
}

#[derive(Clone)]
struct ScriptProvider(Arc<ScriptInner>);

impl ScriptProvider {
    fn new(
        id: &str,
        hub: &Arc<Hub>,
        behave: impl Fn(&TurnCall) -> Behavior + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(ScriptInner {
            id: id.to_owned(),
            hub: Arc::clone(hub),
            behave: Box::new(behave),
            sessions: Mutex::new(Vec::new()),
            session_roles: Mutex::new(std::collections::HashMap::new()),
            turns: Mutex::new(Vec::new()),
            gate: Semaphore::new(0),
            interrupted: Notify::new(),
        }))
    }

    fn prompts(&self, role: &str) -> Vec<String> {
        self.0
            .turns
            .lock()
            .unwrap()
            .iter()
            .filter(|(item, _)| item == role)
            .map(|(_, prompt)| prompt.clone())
            .collect()
    }

    fn sessions(&self, role: &str) -> Vec<SessionSeen> {
        self.0
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|item| item.role == role)
            .cloned()
            .collect()
    }

    fn let_through(&self, turns: usize) {
        self.0.gate.add_permits(turns);
    }

    fn remember(&self, request: &SessionRequest, id: &str, resumed: bool) {
        self.0
            .session_roles
            .lock()
            .unwrap()
            .insert(id.to_owned(), request.role.clone());
        self.0.sessions.lock().unwrap().push(SessionSeen {
            role: request.role.clone(),
            resumed,
        });
    }
}

impl AgentProvider for ScriptProvider {
    fn id(&self) -> &str {
        &self.0.id
    }
    fn display_name(&self) -> &str {
        "Script"
    }
    fn models(&self) -> Vec<ProviderModel> {
        vec![ProviderModel {
            id: "script".to_owned(),
            name: "Script".to_owned(),
            is_default: true,
            efforts: Vec::new(),
        }]
    }
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        Box::pin(async {
            Ok(ProviderStatus {
                installed: true,
                version: Some("1.0.0".to_owned()),
                authenticated: AuthState::Authenticated,
                binary_path: None,
                status_note: None,
            })
        })
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            live_session: true,
            resume: true,
            structured_output: true,
            steer: false,
            interrupt: true,
            interactive_permissions: true,
            token_usage: false,
            cost: false,
        }
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let id = format!("s-{}", self.0.sessions.lock().unwrap().len());
        self.remember(&request, &id, false);
        let provider = self.0.id.clone();
        Box::pin(async move { Ok(SessionHandle { id, provider }) })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        self.remember(&request, &session_id, true);
        let provider = self.0.id.clone();
        Box::pin(async move {
            Ok(SessionHandle {
                id: session_id,
                provider,
            })
        })
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let inner = Arc::clone(&self.0);
        let role = inner
            .session_roles
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned()
            .unwrap_or_default();
        Box::pin(async move {
            let behavior = (inner.behave)(&TurnCall { role: role.clone() });
            inner.turns.lock().unwrap().push((role, input.prompt));
            inner.hub.0.notify_waiters();
            let (mut sender, stream) = RedactedEventSender::channel(kern_core::Redactor::new(), 16);
            tokio::spawn(async move {
                let done = |text: &str| AgentEvent::TurnCompleted {
                    session_id: "s".to_owned(),
                    final_text: text.to_owned(),
                    structured_output: None,
                };
                match behavior {
                    Behavior::Reply(text) => {
                        let _ = sender.send(done(&text)).await;
                    }
                    Behavior::Gated(text) => {
                        if let Ok(permit) = inner.gate.acquire().await {
                            permit.forget();
                        }
                        let _ = sender.send(done(&text)).await;
                    }
                    Behavior::Fail(message) => {
                        let _ = sender
                            .send(AgentEvent::TurnFailed {
                                error_class: ErrorClass::Agent,
                                message,
                                reset_at: None,
                                exit_code: None,
                            })
                            .await;
                    }
                    Behavior::Hold => inner.interrupted.notified().await,
                }
                sender.finish().await;
                inner.hub.0.notify_waiters();
            });
            Ok(stream)
        })
    }
    fn steer_turn(
        &self,
        _session: &SessionHandle,
        _message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn interrupt_turn(&self, _session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.0.interrupted.notify_one();
        Box::pin(async { Ok(()) })
    }
    fn respond_to_request(
        &self,
        _session: &SessionHandle,
        _response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn close(&self, _session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
}

struct CheckRunner {
    calls: AtomicUsize,
}

struct SharedRunner(Arc<CheckRunner>);

impl KernStepRunner for SharedRunner {
    fn run(&self, _ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            StepResult::Passed {
                output: Some(json!({"ok": true})),
            }
        })
    }
}

// --- the environment ---

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
    engine: EngineHandle,
    workspace_id: String,
    hub: Arc<Hub>,
    dev: ScriptProvider,
    runner: Arc<CheckRunner>,
    providers: ProviderRegistry,
}

#[derive(Default)]
struct Options {
    install: Option<String>,
    crash: Option<engine::CrashHook>,
    setter_turns: Option<Vec<String>>,
}

fn engine_config(env: &Env, crash: Option<engine::CrashHook>) -> EngineConfig {
    let mut cfg = EngineConfig::new(
        env.store.clone(),
        env.providers.clone(),
        git_config(&env.root),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.data_dir = env.root.join("kern-data");
    cfg.work_limits = WorkLimits::new(2, 1);
    cfg.events = Arc::new(HubEvents(Arc::clone(&env.hub)));
    cfg.kern_runner = Arc::new(SharedRunner(Arc::clone(&env.runner)));
    cfg.crash_hook = crash;
    cfg
}

/// A new `kernd` on the same database: the old engine is gone.
fn restart(env: &Env, crash: Option<engine::CrashHook>) -> EngineHandle {
    EngineHandle::new(engine_config(env, crash))
}

async fn environment(
    options: Options,
    dev_behavior: impl Fn(&TurnCall) -> Behavior + Send + Sync + 'static,
) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let repo = init_temp_repo(&root, "app");
    let store = Store::open(&root.join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F14c".to_owned(),
            root_path: Some(root.to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands {
                    install: options.install.clone(),
                    ..RepoCommands::default()
                },
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let hub = Arc::new(Hub::default());
    let dev = ScriptProvider::new("dev_p", &hub, dev_behavior);
    let setter = FakeProvider::from_jsonl_turns(
        options
            .setter_turns
            .clone()
            .unwrap_or_else(|| vec![brief_turn()]),
    )
    .with_id("setter_p");
    setter.share_turns_across_sessions();
    let providers = ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]);
    let runner = Arc::new(CheckRunner {
        calls: AtomicUsize::new(0),
    });
    let mut env = Env {
        engine: EngineHandle::new(EngineConfig::new(
            store.clone(),
            providers.clone(),
            git_config(&root),
        )),
        _dir: dir,
        root,
        store,
        workspace_id: ws.workspace.id,
        hub,
        dev,
        runner,
        providers,
    };
    env.engine = EngineHandle::new(engine_config(&env, options.crash));
    env
}

async fn new_feature(env: &Env, title: &str) -> String {
    env.engine
        .create_feature(FeatureCreateParams {
            workspace_id: env.workspace_id.clone(),
            title: title.to_owned(),
            description: "Feature de prueba.".to_owned(),
            attachments: None,
        })
        .await
        .unwrap()
        .id
}

/// A feature approved up to its first post-brief step, with its plan saved.
async fn approved_feature(env: &Env, workflow: &str, plan: Option<&Value>) -> String {
    let id = new_feature(env, "Recuperación").await;
    until(&env.hub, || async {
        env.store
            .find_pending_task(&id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    env.engine.brief_approve(&id, 1).await.unwrap();
    env.engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: id.clone(),
            yaml: Some(workflow.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    if let Some(plan) = plan {
        env.store
            .save_feature_plan(&store::FeaturePlanRecord {
                feature_id: id.clone(),
                step_id: "architect".to_owned(),
                cycle: 1,
                plan_json: plan.to_string(),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .await
            .unwrap();
    }
    id
}

async fn status_of(engine: &EngineHandle, id: &str) -> FeatureStatus {
    engine.get_feature(id).await.unwrap().status
}

async fn until_status(engine: &EngineHandle, hub: &Hub, id: &str, status: FeatureStatus) {
    let reached = tokio::time::timeout(
        Duration::from_secs(20),
        until(hub, || async { status_of(engine, id).await == status }),
    )
    .await;
    if reached.is_err() {
        let feature = engine.get_feature(id).await.unwrap();
        panic!(
            "wanted {status:?}, found {:?} at {:?}; steps {:?}",
            feature.status, feature.current_step, feature.steps
        );
    }
}

async fn pending_blocks(env: &Env, id: &str) -> Vec<store::HumanTaskRecord> {
    env.store
        .list_pending_tasks_by_kind(id, HumanTaskKind::TechnicalBlock)
        .await
        .unwrap()
}

async fn worktree_path(env: &Env, id: &str) -> PathBuf {
    let worktrees = env.store.list_feature_worktrees(id).await.unwrap();
    PathBuf::from(&worktrees[0].path)
}

fn ordinary_reply(call: &TurnCall) -> Behavior {
    Behavior::Reply(format!("hecho {}", call.role))
}

// --- interrupted write turns ---

#[tokio::test]
async fn a_pause_in_a_write_turn_without_tasks_continues_on_resume_in_a_new_session() {
    let first = Arc::new(AtomicBool::new(true));
    let env = environment(Options::default(), move |call| {
        if call.role == "developer" && first.swap(false, Ordering::SeqCst) {
            Behavior::Hold
        } else {
            ordinary_reply(call)
        }
    })
    .await;
    let id = approved_feature(&env, DEV_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async {
        env.dev.prompts("developer").len() == 1
    })
    .await;

    env.engine.pause_feature(&id).await.unwrap();
    until(&env.hub, || async {
        env.store
            .list_repo_turns(&id, "developer", 1)
            .await
            .unwrap()
            .iter()
            .any(|turn| turn.interrupted && turn.status == store::RepoTurnStatus::Pending)
    })
    .await;
    env.engine.resume_feature(&id).await.unwrap();
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Completed).await;

    let prompts = env.dev.prompts("developer");
    assert_eq!(prompts.len(), 2, "the paused turn runs again once");
    assert!(!prompts[0].contains("interrumpió"));
    assert!(
        prompts[1].starts_with(&prompts[0]),
        "the usual prompt first"
    );
    assert!(prompts[1].contains("interrumpió"));
    assert!(prompts[1].contains("git status") && prompts[1].contains("git diff"));
    assert!(prompts[1].contains("conservá lo que esté bien"));
    assert!(
        env.dev
            .sessions("developer")
            .iter()
            .all(|session| !session.resumed),
        "a new session, not the paused one"
    );
    let turns = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns[0].recoveries, 0, "a pause does not count");
    assert_eq!(env.runner.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_crash_in_a_turn_without_tasks_runs_it_again_with_the_notice() {
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let env = environment(
        Options {
            crash: Some(Arc::new(move |point| {
                matches!(point, CrashPoint::MidAgentTurnBeforeCheckoutGuard { step_id, .. } if step_id == "developer")
                    && !flag.swap(true, Ordering::SeqCst)
            })),
            ..Options::default()
        },
        ordinary_reply,
    )
    .await;
    let id = approved_feature(&env, DEV_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async { crashed.load(Ordering::SeqCst) }).await;

    let restarted = restart(&env, None);
    restarted.resume_all_on_startup().await.unwrap();
    until_status(&restarted, &env.hub, &id, FeatureStatus::Completed).await;

    let prompts = env.dev.prompts("developer");
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("interrumpió") && prompts[1].contains("git diff"));
    let turns = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns[0].recoveries, 1, "a crash counts");
}

#[tokio::test]
async fn a_turn_that_kills_kernd_every_time_blocks_after_three_recoveries_and_resume_goes_on() {
    let crashing = Arc::new(AtomicBool::new(true));
    let crashes = Arc::new(AtomicUsize::new(0));
    let hook = {
        let crashing = Arc::clone(&crashing);
        let crashes = Arc::clone(&crashes);
        let hook: engine::CrashHook = Arc::new(move |point| {
            let hit = matches!(point, CrashPoint::MidAgentTurnBeforeCheckoutGuard { step_id, .. } if step_id == "developer")
                && crashing.load(Ordering::SeqCst);
            if hit {
                crashes.fetch_add(1, Ordering::SeqCst);
            }
            hit
        });
        hook
    };
    let env = environment(
        Options {
            crash: Some(Arc::clone(&hook)),
            ..Options::default()
        },
        ordinary_reply,
    )
    .await;
    let id = approved_feature(&env, DEV_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();

    // The first run and three recoveries each kill kernd.
    let mut alive = Vec::new();
    for expected in 1..=4 {
        let reached = tokio::time::timeout(
            Duration::from_secs(10),
            until(&env.hub, || async {
                crashes.load(Ordering::SeqCst) == expected
            }),
        )
        .await;
        if reached.is_err() {
            let turns = env
                .store
                .list_repo_turns(&id, "developer", 1)
                .await
                .unwrap();
            panic!(
                "crash {expected} never came: crashes {}, prompts {}, turns {turns:?}",
                crashes.load(Ordering::SeqCst),
                env.dev.prompts("developer").len()
            );
        }
        if expected < 4 {
            let next = restart(&env, Some(Arc::clone(&hook)));
            next.resume_all_on_startup().await.unwrap();
            // A dropped engine cancels its runners, as kernd going away would.
            alive.push(next);
        }
    }
    let after_limit = restart(&env, Some(Arc::clone(&hook)));
    after_limit.resume_all_on_startup().await.unwrap();
    until_status(&after_limit, &env.hub, &id, FeatureStatus::Blocked).await;
    assert_eq!(
        env.dev.prompts("developer").len(),
        4,
        "the fourth recovery is never sent"
    );
    let blocks = pending_blocks(&env, &id).await;
    assert_eq!(blocks.len(), 1);
    assert!(
        blocks[0].instructions_md.contains("3 veces"),
        "{}",
        blocks[0].instructions_md
    );

    crashing.store(false, Ordering::SeqCst);
    after_limit.resume_feature(&id).await.unwrap();
    until_status(&after_limit, &env.hub, &id, FeatureStatus::Completed).await;
    assert_eq!(env.dev.prompts("developer").len(), 5);
    assert!(pending_blocks(&env, &id).await.is_empty());
}

// --- resuming a block ---

#[tokio::test]
async fn resume_after_a_setup_failure_runs_the_setup_again() {
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("ready");
    let env = environment(
        Options {
            install: Some(format!("test -f {}", marker.display())),
            ..Options::default()
        },
        ordinary_reply,
    )
    .await;
    let id = approved_feature(&env, DEV_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Blocked).await;
    assert_eq!(pending_blocks(&env, &id).await.len(), 1);
    assert!(env.dev.prompts("developer").is_empty());

    std::fs::write(&marker, "ok").unwrap();
    env.engine.resume_feature(&id).await.unwrap();
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Completed).await;
    assert!(
        pending_blocks(&env, &id).await.is_empty(),
        "the technical task of the block is cancelled"
    );
    assert_eq!(env.dev.prompts("developer").len(), 1);
}

#[tokio::test]
async fn resume_after_a_setter_failure_runs_the_setter_again() {
    let env = environment(
        Options {
            setter_turns: Some(vec![
                invalid_brief_turn(),
                invalid_brief_turn(),
                brief_turn(),
            ]),
            ..Options::default()
        },
        ordinary_reply,
    )
    .await;
    let id = new_feature(&env, "Setter").await;
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Blocked).await;
    assert_eq!(pending_blocks(&env, &id).await.len(), 1);

    env.engine.resume_feature(&id).await.unwrap();
    until(&env.hub, || async {
        env.store
            .find_pending_task(&id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    assert!(pending_blocks(&env, &id).await.is_empty());
}

#[tokio::test]
async fn resume_after_a_failed_turn_runs_the_turn_again() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);
    let env = environment(Options::default(), move |call| {
        if call.role == "developer" && counter.fetch_add(1, Ordering::SeqCst) == 0 {
            Behavior::Fail("el provider se cayó".to_owned())
        } else {
            ordinary_reply(call)
        }
    })
    .await;
    let id = approved_feature(&env, DEV_ONLY_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Blocked).await;
    let failed = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(failed[0].status, store::RepoTurnStatus::Failed);

    env.engine.resume_feature(&id).await.unwrap();
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Completed).await;
    assert_eq!(env.dev.prompts("developer").len(), 2);
    let turns = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns[0].status, store::RepoTurnStatus::Done);
}

#[tokio::test]
async fn resume_after_a_secret_at_commit_time_scans_again_and_commits_once() {
    let env = environment(Options::default(), |call| {
        if call.role == "developer" {
            Behavior::Gated("listo".to_owned())
        } else {
            ordinary_reply(call)
        }
    })
    .await;
    let id = approved_feature(&env, COMMIT_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async {
        env.dev.prompts("developer").len() == 1
    })
    .await;
    let worktree = worktree_path(&env, &id).await;
    std::fs::write(worktree.join("feature.rs"), "pub fn ok() {}\n").unwrap();
    std::fs::write(worktree.join("leak.pem"), "not a real key\n").unwrap();
    env.dev.let_through(1);

    until(&env.hub, || async {
        env.store
            .find_pending_task(&id, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let approval = env
        .store
        .find_pending_task(&id, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    env.store
        .respond_human_task(
            &approval.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    env.engine.notify_task_resolved(&id, &approval.id);
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Blocked).await;
    let blocks = pending_blocks(&env, &id).await;
    assert!(blocks[0].instructions_md.contains("leak.pem"));

    std::fs::remove_file(worktree.join("leak.pem")).unwrap();
    env.engine.resume_feature(&id).await.unwrap();
    until_status(&env.engine, &env.hub, &id, FeatureStatus::Completed).await;
    let log = git_ok(&worktree, &["log", "--format=%s", "main..HEAD"]);
    assert_eq!(
        log.lines().count(),
        1,
        "one commit for the commit step: {log}"
    );
    assert!(git_ok(&worktree, &["show", "--stat", "HEAD"]).contains("feature.rs"));
    assert!(!git_ok(&worktree, &["show", "--stat", "HEAD"]).contains("leak.pem"));
}

#[tokio::test]
async fn the_commit_step_after_a_crash_between_commit_and_push_makes_one_commit() {
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let env = environment(
        Options {
            crash: Some(Arc::new(move |point| {
                matches!(point, CrashPoint::AfterCommitAndPushBeforePr { step_id } if step_id == "commit")
                    && !flag.swap(true, Ordering::SeqCst)
            })),
            ..Options::default()
        },
        |call| {
            if call.role == "developer" {
                Behavior::Gated("listo".to_owned())
            } else {
                ordinary_reply(call)
            }
        },
    )
    .await;
    let id = approved_feature(&env, COMMIT_WF, None).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async {
        env.dev.prompts("developer").len() == 1
    })
    .await;
    let worktree = worktree_path(&env, &id).await;
    std::fs::write(worktree.join("feature.rs"), "pub fn ok() {}\n").unwrap();
    env.dev.let_through(1);
    until(&env.hub, || async {
        env.store
            .find_pending_task(&id, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let approval = env
        .store
        .find_pending_task(&id, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    env.store
        .respond_human_task(
            &approval.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    env.engine.notify_task_resolved(&id, &approval.id);
    until(&env.hub, || async { crashed.load(Ordering::SeqCst) }).await;

    let restarted = restart(&env, None);
    restarted.resume_all_on_startup().await.unwrap();
    until_status(&restarted, &env.hub, &id, FeatureStatus::Completed).await;
    let log = git_ok(&worktree, &["log", "--format=%s", "main..HEAD"]);
    assert_eq!(log.lines().count(), 1, "no second commit: {log}");
}

// --- agents the previous kernd left alive ---

fn spawn_sleeper() -> (u32, std::sync::mpsc::Receiver<std::process::ExitStatus>) {
    let mut child = Command::new("sleep")
        .arg("300")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    // Reaping it here keeps it from lingering as a zombie once it is stopped.
    std::thread::spawn(move || {
        if let Ok(status) = child.wait() {
            let _ = tx.send(status);
        }
    });
    (pid, rx)
}

fn is_alive(pid: u32) -> bool {
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap()),
        None,
    )
    .is_ok()
}

#[tokio::test]
async fn startup_stops_an_orphan_group_whose_identity_matches() {
    let ledger_dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(ledger_dir.path()).unwrap();
    let (pid, exited) = spawn_sleeper();
    let mut entry = LedgerEntry {
        group: ProcessIdentity::read(pid).expect("the sleeper is alive"),
        owner: None,
        label: "sleep".to_owned(),
    };
    entry.owner = Some(ProcessIdentity {
        pid: u32::MAX - 1,
        pgid: u32::MAX - 1,
        started_at: "a kernd that no longer exists".to_owned(),
    });
    ledger.record_entry(&entry);

    let mut env = environment(Options::default(), ordinary_reply).await;
    let mut cfg = engine_config(&env, None);
    cfg.process_ledger = Some(ledger.clone());
    env.engine = EngineHandle::new(cfg);
    env.engine.resume_all_on_startup().await.unwrap();

    let status = exited
        .recv_timeout(Duration::from_secs(10))
        .expect("the orphan group was stopped");
    assert_eq!(status.signal(), Some(15), "stopped with SIGTERM");
    assert!(!is_alive(pid));
    assert!(
        std::fs::read_dir(ledger_dir.path())
            .unwrap()
            .next()
            .is_none(),
        "the ledger is emptied"
    );
}

#[tokio::test]
async fn startup_does_not_signal_a_process_whose_identity_does_not_match() {
    let ledger_dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(ledger_dir.path()).unwrap();
    let (pid, exited) = spawn_sleeper();
    // The recorded PID now belongs to a different process: it started at another time.
    ledger.record_entry(&LedgerEntry {
        group: ProcessIdentity {
            pid,
            pgid: pid,
            started_at: "Mon Jan  1 00:00:00 2001".to_owned(),
        },
        owner: None,
        label: "sleep".to_owned(),
    });

    let mut env = environment(Options::default(), ordinary_reply).await;
    let mut cfg = engine_config(&env, None);
    cfg.process_ledger = Some(ledger);
    env.engine = EngineHandle::new(cfg);
    env.engine.resume_all_on_startup().await.unwrap();

    assert!(
        exited.recv_timeout(Duration::from_millis(500)).is_err(),
        "nothing was signalled"
    );
    assert!(is_alive(pid));
    // Only the process this test launched is stopped.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap()),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    exited.recv_timeout(Duration::from_secs(10)).unwrap();
}
