//! F-12f: a review that corrects small findings, fix tasks, the Rápido
//! template, usage per task and the cleanup of finished worktrees.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestKind,
    AgentRequestResponse, AuthState, BoxFuture, PermissionMode, ProviderCapabilities,
    ProviderModel, ProviderRegistry, ProviderStatus, RedactedEventSender, SessionHandle, SessionId,
    SessionRequest, TurnInput, TurnStream,
};
use engine::{
    EngineConfig, EngineHandle, KernStepContext, KernStepKind, KernStepRunner, StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskResponse};
use protocol::{FeatureApplyWorkflowParams, FeatureCreateParams, FeatureStatus, TaskStatusInfo};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};

// --- the scripted provider ---

#[derive(Clone)]
struct Call {
    role: String,
    prompt: String,
    working_dir: PathBuf,
    writable: bool,
    resumed: bool,
}

type Script = Arc<dyn Fn(&Call) -> String + Send + Sync>;

#[derive(Clone)]
struct Scripted {
    id: String,
    script: Script,
    sessions: Arc<Mutex<HashMap<String, (SessionRequest, bool)>>>,
    calls: Arc<Mutex<Vec<Call>>>,
    /// Tools a correction turn asks for before answering, as (tool, file).
    asks: Arc<Mutex<Vec<(&'static str, &'static str)>>>,
    answers: Arc<Mutex<Vec<(String, AgentRequestDecision)>>>,
}

impl Scripted {
    fn new(id: &str, script: Script) -> Self {
        Self {
            id: id.to_owned(),
            script,
            sessions: Arc::default(),
            calls: Arc::default(),
            asks: Arc::default(),
            answers: Arc::default(),
        }
    }

    fn calls(&self, role: &str) -> Vec<Call> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.role == role)
            .cloned()
            .collect()
    }

    fn session(
        &self,
        id: String,
        request: SessionRequest,
        resumed: bool,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        self.sessions
            .lock()
            .unwrap()
            .insert(id.clone(), (request, resumed));
        let provider = self.id.clone();
        Box::pin(async move { Ok(SessionHandle { id, provider }) })
    }
}

