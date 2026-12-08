#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, BoxFuture, FakeProvider,
    PermissionMode, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::{CrashPoint, EngineConfig, EngineError, EngineHandle};
use git::GitConfig;
use kern_core::{HumanTaskKind, HumanTaskResponse};
use protocol::{FeatureApplyWorkflowParams, FeatureCreateParams, FeatureStatus};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};

#[derive(Clone)]
struct SpyProvider {
    inner: FakeProvider,
    requests: Arc<Mutex<Vec<SessionRequest>>>,
    turns: Arc<Mutex<Vec<TurnInput>>>,
}

impl SpyProvider {
    fn new(inner: FakeProvider) -> Self {
        Self {
            inner,
            requests: Arc::new(Mutex::new(Vec::new())),
            turns: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn session_requests(&self) -> Vec<SessionRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn turn_inputs(&self) -> Vec<TurnInput> {
        self.turns.lock().unwrap().clone()
    }
}

impl AgentProvider for SpyProvider {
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
        self.requests.lock().unwrap().push(request.clone());
        self.inner.open_session(request)
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        self.requests.lock().unwrap().push(request.clone());
        self.inner.resume_session(session_id, request)
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        self.turns.lock().unwrap().push(input.clone());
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

fn turn_jsonl_with_structured(output: Value) -> String {
    let ev = AgentEvent::TurnCompleted {
        session_id: "s-setter".to_owned(),
        final_text: output.to_string(),
        structured_output: Some(output),
    };
    serde_json::to_string(&ev).unwrap()
}

fn valid_brief(summary: &str, questions: Value) -> Value {
    json!({
        "affectedRepos": [
            {
                "repo": "api",
                "reason": "Needs new endpoint",
                "changes": ["Add /status route"]
            }
        ],
        "summary": summary,
        "useCases": [
            {
                "title": "Healthy response",
                "description": "Returns 200 OK",
                "edgeCase": false
            },
            {
                "title": "Degraded database",
                "description": "Returns 503 cleanly",
                "edgeCase": true
            }
        ],
        "acceptanceCriteria": [
            {
                "id": "AC-1",
                "statement": "GET /status returns 200 when healthy",
                "verification": "integration"
            }
        ],
        "questions": questions,
        "suggestedTemplate": "solo-back"
    })
}

async fn wait_for<F, Fut>(timeout: Duration, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if cond().await {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for condition"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn setter_complete_brief_questions_adjustment_approval_and_readonly_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("api");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Setter WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "api".to_owned(),
                path: repo_dir.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    // Turn 1: brief with 1 question.
    // Turn 2: brief after question answer (no questions -> approval task).
    // Turn 3: brief after user adjustment (`brief_message`).
    let turn1 = turn_jsonl_with_structured(valid_brief(
        "Initial summary with question",
        json!([{
            "id": "q1",
            "question": "Should /status require authentication?",
            "why": "Determines middleware placement",
            "options": ["public", "authenticated"]
        }]),
    ));
    let turn2 =
        turn_jsonl_with_structured(valid_brief("Clarified public /status endpoint", json!([])));
    let turn3 = turn_jsonl_with_structured(valid_brief(
        "Adjusted summary including latency metric",
        json!([]),
    ));

    let spy =
        SpyProvider::new(FakeProvider::from_jsonl_turns([turn1, turn2, turn3]).with_id("fake"));
    let providers = ProviderRegistry::new(vec![Arc::new(spy.clone())]);

    let mut cfg = EngineConfig::new(
        store.clone(),
        providers,
        GitConfig::new(dir.path().join("wt")),
    );
    cfg.setter_provider = Some("fake".to_owned());
    let engine = EngineHandle::new(cfg);

    let created = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Add status endpoint".to_owned(),
            description: "Expose a status endpoint".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    // Wait for v1 brief and Question Human Task.
    wait_for(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&created.id, Some(1))
            .await
            .unwrap()
            .is_some()
            && !store
                .list_inbox(store::InboxFilter {
                    workspace_id: None,
                    feature_id: Some(created.id.clone()),
                })
                .await
                .unwrap()
                .is_empty()
    })
    .await;

    // Verify Setter ALWAYS runs strictly ReadOnly with ZERO writable roots!
    let reqs = spy.session_requests();
    assert!(!reqs.is_empty());
    for req in &reqs {
        assert_eq!(req.permission_mode, PermissionMode::ReadOnly);
        assert!(req.writable_roots.is_empty());
        assert!(req.output_schema.is_some());
        assert!(
            req.instructions.contains("exactly one new Brief JSON"),
            "setter instructions must require a single revised brief"
        );
    }

    let inbox_v1 = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(created.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(inbox_v1.len(), 1);
    assert_eq!(inbox_v1[0].kind, HumanTaskKind::Question);

    // Answer the Setter's question -> generates brief v2 + Approval task.
    store
        .respond_human_task(
            &inbox_v1[0].id,
            HumanTaskResponse {
                selected_option: None,
                text: Some("Make it public".to_owned()),
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&created.id, &inbox_v1[0].id);

    wait_for(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&created.id, Some(2))
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&created.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;

    let v2_task = store
        .find_pending_task(&created.id, "brief")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(v2_task.kind, HumanTaskKind::Approval);

    // Send adjustment via `brief_message` -> cancels v2 approval task and creates v3!
    engine
        .brief_message(&created.id, "Also include latency metric".to_owned())
        .await
        .unwrap();

    wait_for(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&created.id, Some(3))
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&created.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;

    let cancelled_v2 = store.get_human_task(&v2_task.id).await.unwrap();
    assert_eq!(cancelled_v2.status, kern_core::HumanTaskStatus::Cancelled);

    let versions = engine.list_brief_versions(&created.id).await.unwrap();
    assert_eq!(versions.len(), 3);
    assert!(versions[2].brief.summary.contains("latency"));

    // Approving stale version 2 fails with BriefVersionStale.
    let stale_err = engine.brief_approve(&created.id, 2).await.unwrap_err();
    assert!(matches!(stale_err, EngineError::BriefVersionStale(_)));

    // Approving latest version 3 succeeds and opens `"workflow"` Human Task.
    let approved = engine.brief_approve(&created.id, 3).await.unwrap();
    assert!(approved.approved_at.is_some());

    let wf_task = store
        .find_pending_task(&created.id, "workflow")
        .await
        .unwrap()
        .expect("workflow Human Task should be open");
    assert_eq!(wf_task.kind, HumanTaskKind::Approval);

    // Verify all follow-up turns received the user feedback.
    let turns = spy.turn_inputs();
    assert_eq!(turns.len(), 3);
    assert!(turns[1].prompt.contains("Make it public"));
    assert!(turns[2].prompt.contains("Also include latency metric"));
}

#[tokio::test]
async fn setter_rejects_incomplete_brief_retries_once_and_blocks_on_second_failure() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("api");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Bad Setter WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "api".to_owned(),
                path: repo_dir.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    // Both initial attempt and repair retry return invalid JSON missing required fields / >2 questions.
    let bad1 = turn_jsonl_with_structured(json!({
        "summary": "Incomplete brief missing affectedRepos and acceptanceCriteria"
    }));
    let bad2 = turn_jsonl_with_structured(valid_brief(
        "Too many questions",
        json!([
            {"id": "q1", "question": "1?", "why": "a"},
            {"id": "q2", "question": "2?", "why": "b"},
            {"id": "q3", "question": "3?", "why": "c"}
        ]),
    ));

    let spy = SpyProvider::new(FakeProvider::from_jsonl_turns([bad1, bad2]).with_id("fake"));
    let providers = ProviderRegistry::new(vec![Arc::new(spy.clone())]);

    let mut cfg = EngineConfig::new(
        store.clone(),
        providers,
        GitConfig::new(dir.path().join("wt")),
    );
    cfg.setter_provider = Some("fake".to_owned());
    let engine = EngineHandle::new(cfg);

    let created = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Broken Setter".to_owned(),
            description: "Should fail schema validation".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_for(Duration::from_secs(5), || async {
        engine.get_feature(&created.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;

    // Retried exactly once (2 total turns).
    assert_eq!(spy.turn_inputs().len(), 2);

    let inbox = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(created.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].kind, HumanTaskKind::TechnicalBlock);
}

#[tokio::test]
async fn setter_adjustment_survives_restart_and_repeat_approve_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("api");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Restart Setter".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "api".to_owned(),
                path: repo_dir.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    let first = turn_jsonl_with_structured(valid_brief("Initial public summary", json!([])));
    let second = turn_jsonl_with_structured(valid_brief("Adjusted public summary", json!([])));
    let spy = SpyProvider::new(FakeProvider::from_jsonl_turns([first, second]).with_id("fake"));
    let providers = ProviderRegistry::new(vec![Arc::new(spy.clone())]);

    let crashed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers.clone(),
        GitConfig::new(dir.path().join("wt")),
    );
    cfg.setter_provider = Some("fake".to_owned());
    cfg.crash_hook = Some(Arc::new(move |point| {
        if matches!(point, CrashPoint::BeforeSetterFollowupTurn) {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        } else {
            false
        }
    }));
    let engine = EngineHandle::new(cfg);
    let created = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Restart brief".to_owned(),
            description: "Keep the accepted adjustment".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_for(Duration::from_secs(5), || async {
        store
            .find_pending_task(&created.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    engine
        .brief_message(&created.id, "Mention the public API".to_owned())
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || async {
        crashed.load(std::sync::atomic::Ordering::SeqCst)
    })
    .await;
    assert_eq!(
        engine.list_brief_versions(&created.id).await.unwrap().len(),
        1
    );
    assert!(
        store
            .pending_brief_adjustment(&created.id)
            .await
            .unwrap()
            .is_some()
    );
    drop(engine);

    let mut cfg_hold = EngineConfig::new(
        store.clone(),
        providers.clone(),
        GitConfig::new(dir.path().join("wt")),
    );
    cfg_hold.setter_provider = Some("fake".to_owned());
    cfg_hold.crash_hook = Some(Arc::new(|point| {
        matches!(point, CrashPoint::BeforeSetterFollowupTurn)
    }));
    let held = EngineHandle::new(cfg_hold);
    let stale = held.brief_approve(&created.id, 1).await.unwrap_err();
    assert!(matches!(stale, EngineError::BriefVersionStale(_)));
    drop(held);

    let mut cfg2 = EngineConfig::new(
        store.clone(),
        providers,
        GitConfig::new(dir.path().join("wt")),
    );
    cfg2.setter_provider = Some("fake".to_owned());
    let engine2 = EngineHandle::new(cfg2);
    engine2.resume_all_on_startup().await.unwrap();
    wait_for(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&created.id, Some(2))
            .await
            .unwrap()
            .is_some()
    })
    .await;
    assert!(
        store
            .pending_brief_adjustment(&created.id)
            .await
            .unwrap()
            .is_none()
    );
    let versions = engine2.list_brief_versions(&created.id).await.unwrap();
    assert_eq!(versions.len(), 2);
    let followup = spy.turn_inputs();
    assert_eq!(followup.len(), 2);
    assert!(followup[1].prompt.contains("Mention the public API"));
    assert!(followup[1].prompt.contains("Initial public summary"));

    let approved = engine2.brief_approve(&created.id, 2).await.unwrap();
    let again = engine2.brief_approve(&created.id, 2).await.unwrap();
    assert_eq!(approved.approved_at, again.approved_at);
    let workflow_tasks = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(created.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(workflow_tasks.len(), 1);
    assert_eq!(workflow_tasks[0].step, "workflow");
}

#[tokio::test]
async fn setter_approve_and_adjustment_cannot_both_win() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("api");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Race Setter".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "api".to_owned(),
                path: repo_dir.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let v1 = turn_jsonl_with_structured(valid_brief("Race summary", json!([])));
    let v2 = turn_jsonl_with_structured(valid_brief("Race summary revised", json!([])));
    let spy = SpyProvider::new(FakeProvider::from_jsonl_turns([v1, v2]).with_id("fake"));
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(spy)]),
        GitConfig::new(dir.path().join("wt")),
    );
    cfg.setter_provider = Some("fake".to_owned());
    let engine = EngineHandle::new(cfg);
    let created = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id,
            title: "Race brief".to_owned(),
            description: "Approve or adjust".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || async {
        store
            .find_pending_task(&created.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    let (approved, adjusted) = tokio::join!(
        engine.brief_approve(&created.id, 1),
        engine.brief_message(&created.id, "race adjustment".to_owned()),
    );
    match (approved, adjusted) {
        (Ok(version), Err(EngineError::InvalidState(_))) => {
            assert_eq!(version.version, 1);
            assert!(version.approved_at.is_some());
            assert!(
                store
                    .get_feature_brief(&created.id, Some(2))
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        (Err(EngineError::BriefVersionStale(_)), Ok(())) => {
            wait_for(Duration::from_secs(5), || async {
                store
                    .get_feature_brief(&created.id, Some(2))
                    .await
                    .unwrap()
                    .is_some()
            })
            .await;
            let current = store
                .get_feature_brief(&created.id, None)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(current.version, 2);
            assert!(current.approved_at.is_none());
        }
        (approved, adjusted) => panic!("unexpected race outcome: {approved:?} {adjusted:?}"),
    }
    let versions = engine.list_brief_versions(&created.id).await.unwrap();
    assert!(versions.len() <= 2);
}

#[tokio::test]
async fn a_task_created_from_a_thread_gives_its_conversation_to_the_setter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Thread WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![],
        })
        .await
        .unwrap();
    let chat = store
        .create_chat(store::NewChat {
            id: None,
            workspace_id: Some(ws.workspace.id.clone()),
            repo_id: None,
            provider: "fake".to_owned(),
            model: None,
            effort: None,
            permission: store::ChatPermission::ReadOnly,
            title: "Charla".to_owned(),
            working_dir: dir.path().to_string_lossy().into_owned(),
            worktree_branch: None,
        })
        .await
        .unwrap();
    store
        .append_chat_message(
            &chat.id,
            store::ChatMessageRole::User,
            "the status must include the queue, key hunter2-secret",
            store::ChatMessageState::Sent,
            None,
        )
        .await
        .unwrap();
    let thread = store.thread_of_chat(&chat.id).await.unwrap();

    let turn = turn_jsonl_with_structured(valid_brief("Status", json!([])));
    let spy = SpyProvider::new(FakeProvider::from_jsonl_turns([turn]).with_id("fake"));
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(spy.clone())]),
        GitConfig::new(dir.path().join("wt")),
    );
    cfg.setter_provider = Some("fake".to_owned());
    cfg.redactor = kern_core::RedactorBuilder::new()
        .add_secret("hunter2-secret")
        .build();
    let engine = EngineHandle::new(cfg);
    engine
        .create_feature_in(
            store::TaskTarget::Thread(&thread.id),
            FeatureCreateParams {
                workspace_id: ws.workspace.id.clone(),
                title: "Status".to_owned(),
                description: "Add it".to_owned(),
                attachments: None,
            },
        )
        .await
        .unwrap();

    wait_for(Duration::from_secs(5), || async {
        !spy.turn_inputs().is_empty()
    })
    .await;
    let prompt = format!("{:?}", spy.turn_inputs()[0]);
    assert!(prompt.contains("the status must include the queue"));
    assert!(!prompt.contains("hunter2-secret"));
}

