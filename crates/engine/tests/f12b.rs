//! F-12b: workflow drafts, delegated commands and setup.
//!
//! Values are synthetic and created in the test. Nothing reads a real `.env`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestKind, AgentRequestResponse, BoxFuture,
    FakeProvider, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::{
    EngineConfig, EngineHandle, builtin_prompt_for, builtin_templates, parse_and_validate_workflow,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskKind, HumanTaskResponse, REDACTED};
use protocol::{FeatureApplyWorkflowParams, FeatureStatus};
use serde_json::{Value, json};
use store::{
    DelegatedCommandRecord, InboxFilter, NewRepository, NewWorkspace, RepoCommands, RepoStack,
    Store,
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

/// A brief whose only criterion the user approved as a manual test.
fn manual_brief(repos: &[(&str, &str)], statement: &str) -> Value {
    let mut brief = brief_json(repos, statement);
    brief["acceptanceCriteria"][0]["verification"] = json!("manual");
    brief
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
    brief: &str,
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
    cfg.data_dir = data_dir.clone();
    cfg.browser_install_command = "true".to_owned();
    cfg.rustup_program = "echo fake-rustup".to_owned();
    configure(&mut cfg);
    let engine = EngineHandle::new(cfg);
    let feature = engine
        .create_task_for_tests(&ws.workspace.id, "F12b", "Feature de prueba.", brief)
        .await
        .unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feature.id.clone(),
            yaml: Some(yaml.to_owned()),
            template_id: None,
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
        "name: Dev\ndescription: Feature de prueba.\nrepos: setter\nagents:\n{extra}{dev}steps:\n  - id: developer\n    agent: developer\n",
        extra = extra_agents,
        dev = agent("developer", "dev_p", "write", "code", "Implementa el plan."),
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

#[test]
fn builtin_templates_keep_qa_off_and_an_explicit_step_validates() {
    for template in builtin_templates() {
        let id = &template.id;
        assert!(!template.yaml.contains("\n  - id: qa\n"), "{id}");
        assert!(!template.yaml.contains("agent: qa"), "{id}");
        parse_and_validate_workflow(&template.yaml, None).unwrap();
    }
    let with_qa = "\
name: Con QA
description: QA explícito después del Developer y antes de los checks.
repos: setter
agents:
  - id: developer
    name: Developer
    provider: fake
    permissions: write
    responsibility: Implementa.
    deliverable: code
steps:
  - id: developer
    agent: developer
";
    parse_and_validate_workflow(with_qa, None).unwrap();
    let code = engine::workflow_model::Deliverable::Code;
    let plan = engine::workflow_model::Deliverable::Plan;
    assert!(builtin_prompt_for("developer-api", code).contains("Kern's Developer"));
    assert!(builtin_prompt_for("architect-generated", plan).contains("Kern's Architect"));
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
    let brief = brief_json(&[("app", "backend")], "Feature passes `stub-test`").to_string();
    let yaml = dev_workflow("");
    let started = launch(
        one_repo(RepoCommands::default(), vec![".env".to_owned()]),
        ProviderRegistry::new(vec![Arc::new(dev.clone())]),
        &yaml,
        &brief,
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
    let brief = brief_json(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev)]),
        &dev_workflow(""),
        &brief,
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
async fn sandbox_rerun_has_no_task_and_env_test_is_deferred() {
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
    let brief = manual_brief(&[("app", "backend")], "Pasa `cargo test`").to_string();
    let yaml = dev_workflow("");
    let started = launch(
        one_repo(RepoCommands::default(), vec![".env".to_owned()]),
        ProviderRegistry::new(vec![Arc::new(dev)]),
        &yaml,
        &brief,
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
    let brief = brief_json(&[("app", "backend")], "Feature passes `stub-test`").to_string();
    let architect = authenticated_fake("arch_p", vec![done(&plan.to_string(), Some(plan))]);
    let dev = authenticated_fake("dev_p", vec![done("hecho", None)]);
    let yaml = format!(
        "name: Plan\ndescription: Plan de prueba.\nrepos: setter\nagents:\n{}{}steps:\n  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n  - id: developer\n    agent: developer\n",
        agent("architect", "arch_p", "read", "plan", "Plan."),
        agent("developer", "dev_p", "write", "code", "Implementa."),
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(architect), Arc::new(dev)]),
        &yaml,
        &brief,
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
        let brief = brief_json(&[("app", "backend")], "Pasa `cargo test`").to_string();
        let architect = RecordingProvider::new(authenticated_fake(
            "arch_p",
            vec![done(answer_text, None), done(answer_text, None)],
        ));
        let yaml = format!(
            "name: Plan\ndescription: Plan de prueba.\nrepos: setter\nagents:\n{}steps:\n  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n",
            agent("architect", "arch_p", "read", "plan", "Plan."),
        );
        let started = launch(
            one_repo(RepoCommands::default(), vec![]),
            ProviderRegistry::new(vec![Arc::new(architect.clone())]),
            &yaml,
            &brief,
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
    let brief = manual_brief(&[("app", "backend")], "Pasa `stub-test`").to_string();
    let yaml = dev_workflow("");
    let commands = RepoCommands {
        install: Some("echo installed >> installed.log".to_owned()),
        ..RepoCommands::default()
    };
    let started = launch(
        one_repo(commands, vec![]),
        ProviderRegistry::new(vec![Arc::new(dev)]),
        &yaml,
        &brief,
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
    let brief = brief_json(&[("app", "backend")], "Ok").to_string();
    let architect = RecordingProvider::new(authenticated_fake("arch_p", vec![architect_turn]));
    let dev = authenticated_fake("dev_p", vec![done("dev", None)]);
    let yaml = format!(
        "name: Guard\ndescription: Solo developer delega.\nrepos: setter\nagents:\n{}{}steps:\n  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n  - id: developer\n    agent: developer\n",
        agent("architect", "arch_p", "read", "plan", "Plan."),
        agent("developer", "dev_p", "write", "code", "Implementa."),
    );
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(architect.clone()), Arc::new(dev)]),
        &yaml,
        &brief,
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
    let brief = brief_json(&[("app", "backend")], "Feature passes").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev.clone())]),
        &dev_workflow(""),
        &brief,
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
    let brief = manual_brief(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev)]),
        &dev_workflow(""),
        &brief,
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
    let brief = manual_brief(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev.clone())]),
        &dev_workflow(""),
        &brief,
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
async fn a_question_with_an_assumption_waits_on_the_side_and_the_task_goes_on() {
    let dev = RecordingProvider::new(authenticated_fake(
        "dev_p",
        vec![done(
            "listo, con el texto «Guardar»",
            Some(json!({
                "questions": [{
                    "id": "q1",
                    "question": "¿Qué texto lleva el botón?",
                    "why": "No está en el plan",
                    "blocking": false,
                    "assumption": "Guardar"
                }]
            })),
        )],
    ));
    let brief = manual_brief(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev.clone())]),
        &dev_workflow(""),
        &brief,
        |_| {},
        |_| {},
    )
    .await;
    wait_status(&started, FeatureStatus::Completed, 8).await;
    assert_eq!(
        dev.prompts("developer").len(),
        1,
        "nobody waited for the answer"
    );
    let side = started
        .store
        .list_pending_side_tasks(&started.feature_id)
        .await
        .unwrap();
    assert_eq!(side.len(), 1, "{side:?}");
    assert_eq!(side[0].title, "¿Qué texto lleva el botón?");
    assert!(!side[0].blocking);
    assert!(side[0].instructions_md.contains("Guardar"), "{side:?}");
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
    let brief = manual_brief(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev)]),
        &dev_workflow(""),
        &brief,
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