impl AgentProvider for Scripted {
    fn id(&self) -> &str {
        &self.id
    }
    fn display_name(&self) -> &str {
        "Scripted"
    }
    fn models(&self) -> Vec<ProviderModel> {
        ["opus", "sonnet", "haiku"]
            .into_iter()
            .map(|id| ProviderModel {
                id: id.to_owned(),
                name: id.to_owned(),
                is_default: id == "sonnet",
                efforts: Vec::new(),
            })
            .collect()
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
            token_usage: true,
            cost: true,
        }
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let id = format!("{}-{}", self.id, self.sessions.lock().unwrap().len());
        self.session(id, request, false)
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        self.session(session_id, request, true)
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let (request, resumed) = self.sessions.lock().unwrap()[&session.id].clone();
        let call = Call {
            role: request.role.clone(),
            prompt: input.prompt,
            working_dir: request.working_dir.clone(),
            writable: request.permission_mode == PermissionMode::WorkspaceWrite,
            resumed,
        };
        self.calls.lock().unwrap().push(call.clone());
        let text = (self.script)(&call);
        let asks = if call.prompt.starts_with(FIX_PROMPT) {
            self.asks.lock().unwrap().clone()
        } else {
            Vec::new()
        };
        Box::pin(async move {
            let (mut sender, stream) = RedactedEventSender::channel(kern_core::Redactor::new(), 16);
            tokio::spawn(async move {
                for (tool, file) in asks {
                    let path = call.working_dir.join(file);
                    let _ = sender
                        .send(AgentEvent::Request {
                            request_id: format!("{tool}:{file}"),
                            kind: AgentRequestKind::Permission,
                            title: format!("Allow {tool}"),
                            details: Some(file.to_owned()),
                            payload: json!({"tool_name": tool, "input": {"file_path": path}}),
                        })
                        .await;
                }
                let _ = sender
                    .send(AgentEvent::Usage {
                        input_tokens: Some(100),
                        output_tokens: Some(10),
                        cache_read_tokens: Some(0),
                        cache_write_tokens: Some(0),
                        cost_usd: Some(0.5),
                    })
                    .await;
                let _ = sender
                    .send(AgentEvent::TurnCompleted {
                        session_id: "s".to_owned(),
                        final_text: text,
                        structured_output: None,
                    })
                    .await;
                sender.finish().await;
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
        Box::pin(async { Ok(()) })
    }
    fn respond_to_request(
        &self,
        _session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.answers
            .lock()
            .unwrap()
            .push((response.request_id, response.decision));
        Box::pin(async { Ok(()) })
    }
    fn close(&self, _session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
}

// --- the checks: they pass, prove the criteria and are counted ---

struct Checks {
    store: Store,
    runs: Arc<Mutex<Vec<&'static str>>>,
}

impl KernStepRunner for Checks {
    fn run(&self, ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        self.runs.lock().unwrap().push(kind.as_str());
        Box::pin(async move {
            for repo in &ctx.repos {
                self.store
                    .upsert_criterion_evidence(&store::CriterionEvidenceRecord {
                        id: store::new_row_id(),
                        feature_id: ctx.feature_id.clone(),
                        criterion_id: "AC-1".to_owned(),
                        repo_id: Some(repo.repo_id.clone()),
                        step_id: ctx.step_id.clone(),
                        cycle: ctx.cycle,
                        status: "PASSED".to_owned(),
                        steps_text: None,
                        expected_text: None,
                        reason: None,
                        created_at: String::new(),
                    })
                    .await
                    .unwrap();
            }
            StepResult::Passed {
                output: Some(json!({"ok": true})),
            }
        })
    }
}

// --- repository and answers ---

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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn init_repo(dir: &Path) -> PathBuf {
    let bare = dir.join("app.git");
    let repo = dir.join("app");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Engine Test"]);
    git_ok(&repo, &["config", "user.email", "engine@kern.local"]);
    write(&repo, ".gitignore", "target/\n");
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    repo
}

fn brief() -> String {
    json!({
        "affectedRepos": [{"repo": "app", "reason": "Cambia app", "changes": ["Algo"]}],
        "summary": "Implementa el cambio pedido.",
        "useCases": [
            {"title": "Principal", "description": "Funciona", "edgeCase": false},
            {"title": "Vacío", "description": "Rechaza vacío", "edgeCase": true}
        ],
        "acceptanceCriteria": [{"id": "AC-1", "statement": "Uno", "verification": "unit"}],
        "questions": []
    })
    .to_string()
}

fn finding(file: &str, title: &str, fix: &str) -> Value {
    json!({
        "severity": "HIGH", "file": file, "line": 1, "category": "bug", "title": title,
        "detail": format!("detalle de {title}"), "recommendation": "corregir", "fix": fix
    })
}

/// A review that reports `findings`, or closes the ones the prompt lists.
fn review(call: &Call, findings: Vec<Value>) -> String {
    let open: Vec<Value> = ids(&call.prompt)
        .into_iter()
        .map(|id| json!({"findingId": id, "decision": "closed", "reason": "corregido"}))
        .collect();
    let findings = if open.is_empty() {
        findings
    } else {
        Vec::new()
    };
    json!({"findings": findings, "previousDecisions": open}).to_string()
}

/// Finding ids named in a prompt, which are `repo|file|category|title`: after
/// `id=` in a repair or correction, and before the severity in a review.
fn ids(prompt: &str) -> Vec<String> {
    prompt
        .lines()
        .filter_map(|line| match line.split_once("- id=") {
            Some((_, rest)) => [" severity=", " file="]
                .iter()
                .find_map(|stop| rest.split_once(stop))
                .map(|(id, _)| id),
            None => line
                .strip_prefix("- ")
                .and_then(|rest| rest.split_once(" HIGH "))
                .map(|(id, _)| id),
        })
        .filter(|id| id.matches('|').count() == 3)
        .map(str::to_owned)
        .collect()
}

fn answer_finding(call: &Call) -> String {
    let responses: Vec<Value> = ids(&call.prompt)
        .into_iter()
        .map(|id| {
            json!({"findingId": id, "status": "fixed", "description": "arreglado",
                   "reproductionTest": null, "reproductionResult": null})
        })
        .collect();
    json!({ "findingResponses": responses }).to_string()
}

// --- the environment ---

struct Env {
    dir: tempfile::TempDir,
    store: Store,
    engine: EngineHandle,
    workspace_id: String,
    agent: Scripted,
    checks: Arc<Mutex<Vec<&'static str>>>,
}

async fn environment(provider: &str, script: Script) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "F12f".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let agent = Scripted::new(provider, script);
    let git = GitConfig::new(dir.path().join("worktrees"))
        .with_gh_bin(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../git/tests/fixtures/fake-gh.sh"),
        )
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env(
            "FAKE_GH_STATE_DIR",
            dir.path().join("gh").to_string_lossy().into_owned(),
        );
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(agent.clone())]),
        git,
    );
    cfg.setter_provider = Some(provider.to_owned());
    cfg.data_dir = dir.path().join("kern-data");
    let checks = Arc::new(Mutex::new(Vec::new()));
    cfg.kern_runner = Arc::new(Checks {
        store: store.clone(),
        runs: Arc::clone(&checks),
    });
    Env {
        engine: EngineHandle::new(cfg),
        workspace_id: workspace.workspace.id,
        dir,
        store,
        agent,
        checks,
    }
}