#[tokio::test]
async fn a_task_only_works_on_the_repos_of_its_project() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let repo = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        store::NewRepository {
            name: name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            stack: store::RepoStack::Rust,
            package_manager: None,
            commands: store::RepoCommands::default(),
            port: None,
            env_files: vec![],
        }
    };
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Work".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![repo("api"), repo("payroll")],
        })
        .await
        .unwrap();
    let api = ws.repositories[0].id.clone();
    let project = store
        .create_project(&ws.workspace.id, "Api", None, Some(&[api]))
        .await
        .unwrap();

    let turn = turn_jsonl_with_structured(valid_brief("Status", json!([])));
    let spy = SpyProvider::new(FakeProvider::from_jsonl_turns([turn]).with_id("fake"));
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(spy.clone())]),
        GitConfig::new(dir.path().join("wt")),
    );
    cfg.setter_provider = Some("fake".to_owned());
    let engine = EngineHandle::new(cfg);
    let created = engine
        .create_feature_in(
            store::TaskTarget::Project(&project.id),
            FeatureCreateParams {
                workspace_id: ws.workspace.id.clone(),
                title: "Status".to_owned(),
                description: "Add it".to_owned(),
                attachments: None,
            },
        )
        .await
        .unwrap();
    wait_for(Duration::from_secs(5), || async {
        store
            .find_pending_task(&created.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let prompt = format!("{:?}", spy.turn_inputs()[0]);
    assert!(prompt.contains("- api (path:"));
    assert!(!prompt.contains("payroll"));
    assert_eq!(
        spy.session_requests()[0].working_dir,
        dir.path().join("api"),
        "the workspace root also holds the repos of other projects"
    );

    // The project drops the repo of an approved brief: the task does not start without it.
    engine.brief_approve(&created.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: created.id.clone(),
            yaml: None,
            template_id: Some("completo".to_owned()),
            draft_revision: None,
        })
        .await
        .unwrap();
    let no_repos = store::ProjectUpdate {
        repo_ids: Some(vec![]),
        ..store::ProjectUpdate::default()
    };
    store.update_project(&project.id, no_repos).await.unwrap();
    let refused = engine.start_feature(&created.id).await;
    assert!(
        matches!(&refused, Err(engine::EngineError::FeatureNotReady(reason)) if reason.contains("'api'")),
        "{refused:?}"
    );
}