#[tokio::test]
async fn the_tech_lead_answers_a_question_of_the_plan_and_the_user_is_not_asked() {
    let fake = authenticated_fake(
        "dev_p",
        vec![
            done(
                "tengo una duda",
                Some(json!({
                    "questions": [{"id": "q1", "question": "¿Dónde está el worker?", "why": "Lo pide el plan"}]
                })),
            ),
            done(
                "respuesta",
                Some(json!({ "action": "answer", "answer": "Hacé git merge feat/worker." })),
            ),
            done("listo", None),
        ],
    );
    fake.share_turns_across_sessions();
    let dev = RecordingProvider::new(fake);
    let brief = manual_brief(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev.clone())]),
        &dev_workflow(""),
        &brief,
        |_| {},
        |_| {},
    )
    .await;
    wait_status(&started, FeatureStatus::Completed, 12).await;
    let prompts = dev.prompts("developer");
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert!(
        prompts[1].contains("Hacé git merge feat/worker."),
        "{}",
        prompts[1]
    );
    assert!(
        !prompts[1].contains("Respuesta del usuario"),
        "the answer is not the user's: {}",
        prompts[1]
    );
    assert_eq!(dev.prompts("tech-lead-answers").len(), 1);
}

#[tokio::test]
async fn the_tech_lead_hands_back_a_question_that_is_the_users_to_decide() {
    let fake = authenticated_fake(
        "dev_p",
        vec![
            done(
                "tengo una duda",
                Some(json!({
                    "questions": [{"id": "q1", "question": "¿Cuánto cuesta el plan?", "why": "Decisión de negocio"}]
                })),
            ),
            done(
                "tuyo",
                Some(json!({ "action": "ask_user", "answer": "Es una decisión de precio." })),
            ),
            done("listo", None),
        ],
    );
    fake.share_turns_across_sessions();
    let dev = RecordingProvider::new(fake);
    let brief = manual_brief(&[("app", "backend")], "Ok").to_string();
    let started = launch(
        one_repo(RepoCommands::default(), vec![]),
        ProviderRegistry::new(vec![Arc::new(dev.clone())]),
        &dev_workflow(""),
        &brief,
        |_| {},
        |_| {},
    )
    .await;
    let question = wait_task(&started.store, &started.feature_id, "developer").await;
    assert_eq!(question.title, "¿Cuánto cuesta el plan?");
    assert_eq!(dev.prompts("tech-lead-answers").len(), 1);
}