async fn start(env: &Env, yaml: &str) -> String {
    let feature = env
        .engine
        .create_feature(FeatureCreateParams {
            workspace_id: env.workspace_id.clone(),
            title: "Cambio".to_owned(),
            description: "Feature de prueba.".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    pending(env, &feature.id, "brief").await;
    env.engine.brief_approve(&feature.id, 1).await.unwrap();
    env.engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feature.id.clone(),
            yaml: Some(yaml.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    env.engine.start_feature(&feature.id).await.unwrap();
    feature.id
}

/// Waits for a task of the step, failing early if the feature blocks.
async fn pending(env: &Env, feature_id: &str, step: &str) -> String {
    for _ in 0..1500 {
        if let Some(task) = env.store.find_pending_task(feature_id, step).await.unwrap() {
            return task.id;
        }
        let blocked = env.store.get_feature(feature_id).await.unwrap().status == "blocked";
        assert!(!blocked, "blocked: {}", diagnosis(env, feature_id).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "no pending task for {step}: {}",
        diagnosis(env, feature_id).await
    );
}

async fn diagnosis(env: &Env, feature_id: &str) -> String {
    let steps = env.store.list_feature_steps(feature_id).await.unwrap();
    steps
        .iter()
        .map(|step| {
            format!(
                "{} {:?} {:?}",
                step.step_id, step.status, step.findings_json
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn approve(env: &Env, feature_id: &str, step: &str) {
    let task = pending(env, feature_id, step).await;
    env.store
        .respond_human_task(
            &task,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    env.engine.notify_task_resolved(feature_id, &task);
}

async fn until_status(env: &Env, feature_id: &str, status: FeatureStatus) {
    for _ in 0..1500 {
        if env.engine.get_feature(feature_id).await.unwrap().status == status {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never {status:?}: {}", diagnosis(env, feature_id).await);
}

async fn worktree(env: &Env, feature_id: &str) -> PathBuf {
    let rows = env.store.list_feature_worktrees(feature_id).await.unwrap();
    PathBuf::from(&rows[0].path)
}

const FIXING: &str = "\
name: Corrige
description: Review que corrige.
repos: setter
agents:
  - id: setter
    name: setter
    provider: agent
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: developer
    provider: agent
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: reviewer
    provider: agent
    permissions: read
    responsibility: Review
    deliverable: review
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
  - id: reviewer
    agent: reviewer
    fixes: small
    on_failure:
      go_to: developer
      max_cycles: 2
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
";

const FIX_PROMPT: &str = "# Fix your small findings";

/// A Developer that writes `src/a.rs` and a Reviewer with one small finding on it.
fn one_small_finding(also_touches: Option<&'static str>) -> Script {
    Arc::new(move |call| match call.role.as_str() {
        "setter" => brief(),
        "developer" if call.prompt.contains("# Repair blocking findings") => {
            write(&call.working_dir, "src/a.rs", "fn a() { 2 }\n");
            answer_finding(call)
        }
        "developer" => {
            write(&call.working_dir, "src/a.rs", "fn a() { 1 }\n");
            "listo".to_owned()
        }
        "reviewer" if call.prompt.starts_with(FIX_PROMPT) => {
            write(&call.working_dir, "src/a.rs", "fn a() { 3 }\n");
            if let Some(other) = also_touches {
                write(&call.working_dir, other, "fuera de alcance\n");
            }
            json!({ "fixed": ids(&call.prompt) }).to_string()
        }
        _ => review(call, vec![finding("src/a.rs", "valor mal", "small")]),
    })
}

#[tokio::test]
async fn ac_1_a_small_finding_is_fixed_in_the_review_and_the_checks_run_again() {
    let env = environment("agent", one_small_finding(None)).await;
    let id = start(&env, FIXING).await;
    pending(&env, &id, "delivery_approval").await;

    assert_eq!(env.agent.calls("developer").len(), 1);
    assert_eq!(*env.checks.lock().unwrap(), ["checks", "checks"]);
    let reviews = env.agent.calls("reviewer");
    assert_eq!(reviews.len(), 2);
    assert!(!reviews[0].writable);
    assert!(reviews[1].writable && reviews[1].resumed);
    let root = worktree(&env, &id).await;
    assert_eq!(
        std::fs::read_to_string(root.join("src/a.rs")).unwrap(),
        "fn a() { 3 }\n"
    );
    let findings = env.engine.feature_findings(&id).await.unwrap();
    assert_eq!(findings.findings.len(), 1);
    assert_eq!(findings.findings[0].status, "closed");
}

#[tokio::test]
async fn the_correction_asks_the_user_only_for_the_files_of_its_findings() {
    let env = environment("agent", one_small_finding(None)).await;
    *env.agent.asks.lock().unwrap() = vec![
        ("Bash", "src/a.rs"),
        ("Write", "src/other.rs"),
        ("Edit", "src/a.rs"),
    ];
    let id = start(&env, FIXING).await;
    approve(&env, &id, "reviewer").await;
    pending(&env, &id, "delivery_approval").await;

    assert_eq!(
        *env.agent.answers.lock().unwrap(),
        [
            ("Bash:src/a.rs".to_owned(), AgentRequestDecision::Deny),
            ("Write:src/other.rs".to_owned(), AgentRequestDecision::Deny),
            ("Edit:src/a.rs".to_owned(), AgentRequestDecision::Approve),
        ]
    );
}

#[tokio::test]
async fn ac_1_a_correction_outside_the_findings_is_discarded() {
    let env = environment("agent", one_small_finding(Some("src/other.rs"))).await;
    let id = start(&env, FIXING).await;
    pending(&env, &id, "delivery_approval").await;

    let root = worktree(&env, &id).await;
    assert!(!root.join("src/other.rs").exists());
    // The finding went back to the Developer, whose version is the one left.
    let developer = env.agent.calls("developer");
    assert_eq!(developer.len(), 2);
    assert_eq!(
        std::fs::read_to_string(root.join("src/a.rs")).unwrap(),
        "fn a() { 2 }\n"
    );
}

#[tokio::test]
async fn ac_2_each_large_blocking_finding_becomes_a_task_with_only_that_finding() {
    let script: Script = Arc::new(|call| match call.role.as_str() {
        "setter" => brief(),
        "developer" if call.prompt.contains("# Repair blocking findings") => {
            let name = if call.prompt.contains("primero") {
                "src/first.rs"
            } else {
                "src/second.rs"
            };
            write(&call.working_dir, name, "arreglado\n");
            answer_finding(call)
        }
        "developer" => {
            write(&call.working_dir, "src/a.rs", "fn a() {}\n");
            "listo".to_owned()
        }
        _ => review(
            call,
            vec![
                finding("src/a.rs", "primero", "large"),
                finding("src/a.rs", "segundo", "large"),
            ],
        ),
    });
    let env = environment("agent", script).await;
    let id = start(&env, FIXING).await;
    pending(&env, &id, "delivery_approval").await;

    let repairs: Vec<Call> = env.agent.calls("developer").split_off(1);
    assert_eq!(repairs.len(), 2);
    assert!(repairs[0].prompt.contains("detalle de primero"));
    assert!(!repairs[0].prompt.contains("segundo"));
    assert!(repairs[1].prompt.contains("detalle de segundo"));
    assert!(!repairs[1].prompt.contains("primero"));
    assert!(repairs.iter().all(|call| !call.resumed));
    // No correction turn: nothing was small.
    assert!(
        env.agent
            .calls("reviewer")
            .iter()
            .all(|call| !call.writable)
    );
    let tasks = env.engine.get_feature(&id).await.unwrap().tasks;
    assert_eq!(
        tasks
            .iter()
            .map(|task| task.title.as_str())
            .collect::<Vec<_>>(),
        ["primero", "segundo"]
    );
    assert!(tasks.iter().all(|task| task.status == TaskStatusInfo::Done));
    let report = env.engine.feature_report(&id).await.unwrap();
    assert_eq!(report.usage_by_task.len(), 2);
}

#[tokio::test]
async fn ac_3_ac_4_the_quick_template_reaches_the_pull_requests_with_usage_per_task() {
    let plan = json!({"repos": [{"repo": "app", "tasks": [
        {"id": "t1", "title": "Primera", "size": "small", "criteria": ["AC-1"]},
        {"id": "t2", "title": "Segunda", "size": "normal", "dependsOn": ["t1"],
         "criteria": ["AC-1"]}
    ]}]})
    .to_string();
    let script: Script = Arc::new(move |call| match call.role.as_str() {
        "setter" => brief(),
        "architect" => plan.clone(),
        "developer" => {
            let file = if call.prompt.contains("Segunda") {
                "src/b.rs"
            } else {
                "src/a.rs"
            };
            write(&call.working_dir, file, "fn x() {}\n");
            write(&call.working_dir, "target/debug/app", "binario\n");
            "listo".to_owned()
        }
        "reviewer" => review(call, Vec::new()),
        other => panic!("unexpected role {other}"),
    });
    // The template names the provider `claude`.
    let env = environment("claude", script).await;
    let template = engine::find_builtin_template("rapido").unwrap();
    let id = start(&env, &template.yaml).await;
    approve(&env, &id, "plan_approval").await;
    approve(&env, &id, "delivery_approval").await;
    until_status(&env, &id, FeatureStatus::Completed).await;

    let detail = env.engine.get_feature(&id).await.unwrap();
    assert!(detail.deliveries[0].pr_url.is_some());
    assert_eq!(*env.checks.lock().unwrap(), ["checks", "functional_tests"]);

    let report = env.engine.feature_report(&id).await.unwrap();
    let per_task: Vec<_> = report
        .usage_by_task
        .iter()
        .map(|task| {
            (
                task.task_id.as_str(),
                task.model.as_deref(),
                task.input_tokens,
                task.cost_usd,
                task.cycles,
            )
        })
        .collect();
    assert_eq!(
        per_task,
        [
            ("t1", Some("haiku"), Some(100), Some(0.5), 1),
            ("t2", Some("sonnet"), Some(100), Some(0.5), 1)
        ]
    );
    let developer = report
        .usage_by_agent
        .iter()
        .find(|usage| usage.role == "developer")
        .unwrap();
    assert_eq!(developer.input_tokens, Some(200));
    assert_eq!(developer.cost_usd, Some(1.0));

    // AC-5: completing removed what was built, and the open PR keeps the worktree.
    let root = worktree(&env, &id).await;
    for _ in 0..500 {
        if !root.join("target").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!root.join("target").exists());
    assert!(root.join("src/a.rs").exists());
    let listed = env
        .engine
        .cleanup_worktrees(&env.workspace_id)
        .await
        .unwrap();
    assert_eq!((listed.removed, listed.worktrees.len()), (0, 1));
    assert!(listed.total_bytes > 0);

    // Once the PR is merged, nothing is lost by removing it.
    let state_file = std::fs::read_dir(env.dir.path().join("gh"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    let state = std::fs::read_to_string(&state_file).unwrap();
    std::fs::write(&state_file, state.replace("\"open\"", "\"merged\"")).unwrap();
    let listed = env
        .engine
        .cleanup_worktrees(&env.workspace_id)
        .await
        .unwrap();
    assert_eq!((listed.removed, listed.worktrees.len()), (1, 0));
    assert!(!root.exists());
}
