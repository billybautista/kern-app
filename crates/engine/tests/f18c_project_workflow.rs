#![allow(clippy::unwrap_used, clippy::expect_used)]

//! F-18c: the workflow of a project, task sizes and the single approval.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, BoxFuture, FakeProvider,
    ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus, SessionHandle,
    SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::{
    EngineConfig, EngineError, EngineHandle, KernStepContext, KernStepKind, KernStepRunner,
    StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskResponse};
use protocol::{
    FeatureApplyWorkflowParams, FeatureCreateParams, FeatureSetSizeParams, FeatureStatus,
    ScopeRiskInfo, ScopeSizeInfo,
};
use serde_json::{Value, json};
use store::{
    ChatPermission, NewChat, NewRepository, NewWorkspace, ProjectUpdate, RepoCommands, RepoStack,
    Store, TaskTarget,
};

const PLANNED: &str = "\
name: Mi flujo
description: Plan, development, checks and delivery.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: claude
    permissions: read
    responsibility: Write the brief.
    deliverable: brief
  - id: architect
    name: Architect
    provider: claude
    permissions: read
    responsibility: Plan the work.
    deliverable: plan
  - id: developer
    name: Developer
    provider: claude
    model: project-model
    permissions: write
    responsibility: Implement the task in its worktree.
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: architect
    agent: architect
  - id: plan_approval
    approval: plan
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
  - id: pull_request
    kern: pull_request
";

/// One recording per role, behind a single provider.
#[derive(Clone)]
struct Roles {
    roles: Arc<HashMap<&'static str, FakeProvider>>,
    sessions: Arc<Mutex<HashMap<String, String>>>,
    turns: Arc<Mutex<Vec<(String, String)>>>,
}

fn answer(output: Value) -> String {
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: output.to_string(),
        structured_output: Some(output),
    })
    .unwrap()
}

impl Roles {
    fn new(briefs: Vec<Value>) -> Self {
        Self::with_orchestrator(briefs, None)
    }

    /// `orchestrator` are the answers of the orchestrator, one for each time it is asked.
    fn with_orchestrator(briefs: Vec<Value>, orchestrator: Option<Vec<Value>>) -> Self {
        let role = |outputs: Vec<Value>| {
            let fake =
                FakeProvider::from_jsonl_turns(outputs.into_iter().map(answer)).with_id("claude");
            fake.share_turns_across_sessions();
            fake
        };
        let plan = json!({ "repos": [{ "repo": "app", "steps": ["write the file"] }] });
        let backlog = json!({
            "summary": "Split", "stages": [],
            "tasks": [{
                "key": "one", "title": "First half", "summary": "Add a file",
                "criteria": ["The file passes `stub-test`"],
                "zones": [{ "repo": "app", "paths": ["src"] }],
                "dependsOn": [], "size": "small", "stage": ""
            }]
        });
        let roles = HashMap::from([
            ("setter", role(briefs)),
            ("architect", role(vec![plan; 4])),
            ("developer", role(vec![json!({ "summary": "done" }); 4])),
            (
                "reviewer",
                role(vec![json!({ "findings": [], "previousDecisions": [] }); 4]),
            ),
            (
                "orchestrator",
                role(orchestrator.unwrap_or_else(|| vec![backlog; 2])),
            ),
        ]);
        Self {
            roles: Arc::new(roles),
            sessions: Arc::default(),
            turns: Arc::default(),
        }
    }

    fn turns_of(&self, role: &str) -> Vec<String> {
        self.turns
            .lock()
            .unwrap()
            .iter()
            .filter(|(turn, _)| turn == role)
            .map(|(_, prompt)| prompt.clone())
            .collect()
    }

    fn fake(&self, role: &str) -> &FakeProvider {
        self.roles.get(role).unwrap_or(&self.roles["developer"])
    }

    fn fake_of(&self, session: &SessionHandle) -> &FakeProvider {
        let role = self.sessions.lock().unwrap()[&session.id].clone();
        self.fake(&role)
    }
}

impl AgentProvider for Roles {
    fn id(&self) -> &str {
        "claude"
    }
    fn display_name(&self) -> &str {
        "Roles"
    }
    fn models(&self) -> Vec<ProviderModel> {
        self.fake("developer").models()
    }
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        self.fake("developer").status()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.fake("developer").capabilities()
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let role = request.role.clone();
        // The Developer leaves a change in its worktree.
        if role == "developer" {
            let file = request.working_dir.join("src/done.txt");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "done\n").unwrap();
        }
        Box::pin(async move {
            let handle = self.fake(&role).open_session(request).await?;
            self.sessions
                .lock()
                .unwrap()
                .insert(handle.id.clone(), role);
            Ok(handle)
        })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let role = request.role.clone();
        Box::pin(async move {
            let handle = self.fake(&role).resume_session(session_id, request).await?;
            self.sessions
                .lock()
                .unwrap()
                .insert(handle.id.clone(), role);
            Ok(handle)
        })
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let role = self.sessions.lock().unwrap()[&session.id].clone();
        self.turns
            .lock()
            .unwrap()
            .push((role, input.prompt.clone()));
        self.fake_of(session).start_turn(session, input)
    }
    fn steer_turn(
        &self,
        session: &SessionHandle,
        message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.fake_of(session).steer_turn(session, message)
    }
    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.fake_of(session).interrupt_turn(session)
    }
    fn respond_to_request(
        &self,
        session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.fake_of(session).respond_to_request(session, response)
    }
    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let fake = self.fake_of(&session).clone();
        Box::pin(async move { fake.close(session).await })
    }
}

struct PassingChecks(Store);

impl KernStepRunner for PassingChecks {
    fn run(&self, ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        Box::pin(async move {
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
            self.0.insert_verification_results(&rows).await.unwrap();
            StepResult::Passed { output: None }
        })
    }
}

fn brief(size: &str, risks: &[&str], questions: Value) -> Value {
    json!({
        "affectedRepos": [{ "repo": "app", "reason": "The change", "changes": ["Add a file"] }],
        "summary": "Add a file",
        "useCases": [
            { "title": "It is there", "description": "The file exists", "edgeCase": false },
            { "title": "Twice", "description": "It stays one file", "edgeCase": true }
        ],
        "acceptanceCriteria": [{
            "id": "AC-1", "statement": "The file passes `stub-test`", "verification": "integration"
        }],
        "questions": questions,
        "suggestedSize": size,
        "sizeReason": "One file",
        "scopeRisks": risks,
    })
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
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct World {
    dir: tempfile::TempDir,
    store: Store,
    roles: Roles,
    engine: EngineHandle,
    workspace_id: String,
    project_id: String,
    thread_id: String,
}

fn engine_over(store: &Store, roles: &Roles, dir: &Path) -> EngineHandle {
    let gh = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../git/tests/fixtures/fake-gh.sh");
    let gh_state = dir.join("gh-state");
    std::fs::create_dir_all(&gh_state).unwrap();
    let git = GitConfig::new(dir.join("worktrees"))
        .with_gh_bin(gh)
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env("FAKE_GH_STATE_DIR", gh_state.to_string_lossy().into_owned());
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(roles.clone())]),
        git,
    );
    cfg.kern_runner = Arc::new(PassingChecks(store.clone()));
    cfg.setter_provider = Some("claude".to_owned());
    EngineHandle::new(cfg)
}

async fn world(roles: Roles, workflow: Option<&str>) -> World {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("app.git");
    let repo = dir.path().join("app");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Engine Test"]);
    git_ok(&repo, &["config", "user.email", "engine@kern.local"]);
    std::fs::write(repo.join("README.md"), "# app\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);

    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F18c".to_owned(),
            root_path: None,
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
    let project = store
        .create_project(
            &ws.workspace.id,
            "Tienda",
            None,
            Some(&[ws.repositories[0].id.clone()]),
        )
        .await
        .unwrap();
    set_workflow(&store, &project.id, workflow).await;
    let chat = store
        .create_chat_in_project(
            NewChat {
                id: None,
                workspace_id: Some(ws.workspace.id.clone()),
                repo_id: None,
                provider: "claude".to_owned(),
                model: None,
                effort: None,
                permission: ChatPermission::ReadOnly,
                title: "Sesión".to_owned(),
                working_dir: repo.to_string_lossy().into_owned(),
                worktree_branch: None,
            },
            Some(&project.id),
        )
        .await
        .unwrap();
    let thread_id = store.thread_of_chat(&chat.id).await.unwrap().id;
    let engine = engine_over(&store, &roles, dir.path());
    World {
        dir,
        store,
        roles,
        engine,
        workspace_id: ws.workspace.id,
        project_id: project.id,
        thread_id,
    }
}

async fn set_workflow(store: &Store, project_id: &str, yaml: Option<&str>) {
    if let Some(yaml) = yaml {
        let update = ProjectUpdate {
            workflow_yaml: Some(yaml.to_owned()),
            ..ProjectUpdate::default()
        };
        store.update_project(project_id, update).await.unwrap();
    }
}

impl World {
    /// A loose task of the session whose brief is ready.
    async fn task(&self) -> String {
        let created = self
            .engine
            .create_feature_in(
                TaskTarget::Thread(&self.thread_id),
                FeatureCreateParams {
                    workspace_id: self.workspace_id.clone(),
                    title: "Add a file".to_owned(),
                    description: "One file".to_owned(),
                    attachments: None,
                },
            )
            .await
            .unwrap();
        self.pending(&created.id, &["brief", "brief_questions"])
            .await;
        created.id
    }

    /// Waits for a question on one of these steps and returns its id and step.
    async fn pending(&self, feature_id: &str, steps: &[&str]) -> (String, String) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            for step in steps {
                if let Some(task) = self
                    .store
                    .find_pending_task(feature_id, step)
                    .await
                    .unwrap()
                {
                    return (task.id, (*step).to_owned());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let detail = self.engine.get_feature(feature_id).await.unwrap();
                panic!(
                    "no question on {steps:?}: {:?} {:?}",
                    detail.status, detail.tasks
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn answer(&self, feature_id: &str, task_id: &str, option: &str, text: Option<&str>) {
        self.store
            .respond_human_task(
                task_id,
                HumanTaskResponse {
                    selected_option: Some(option.to_owned()),
                    text: text.map(str::to_owned),
                    data: None,
                },
                None,
            )
            .await
            .unwrap();
        self.engine.notify_task_resolved(feature_id, task_id);
    }

    async fn completed(&self, feature_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let detail = self.engine.get_feature(feature_id).await.unwrap();
            if detail.status == FeatureStatus::Completed {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{:?} {:?}",
                detail.status,
                detail.tasks
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn remote_branches(&self) -> String {
        git_ok(
            &self.dir.path().join("app.git"),
            &["branch", "--list", "kern/*", "feat/*"],
        )
    }
}

#[tokio::test]
async fn ac_2_a_small_task_has_one_approval_and_nothing_leaves_before_it() {
    let world = world(Roles::new(vec![brief("small", &[], json!([]))]), None).await;
    let id = world.task().await;
    let started = world.engine.start_feature(&id).await.unwrap();
    assert_eq!(started.workflow.unwrap().name, "Corto");
    assert_eq!(started.size.unwrap().effective, ScopeSizeInfo::Small);
    assert!(started.brief_approved_version.is_some());

    let (task, _) = world.pending(&id, &["delivery_approval"]).await;
    assert_eq!(world.store.count_pending_human_tasks(&id).await.unwrap(), 1);
    assert_eq!(world.remote_branches(), "");
    let steps = world.engine.get_feature(&id).await.unwrap().steps;
    assert!(steps.iter().all(|step| step.id != "manual_verification"));
    assert!(world.roles.turns_of("architect").is_empty());

    world.answer(&id, &task, "approve", None).await;
    world.completed(&id).await;
    assert_ne!(world.remote_branches(), "");
}

#[tokio::test]
async fn ac_2_rejecting_the_delivery_leaves_the_remote_alone() {
    let world = world(Roles::new(vec![brief("small", &[], json!([]))]), None).await;
    let id = world.task().await;
    world.engine.start_feature(&id).await.unwrap();
    let (task, _) = world.pending(&id, &["delivery_approval"]).await;
    world.answer(&id, &task, "reject", Some("no")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(world.remote_branches(), "");
}

#[tokio::test]
async fn deleting_a_session_with_work_cancels_its_tasks_and_removes_their_worktrees() {
    let world = world(Roles::new(vec![brief("small", &[], json!([]))]), None).await;
    let id = world.task().await;
    world.engine.start_feature(&id).await.unwrap();
    world.pending(&id, &["delivery_approval"]).await;
    let worktrees: Vec<PathBuf> = world
        .store
        .list_feature_worktrees(&id)
        .await
        .unwrap()
        .into_iter()
        .map(|record| PathBuf::from(record.path))
        .collect();
    assert!(!worktrees.is_empty() && worktrees.iter().all(|path| path.is_dir()));
    // Without the user's go-ahead the store keeps refusing to delete it.
    assert!(world.store.delete_thread(&world.thread_id).await.is_err());

    world
        .engine
        .discard_thread_work(&world.thread_id)
        .await
        .unwrap();

    assert!(worktrees.iter().all(|path| !path.exists()));
    assert_eq!(
        world.engine.get_feature(&id).await.unwrap().status,
        FeatureStatus::Cancelled
    );
    assert_eq!(
        world.store.delete_thread(&world.thread_id).await.unwrap(),
        1
    );
}

#[tokio::test]
async fn ac_3_a_risk_promotes_a_small_task_once_per_brief_revision() {
    let world = world(
        Roles::new(vec![brief("small", &["schema_change"], json!([]))]),
        Some(PLANNED),
    )
    .await;
    let id = world.task().await;
    let size = world.engine.get_feature(&id).await.unwrap().size.unwrap();
    assert_eq!(size.suggested, Some(ScopeSizeInfo::Small));
    assert_eq!(size.effective, ScopeSizeInfo::Normal);
    assert_eq!(size.promotion_reasons, vec![ScopeRiskInfo::SchemaChange]);

    // Choosing small again does not get around it, nor records it twice.
    let params = |version| FeatureSetSizeParams {
        feature_id: id.clone(),
        brief_version: version,
        size: ScopeSizeInfo::Small,
    };
    assert!(matches!(
        world.engine.set_task_size(params(9)).await,
        Err(EngineError::BriefVersionStale(_))
    ));
    let chosen = world.engine.set_task_size(params(1)).await.unwrap();
    assert_eq!(chosen.size.unwrap().effective, ScopeSizeInfo::Normal);
    let promoted = world
        .store
        .list_feature_events(&id)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "task_size_promoted")
        .collect::<Vec<_>>();
    assert_eq!(promoted.len(), 1, "{promoted:?}");
    assert!(promoted[0].payload_json.contains("schema_change"));
    assert!(promoted[0].payload_json.contains("\"briefVersion\":1"));

    let started = world.engine.start_feature(&id).await.unwrap();
    assert_eq!(started.workflow.unwrap().name, "Mi flujo");
    world.pending(&id, &["brief_plan"]).await;
    assert!(world.roles.turns_of("developer").is_empty());
}

#[tokio::test]
async fn ac_10_a_pending_question_holds_the_start() {
    let question = json!([{ "id": "q1", "question": "Which?", "why": "It matters" }]);
    let world = world(Roles::new(vec![brief("small", &[], question)]), None).await;
    let id = world.task().await;
    assert!(matches!(
        world.engine.start_feature(&id).await,
        Err(EngineError::FeatureNotReady(_))
    ));
    assert!(world.roles.turns_of("developer").is_empty());
}

#[tokio::test]
async fn ac_4_one_decision_approves_brief_and_plan_and_each_changes_on_its_own() {
    let normal = brief("normal", &[], json!([]));
    let mut world = world(Roles::new(vec![normal.clone(), normal]), Some(PLANNED)).await;
    let id = world.task().await;
    world.engine.start_feature(&id).await.unwrap();
    let (first, _) = world.pending(&id, &["brief_plan"]).await;
    assert!(world.roles.turns_of("developer").is_empty());
    assert_eq!(world.roles.turns_of("architect").len(), 1);

    // A change to the plan keeps the brief.
    world
        .answer(&id, &first, "revise_plan", Some("one module only"))
        .await;
    let (second, _) = world.pending(&id, &["brief_plan"]).await;
    let architect = world.roles.turns_of("architect");
    assert_eq!(architect.len(), 2);
    assert!(architect[1].contains("one module only"));
    assert_eq!(
        world.engine.get_feature(&id).await.unwrap().brief_version,
        Some(1)
    );

    // A change to the brief keeps the plan while its scope is the same.
    world
        .answer(&id, &second, "revise_brief", Some("clearer summary"))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let third = loop {
        let detail = world.engine.get_feature(&id).await.unwrap();
        let pending = world
            .store
            .find_pending_task(&id, "brief_plan")
            .await
            .unwrap();
        if detail.brief_version == Some(2)
            && let Some(task) = pending
        {
            break task.id;
        }
        assert!(tokio::time::Instant::now() < deadline, "{detail:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(world.roles.turns_of("architect").len(), 2);
    assert!(world.roles.turns_of("developer").is_empty());

    // The same question is there after a restart, and answers it once.
    world.engine.shutdown().await;
    world.engine = engine_over(&world.store, &world.roles, world.dir.path());
    world.engine.resume_all_on_startup().await.unwrap();
    assert_eq!(world.pending(&id, &["brief_plan"]).await.0, third);
    assert_eq!(world.store.count_pending_human_tasks(&id).await.unwrap(), 1);

    // Neither an answered question nor the brief it showed authorize anything now.
    for stale in [&first, &second] {
        let response = HumanTaskResponse {
            selected_option: Some("approve".to_owned()),
            text: None,
            data: None,
        };
        assert!(
            world
                .store
                .respond_human_task(stale, response, None)
                .await
                .is_err()
        );
    }
    assert!(
        world
            .store
            .approve_brief_with_plan(&id, 1, &[])
            .await
            .is_err()
    );
    assert!(world.engine.brief_approve(&id, 2).await.is_err());
    assert!(world.roles.turns_of("developer").is_empty());

    world.answer(&id, &third, "approve", None).await;
    let (delivery, _) = world.pending(&id, &["delivery_approval"]).await;
    assert!(
        world
            .store
            .find_pending_task(&id, "plan_approval")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(world.remote_branches(), "");
    world.answer(&id, &delivery, "approve", None).await;
    world.completed(&id).await;
}

#[tokio::test]
async fn ac_1_the_workflow_is_fixed_when_the_task_starts() {
    let mut world = world(
        Roles::new(vec![brief("normal", &[], json!([])); 3]),
        Some(PLANNED),
    )
    .await;
    let id = world.task().await;
    let own = world.task().await;
    let later = world.task().await;
    world.engine.start_feature(&id).await.unwrap();
    let snapshot = world
        .store
        .get_feature_workflow(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.name, "Mi flujo");
    assert!(snapshot.model_json.contains("project-model"));

    // A workflow of the task wins over the one of the project.
    world.engine.brief_approve(&own, 1).await.unwrap();
    world
        .engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: own.clone(),
            yaml: None,
            template_id: Some("completo".to_owned()),
            draft_revision: None,
        })
        .await
        .unwrap();
    let started = world.engine.start_feature(&own).await.unwrap();
    assert_ne!(started.workflow.unwrap().name, "Mi flujo");

    let renamed = PLANNED
        .replace("Mi flujo", "Otro")
        .replace("project-model", "other");
    set_workflow(&world.store, &world.project_id, Some(&renamed)).await;
    assert!(matches!(
        world
            .engine
            .apply_workflow(FeatureApplyWorkflowParams {
                feature_id: id.clone(),
                yaml: Some(renamed),
                template_id: None,
                draft_revision: None,
            })
            .await,
        Err(EngineError::InvalidState(_))
    ));
    // A task that had not started takes the new one.
    let inherited = world.engine.start_feature(&later).await.unwrap();
    assert_eq!(inherited.workflow.unwrap().name, "Otro");
    world.engine.start_feature(&id).await.unwrap();
    world.engine.shutdown().await;
    world.engine = engine_over(&world.store, &world.roles, world.dir.path());
    world.engine.resume_all_on_startup().await.unwrap();
    let kept = world
        .store
        .get_feature_workflow(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.yaml, snapshot.yaml);
    assert_eq!(kept.model_json, snapshot.model_json);
}

#[tokio::test]
async fn ac_9_an_old_brief_in_an_unconfigured_project_starts_completo() {
    let mut old = brief("normal", &[], json!([]));
    for field in ["suggestedSize", "sizeReason", "scopeRisks"] {
        old.as_object_mut().unwrap().remove(field);
    }
    let world = world(Roles::new(vec![old]), None).await;
    let id = world.task().await;
    assert!(world.engine.get_feature(&id).await.unwrap().size.is_none());
    world.engine.brief_approve(&id, 1).await.unwrap();
    let started = world.engine.start_feature(&id).await.unwrap();
    assert_eq!(started.workflow.unwrap().name, "Completo");
}

#[tokio::test]
async fn ac_8_confirming_the_split_replaces_the_task_without_starting_it() {
    let world = world(Roles::new(vec![brief("large", &[], json!([]))]), None).await;
    let id = world.task().await;
    world
        .engine
        .propose_split(&world.thread_id, &id, None)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while world
        .store
        .latest_thread_backlog(&world.thread_id)
        .await
        .unwrap()
        .is_none()
    {
        assert!(tokio::time::Instant::now() < deadline, "no backlog");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let asked = world.roles.turns_of("orchestrator");
    assert!(asked[0].contains("Add a file") && asked[0].contains("`stub-test`"));
    let detail = world.engine.get_feature(&id).await.unwrap();
    assert!(detail.size.unwrap().split_requested);

    let backlog = world
        .engine
        .approve_thread_backlog(&world.thread_id, 1)
        .await
        .unwrap();
    let original = world.engine.get_feature(&id).await.unwrap();
    assert_eq!(original.status, FeatureStatus::Cancelled);
    assert!(
        world
            .store
            .get_feature(&id)
            .await
            .unwrap()
            .workflow_started_at
            .is_none()
    );
    assert_eq!(backlog.items.len(), 1);
    assert_ne!(backlog.items[0].feature_id.as_deref(), Some(id.as_str()));
}

#[tokio::test]
async fn ac_8_a_large_task_can_go_on_as_a_normal_one() {
    let world = world(
        Roles::new(vec![brief("large", &[], json!([]))]),
        Some(PLANNED),
    )
    .await;
    let id = world.task().await;
    world.engine.start_feature(&id).await.unwrap();
    world.pending(&id, &["brief_plan"]).await;
}

#[tokio::test]
async fn ac_4_without_a_planner_the_plan_comes_from_the_brief() {
    let unplanned = PLANNED
        .replace(
            "  - id: architect\n    name: Architect\n    provider: claude\n    permissions: read\n    responsibility: Plan the work.\n    deliverable: plan\n",
            "",
        )
        .replace(
            "  - id: architect\n    agent: architect\n  - id: plan_approval\n    approval: plan\n",
            "",
        );
    assert!(!unplanned.contains("architect"));
    let world = world(
        Roles::new(vec![brief("normal", &[], json!([]))]),
        Some(&unplanned),
    )
    .await;
    let id = world.task().await;
    world.engine.start_feature(&id).await.unwrap();
    let (first, _) = world.pending(&id, &["brief_plan"]).await;
    let plan = world.store.latest_feature_plan(&id).await.unwrap().unwrap();
    assert!(plan.plan_json.contains("Add a file"));
    assert!(world.roles.turns_of("developer").is_empty());

    world
        .answer(&id, &first, "revise_plan", Some("one module only"))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let second = loop {
        let pending = world
            .store
            .find_pending_task(&id, "brief_plan")
            .await
            .unwrap();
        if let Some(task) = pending.filter(|task| task.id != first) {
            break task.id;
        }
        assert!(tokio::time::Instant::now() < deadline, "no second plan");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let plan = world.store.latest_feature_plan(&id).await.unwrap().unwrap();
    assert!(plan.plan_json.contains("one module only"));
    world.answer(&id, &second, "approve", None).await;
    world.pending(&id, &["delivery_approval"]).await;
    assert_eq!(world.roles.turns_of("developer").len(), 1);
}

#[tokio::test]
async fn ac_10_a_criterion_that_needs_the_app_leaves_the_short_route() {
    let mut served = brief("small", &[], json!([]));
    served["acceptanceCriteria"][0]["verification"] = json!("playwright");
    let world = world(Roles::new(vec![served]), Some(PLANNED)).await;
    let id = world.task().await;
    let chosen = world
        .engine
        .set_task_size(FeatureSetSizeParams {
            feature_id: id.clone(),
            brief_version: 1,
            size: ScopeSizeInfo::Small,
        })
        .await
        .unwrap();
    let size = chosen.size.unwrap();
    assert_eq!(size.effective, ScopeSizeInfo::Normal);
    assert_eq!(
        size.promotion_reasons,
        vec![ScopeRiskInfo::ServicesRequired]
    );

    let started = world.engine.start_feature(&id).await.unwrap();
    assert_eq!(started.workflow.unwrap().name, "Mi flujo");
    assert!(started.brief_approved_version.is_none());
    world.pending(&id, &["brief_plan"]).await;
    assert!(world.roles.turns_of("developer").is_empty());
    let events = world.store.list_feature_events(&id).await.unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "task_size_promoted" && event.payload_json.contains("services_required")
    }));
}

async fn wait_for_version(world: &World, version: i64) -> store::BacklogRecord {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(record) = world
            .store
            .latest_thread_backlog(&world.thread_id)
            .await
            .unwrap()
            && record.version >= version
            && !world
                .engine
                .thread_backlog_versions(&world.thread_id)
                .await
                .unwrap()
                .running
        {
            return record;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no version {version}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_plan_goes_from_understanding_to_workflow_to_detailed_tasks() {
    let understanding = json!({
        "summary": "Hours report", "stages": [], "tasks": [],
        "understanding": { "goal": "Report hours", "scope": ["a screen"],
                           "outOfScope": ["export"], "assumptions": [] }
    });
    let workflow = json!({
        "summary": "", "stages": [], "tasks": [],
        "workflow": { "route": "full", "reason": "The project workflow fits",
                      "steps": [] }
    });
    let tasks = json!({
        "summary": "One task", "stages": [],
        "tasks": [{
            "key": "one", "title": "Report screen", "summary": "Add a file",
            "criteria": ["The file passes `stub-test`"],
            "zones": [{ "repo": "app", "paths": ["src"] }],
            "dependsOn": [], "size": "small", "stage": "",
            "developerPlan": ["Create src/report.rs", "Run stub-test"]
        }]
    });
    let world = world(
        Roles::with_orchestrator(vec![], Some(vec![understanding, workflow, tasks])),
        None,
    )
    .await;

    world
        .engine
        .propose_backlog(&world.thread_id, None)
        .await
        .unwrap();
    wait_for_version(&world, 1).await;
    let first = world
        .engine
        .thread_backlog(&world.thread_id)
        .await
        .unwrap()
        .backlog
        .unwrap();
    assert_eq!(first.phase, protocol::BacklogPhase::Understanding);
    assert!(first.items.is_empty());
    assert_eq!(first.understanding.unwrap().goal, "Report hours");

    // Confirming what was understood does not create tasks: the workflow is next.
    let second = world
        .engine
        .approve_thread_backlog(&world.thread_id, 1)
        .await
        .unwrap();
    assert_eq!(second.phase, protocol::BacklogPhase::Workflow);
    assert!(second.approved_at.is_none());
    // The orchestrator answers in a version after the one that moved on.
    wait_for_version(&world, 3).await;

    let third = world
        .engine
        .approve_thread_backlog(&world.thread_id, 3)
        .await
        .unwrap();
    assert_eq!(third.phase, protocol::BacklogPhase::Tasks);
    wait_for_version(&world, 5).await;
    let tasks = world
        .engine
        .thread_backlog(&world.thread_id)
        .await
        .unwrap()
        .backlog
        .unwrap();
    assert_eq!(tasks.phase, protocol::BacklogPhase::Tasks);
    assert_eq!(tasks.items[0].developer_plan.len(), 2);
    assert_eq!(tasks.understanding.as_ref().unwrap().goal, "Report hours");
    assert!(
        world
            .store
            .get_thread(&world.thread_id)
            .await
            .unwrap()
            .feature_ids
            .is_empty()
    );

    // The task works on what was confirmed: its brief carries the Features
    // Plan and the steps for the developer of the Technical Plan.
    let approved = world
        .engine
        .approve_thread_backlog(&world.thread_id, tasks.version)
        .await
        .unwrap();
    let feature_id = approved.items[0].feature_id.clone().unwrap();
    let brief = world
        .engine
        .get_brief(&feature_id, None)
        .await
        .unwrap()
        .brief;
    assert_eq!(brief.features_plan.unwrap().goal, "Report hours");
    assert_eq!(
        brief.developer_plan,
        vec![
            "Create src/report.rs".to_owned(),
            "Run stub-test".to_owned()
        ]
    );

    // The confirmed plan still shows the workflow it runs.
    let versions = world
        .engine
        .thread_backlog_versions(&world.thread_id)
        .await
        .unwrap();
    let confirmed = versions.versions.last().unwrap();
    assert!(confirmed.approved_at.is_some());
    assert!(!confirmed.workflow_steps.is_empty());
}

#[tokio::test]
async fn the_team_plans_assigns_and_plays_each_task_with_its_rule_layers() {
    let tasks = json!({
        "summary": "One task", "stages": [],
        "tasks": [{
            "key": "one", "title": "Report screen", "summary": "Add a file",
            "criteria": ["The file passes `stub-test`"],
            "zones": [{ "repo": "app", "paths": ["src"] }],
            "dependsOn": [], "size": "small", "stage": "",
            "developerPlan": ["Create src/report.rs"]
        }, {
            "key": "two", "title": "Report link", "summary": "Link it",
            "criteria": ["The link passes `stub-test`"],
            "zones": [{ "repo": "app", "paths": ["web"] }],
            "dependsOn": [], "size": "small", "stage": "",
            "developerPlan": ["Add the link"]
        }]
    });
    let world = world(Roles::with_orchestrator(vec![], Some(vec![tasks])), None).await;
    let team = world
        .store
        .list_workspace_agents(&world.workspace_id)
        .await
        .unwrap();
    let first_dev = team
        .iter()
        .find(|agent| agent.role == "dev")
        .unwrap()
        .clone();
    let bruno = world
        .store
        .save_workspace_agent(
            &world.workspace_id,
            store::TeamAgentInput {
                id: None,
                name: "Bruno".to_owned(),
                role: "dev".to_owned(),
                specialty: "backend".to_owned(),
                rules: vec!["Bruno's own rule".to_owned()],
                model_chain: vec![store::ModelRefRecord {
                    provider: "claude".to_owned(),
                    model: Some("bruno-model".to_owned()),
                }],
            },
        )
        .await
        .unwrap();
    world
        .store
        .set_project_agent_rules(&world.project_id, &bruno.id, &["Project rule".to_owned()])
        .await
        .unwrap();

    world
        .engine
        .propose_backlog(&world.thread_id, None)
        .await
        .unwrap();
    let record = wait_for_version(&world, 1).await;
    // A small clear request skips to the tasks; the devs were offered to it.
    assert!(
        world
            .roles
            .turns_of("orchestrator")
            .iter()
            .any(|prompt| prompt.contains("Devs of the team") && prompt.contains("Bruno"))
    );
    let plan = world
        .engine
        .thread_backlog(&world.thread_id)
        .await
        .unwrap()
        .backlog
        .unwrap();
    // Kern balanced the tasks the planner left without a dev.
    let assignees: Vec<_> = plan
        .items
        .iter()
        .map(|item| item.assignee.clone().unwrap())
        .collect();
    assert_eq!(assignees, [first_dev.id.clone(), bruno.id.clone()]);
    assert_eq!(plan.team.len(), 4);
    assert_eq!(
        plan.delivery,
        protocol::DeliveryMode::PerTask,
        "a new plan gives each task its pull request"
    );

    let reassigned = world
        .engine
        .assign_thread_plan_task(protocol::ThreadPlanAssignParams {
            thread_id: world.thread_id.clone(),
            version: u32::try_from(record.version).unwrap(),
            key: "one".to_owned(),
            assignee: bruno.id.clone(),
        })
        .await
        .unwrap();
    let changed = world
        .engine
        .set_thread_plan_agent(protocol::ThreadPlanAgentParams {
            thread_id: world.thread_id.clone(),
            version: reassigned.version,
            agent_id: bruno.id.clone(),
            model_chain: vec![],
            rules: vec!["Session rule".to_owned()],
        })
        .await
        .unwrap();
    let shown = changed
        .team
        .iter()
        .find(|agent| agent.id == bruno.id)
        .unwrap();
    assert_eq!(shown.project_rules, ["Project rule"]);
    assert_eq!(shown.session_rules, ["Session rule"]);
    assert!(!shown.models_changed);

    let approved = world
        .engine
        .approve_thread_backlog(&world.thread_id, changed.version)
        .await
        .unwrap();
    let feature_id = approved
        .items
        .iter()
        .find(|item| item.key == "one")
        .and_then(|item| item.feature_id.clone())
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let snapshot = loop {
        if let Some(snapshot) = world.store.get_feature_workflow(&feature_id).await.unwrap() {
            break snapshot;
        }
        assert!(tokio::time::Instant::now() < deadline, "never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let workflow: Value = serde_json::from_str(&snapshot.model_json).unwrap();
    let agent = |id: &str| {
        workflow["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["id"] == id)
            .unwrap()
            .clone()
    };
    let developer = agent("developer");
    assert_eq!(developer["teamAgentId"], json!(bruno.id));
    assert_eq!(developer["name"], "Bruno");
    assert_eq!(developer["model"], "bruno-model");
    assert_eq!(developer["rules"], json!(["Bruno's own rule"]));
    assert_eq!(developer["projectRules"], json!(["Project rule"]));
    assert_eq!(developer["sessionRules"], json!(["Session rule"]));
    // Another dev reviews it.
    assert_eq!(agent("reviewer")["teamAgentId"], json!(first_dev.id));
    world.engine.shutdown().await;
}
