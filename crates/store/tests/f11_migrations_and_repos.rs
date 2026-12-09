#![allow(clippy::unwrap_used, clippy::expect_used)]

use kern_core::{FeatureStatus, HumanTaskKind, HumanTaskStatus};
use store::{
    AttachmentKind, ChatMessageRole, ChatMessageState, ChatPermission, ChatStatus, NewChat,
    NewFeatureAttachment, NewHumanTask, NewRepository, NewWorkspace, RepoCommands, RepoStack,
    StepStatus, Store, StoreError, UpsertFeatureDelivery, UpsertFeatureStep, UpsertFeatureWorktree,
    WorktreeState,
};

async fn setup_store_with_feature() -> (tempfile::TempDir, Store, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F11 WS".to_owned(),
            root_path: None,
            repositories: vec![NewRepository {
                name: "api".to_owned(),
                path: "/tmp/api".to_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let repo_id = ws.repositories[0].id.clone();
    let (feature, _) = store
        .create_running_feature_at(
            &ws.workspace.id,
            "Feature X",
            "desc",
            "setter",
            1_700_000_000_000,
        )
        .await
        .unwrap();
    (dir, store, ws.workspace.id, repo_id, feature.id)
}

#[tokio::test]
async fn worktrees_and_deliveries_upsert_idempotently_and_cancel_human_task_resolves_wait() {
    let (_dir, store, _ws_id, repo_id, feature_id) = setup_store_with_feature().await;

    // 1. Worktree upsert is idempotent by (feature_id, repo_id).
    let wt1 = store
        .upsert_feature_worktree(UpsertFeatureWorktree {
            feature_id: feature_id.clone(),
            repo_id: repo_id.clone(),
            path: "/tmp/wt/api".to_owned(),
            branch: "kern/feat-001-x".to_owned(),
            base_branch: "main".to_owned(),
            base_sha: "abc123".to_owned(),
            manifest_fingerprint: "fp1".to_owned(),
            state: WorktreeState::Active,
        })
        .await
        .unwrap();
    let wt2 = store
        .upsert_feature_worktree(UpsertFeatureWorktree {
            feature_id: feature_id.clone(),
            repo_id: repo_id.clone(),
            path: "/tmp/wt/api".to_owned(),
            branch: "kern/feat-001-x".to_owned(),
            base_branch: "main".to_owned(),
            base_sha: "abc123".to_owned(),
            manifest_fingerprint: "fp2".to_owned(),
            state: WorktreeState::Kept,
        })
        .await
        .unwrap();
    assert_eq!(wt1.id, wt2.id);
    assert_eq!(wt2.manifest_fingerprint, "fp2");
    assert_eq!(wt2.state, WorktreeState::Kept);
    assert_eq!(
        store
            .list_feature_worktrees(&feature_id)
            .await
            .unwrap()
            .len(),
        1
    );

    // 2. Delivery upsert is idempotent by (feature_id, repo_id, step_key) and preserves earlier columns.
    let d1 = store
        .upsert_feature_delivery(UpsertFeatureDelivery {
            feature_id: feature_id.clone(),
            repo_id: repo_id.clone(),
            step_key: "commit/1".to_owned(),
            commit_message: Some("feat: x".to_owned()),
            pr_title: Some("Add X".to_owned()),
            pr_body: Some("Body".to_owned()),
            commit_sha: Some("sha111".to_owned()),
            pushed_sha: None,
            pr_number: None,
            pr_url: None,
            stage: "committed".to_owned(),
        })
        .await
        .unwrap();
    let d2 = store
        .upsert_feature_delivery(UpsertFeatureDelivery {
            feature_id: feature_id.clone(),
            repo_id: repo_id.clone(),
            step_key: "commit/1".to_owned(),
            commit_message: None,
            pr_title: None,
            pr_body: None,
            commit_sha: None,
            pushed_sha: Some("sha111".to_owned()),
            pr_number: Some(42),
            pr_url: Some("https://github.com/org/api/pull/42".to_owned()),
            stage: "pr_opened".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(d1.id, d2.id);
    assert_eq!(d2.commit_sha.as_deref(), Some("sha111"));
    assert_eq!(d2.pr_number, Some(42));
    assert_eq!(d2.stage, "pr_opened");

    // 3. cancel_human_task cancels pending task and transitions feature back to running when last pending.
    let created = store
        .create_human_task(
            NewHumanTask {
                feature_id: feature_id.clone(),
                step: "brief".to_owned(),
                kind: HumanTaskKind::Approval,
                title: "Approve brief".to_owned(),
                instructions_md: "Review".to_owned(),
                options: vec![],
                expected_response: "approve".to_owned(),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(created.feature.status, "waiting_for_user");

    let found = store.find_pending_task(&feature_id, "brief").await.unwrap();
    assert_eq!(
        found.as_ref().map(|t| t.id.as_str()),
        Some(created.task.id.as_str())
    );

    let cancelled = store
        .cancel_human_task(&created.task.id, None)
        .await
        .unwrap();
    assert_eq!(cancelled.task.status, HumanTaskStatus::Cancelled);
    assert_eq!(cancelled.feature_status, FeatureStatus::Running);
    assert_eq!(cancelled.remaining_pending_tasks, 0);

    // Cancelling again fails with InvalidState.
    let err = store
        .cancel_human_task(&created.task.id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidState(_)));
}

#[tokio::test]
async fn chats_pagination_and_queued_messages_work_cleanly() {
    let (_dir, store, ws_id, repo_id, _feature_id) = setup_store_with_feature().await;

    let chat = store
        .create_chat(NewChat {
            id: None,
            workspace_id: Some(ws_id.clone()),
            repo_id: Some(repo_id),
            provider: "fake".to_owned(),
            model: None,
            effort: Some("high".to_owned()),
            permission: ChatPermission::ReadOnly,
            title: "Test Chat".to_owned(),
            working_dir: "/tmp/api".to_owned(),
            worktree_branch: None,
        })
        .await
        .unwrap();
    assert_eq!(chat.effort.as_deref(), Some("high"));

    for i in 1..=7 {
        store
            .append_chat_message(
                &chat.id,
                ChatMessageRole::User,
                &format!("msg-{i}"),
                if i >= 6 {
                    ChatMessageState::Queued
                } else {
                    ChatMessageState::Final
                },
                None,
            )
            .await
            .unwrap();
    }

    // Page 1 (newest 3): seq 5, 6, 7 in ascending order.
    let p1 = store
        .list_chat_messages_page(&chat.id, None, 3)
        .await
        .unwrap();
    assert_eq!(
        p1.messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        vec![5, 6, 7]
    );
    assert_eq!(p1.next_before_seq, Some(5));

    // Page 2 (beforeSeq 5, limit 3): seq 2, 3, 4.
    let p2 = store
        .list_chat_messages_page(&chat.id, p1.next_before_seq, 3)
        .await
        .unwrap();
    assert_eq!(
        p2.messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        vec![2, 3, 4]
    );
    assert_eq!(p2.next_before_seq, Some(2));

    // Page 3 (beforeSeq 2, limit 3): seq 1, no next page.
    let p3 = store
        .list_chat_messages_page(&chat.id, p2.next_before_seq, 3)
        .await
        .unwrap();
    assert_eq!(
        p3.messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        vec![1]
    );
    assert_eq!(p3.next_before_seq, None);

    // Queued messages can be listed and marked sent.
    let queued = store.list_queued_chat_messages(&chat.id).await.unwrap();
    assert_eq!(queued.len(), 2);
    let ids: Vec<String> = queued.iter().map(|m| m.id.clone()).collect();
    store.mark_chat_messages_sent(&ids, "turn-9").await.unwrap();
    assert!(
        store
            .list_queued_chat_messages(&chat.id)
            .await
            .unwrap()
            .is_empty()
    );

    // Archive hides chat from default list.
    store
        .update_chat_status(&chat.id, ChatStatus::Archived)
        .await
        .unwrap();
    assert!(
        store
            .list_chats(Some(&ws_id), false)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.list_chats(Some(&ws_id), true).await.unwrap().len(), 1);
}

#[tokio::test]
async fn engine_state_steps_cycles_sessions_briefs_and_attachments() {
    let (_dir, store, _ws_id, repo_id, feature_id) = setup_store_with_feature().await;

    store
        .add_feature_attachments(
            &feature_id,
            &[NewFeatureAttachment {
                kind: AttachmentKind::File,
                name: "spec.md".to_owned(),
                location: "/tmp/spec.md".to_owned(),
            }],
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .list_feature_attachments(&feature_id)
            .await
            .unwrap()
            .len(),
        1
    );

    store
        .save_feature_workflow(&feature_id, "Completo", "builtin", "name: Completo", "{}")
        .await
        .unwrap();
    assert_eq!(
        store
            .get_feature_workflow(&feature_id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Completo"
    );

    let s1 = store
        .upsert_feature_step(UpsertFeatureStep {
            feature_id: feature_id.clone(),
            step_index: 2,
            step_id: "developer".to_owned(),
            cycle: 1,
            execution_key: String::new(),
            status: StepStatus::Running,
            output_json: None,
            findings_json: None,
        })
        .await
        .unwrap();
    let s1_done = store
        .upsert_feature_step(UpsertFeatureStep {
            feature_id: feature_id.clone(),
            step_index: 2,
            step_id: "developer".to_owned(),
            cycle: 1,
            execution_key: String::new(),
            status: StepStatus::Done,
            output_json: Some(r#"{"ok":true}"#.to_owned()),
            findings_json: None,
        })
        .await
        .unwrap();
    assert_eq!(s1.id, s1_done.id);
    assert_eq!(s1_done.status, StepStatus::Done);

    assert_eq!(
        store
            .increment_step_cycle(&feature_id, "checks")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .increment_step_cycle(&feature_id, "checks")
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .get_step_cycles(&feature_id)
            .await
            .unwrap()
            .get("checks"),
        Some(&2)
    );

    let sess1 = store
        .upsert_agent_session(
            &feature_id,
            "developer",
            "dev",
            &repo_id,
            "fake",
            "s-1",
            "open",
        )
        .await
        .unwrap();
    let sess2 = store
        .upsert_agent_session(
            &feature_id,
            "developer",
            "dev",
            &repo_id,
            "fake",
            "s-2",
            "open",
        )
        .await
        .unwrap();
    assert_eq!(sess1.id, sess2.id);
    assert_eq!(sess2.session_id, "s-2");

    let b1 = store
        .create_feature_brief(&feature_id, r#"{"v":1}"#)
        .await
        .unwrap();
    let b2 = store
        .create_feature_brief(&feature_id, r#"{"v":2}"#)
        .await
        .unwrap();
    assert_eq!(b1.version, 1);
    assert_eq!(b2.version, 2);

    // Approving stale version fails.
    assert!(matches!(
        store.approve_feature_brief(&feature_id, 1).await,
        Err(StoreError::BriefVersionStale(_))
    ));
    let approved = store.approve_feature_brief(&feature_id, 2).await.unwrap();
    assert!(approved.approved_at.is_some());
}

#[tokio::test]
async fn brief_review_task_is_not_opened_once_the_version_is_settled() {
    let (_dir, store, _ws, _repo, feature_id) = setup_store_with_feature().await;
    let review = |version: u32| {
        let store = store.clone();
        let feature_id = feature_id.clone();
        async move {
            store
                .create_brief_review_task(
                    NewHumanTask {
                        feature_id,
                        step: "brief".to_owned(),
                        kind: HumanTaskKind::Approval,
                        title: format!("Aprobar brief (v{version})"),
                        instructions_md: "Resumen".to_owned(),
                        options: vec![],
                        expected_response: "Aprobar".to_owned(),
                    },
                    &format!("approval:brief:{version}"),
                    version,
                    None,
                )
                .await
                .unwrap()
        }
    };
    store
        .create_feature_brief(&feature_id, r#"{"summary":"v1"}"#)
        .await
        .unwrap();
    assert!(review(1).await.is_some());

    let adjustment = store
        .accept_brief_adjustment(&feature_id, "make it smaller", None, None)
        .await
        .unwrap();
    assert!(review(1).await.is_none(), "an adjustment is pending");
    store
        .publish_brief_version(
            &feature_id,
            r#"{"summary":"v2"}"#,
            Some(&adjustment.message.id),
        )
        .await
        .unwrap();
    assert!(review(1).await.is_none(), "version 1 was replaced");

    store
        .approve_brief_for_start(&feature_id, 2, None)
        .await
        .unwrap();
    assert!(review(2).await.is_none(), "version 2 is already approved");
    assert!(
        store
            .find_pending_task(&feature_id, "brief")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn brief_adjustment_start_gate_and_logical_task_are_idempotent() {
    let (_dir, store, _ws, _repo, feature_id) = setup_store_with_feature().await;
    store
        .create_feature_brief(&feature_id, r#"{"summary":"v1"}"#)
        .await
        .unwrap();
    let adjustment = store
        .accept_brief_adjustment(&feature_id, "make it smaller", None, None)
        .await
        .unwrap();
    assert!(!adjustment.already_recorded);
    let pending = store
        .pending_brief_adjustment(&feature_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending.id, adjustment.message.id);

    let stale = store
        .approve_brief_for_start(&feature_id, 1, None)
        .await
        .unwrap_err();
    assert!(matches!(stale, StoreError::BriefVersionStale(_)));

    let published = store
        .publish_brief_version(&feature_id, r#"{"summary":"v2"}"#, Some(&pending.id))
        .await
        .unwrap();
    assert!(published.created);
    assert_eq!(published.brief.version, 2);
    let replay = store
        .publish_brief_version(&feature_id, r#"{"summary":"ignored"}"#, Some(&pending.id))
        .await
        .unwrap();
    assert!(!replay.created);
    assert_eq!(replay.brief.version, 2);
    assert!(
        store
            .pending_brief_adjustment(&feature_id)
            .await
            .unwrap()
            .is_none()
    );

    let approved = store
        .approve_brief_for_start(&feature_id, 2, None)
        .await
        .unwrap();
    let again = store
        .approve_brief_for_start(&feature_id, 2, None)
        .await
        .unwrap();
    assert_eq!(approved.brief.approved_at, again.brief.approved_at);
    assert!(approved.opened_workflow_task.is_some());
    assert!(again.opened_workflow_task.is_none());
    assert_eq!(
        store
            .find_pending_task(&feature_id, "workflow")
            .await
            .unwrap()
            .map(|task| task.id),
        approved.opened_workflow_task.map(|task| task.id)
    );

    let prelude = UpsertFeatureStep {
        feature_id: feature_id.clone(),
        step_index: 0,
        step_id: "setter".to_owned(),
        cycle: 1,
        execution_key: String::new(),
        status: StepStatus::Done,
        output_json: Some(r#"{"first":true}"#.to_owned()),
        findings_json: None,
    };
    let started = store
        .enable_workflow_execution(
            &feature_id,
            &store::StartWorkflow {
                prelude_steps: vec![prelude],
                ..store::StartWorkflow::default()
            },
            None,
        )
        .await
        .unwrap();
    assert!(started.newly_started);
    assert!(started.feature.workflow_started_at.is_some());
    assert!(started.resolved_task.is_some());
    let repeated = store
        .enable_workflow_execution(
            &feature_id,
            &store::StartWorkflow {
                prelude_steps: vec![UpsertFeatureStep {
                    feature_id: feature_id.clone(),
                    step_index: 0,
                    step_id: "setter".to_owned(),
                    cycle: 1,
                    execution_key: String::new(),
                    status: StepStatus::Done,
                    output_json: Some(r#"{"second":true}"#.to_owned()),
                    findings_json: None,
                }],
                ..store::StartWorkflow::default()
            },
            None,
        )
        .await
        .unwrap();
    assert!(!repeated.newly_started);
    assert!(repeated.resolved_task.is_none());
    let saved = store
        .get_feature_step(&feature_id, "setter", 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.output_json.as_deref(), Some(r#"{"first":true}"#));

    let task = || NewHumanTask {
        feature_id: feature_id.clone(),
        step: "plan".to_owned(),
        kind: HumanTaskKind::Approval,
        title: "Plan".to_owned(),
        instructions_md: "Review the plan".to_owned(),
        options: vec![],
        expected_response: "approve".to_owned(),
    };
    let first_task = store
        .create_human_task_with_key(task(), Some("approval:plan:1"), None)
        .await
        .unwrap();
    let second_task = store
        .create_human_task_with_key(task(), Some("approval:plan:1"), None)
        .await
        .unwrap();
    assert_eq!(first_task.task.id, second_task.task.id);
}

#[tokio::test]
async fn migration_0006_backfills_start_adjustments_and_keeps_completed_steps() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("fresh.db");
    drop(Store::open(&fresh).await.unwrap());
    sqlite3(&fresh, "PRAGMA wal_checkpoint(TRUNCATE);");

    let legacy = dir.path().join("legacy.db");
    let migrations = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for version in 1..=5 {
        let file = std::fs::read_dir(&migrations)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(&format!("{version:04}_")))
            })
            .unwrap();
        sqlite3(&legacy, &format!(".read {}", file.display()));
    }
    sqlite3(
        &legacy,
        "CREATE TABLE _sqlx_migrations (
            version BIGINT PRIMARY KEY NOT NULL,
            description TEXT NOT NULL,
            installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            success BOOLEAN NOT NULL,
            checksum BLOB NOT NULL,
            execution_time BIGINT NOT NULL
        );",
    );
    sqlite3(
        &legacy,
        &format!(
            "ATTACH '{}' AS fresh;
             INSERT INTO _sqlx_migrations
             SELECT * FROM fresh._sqlx_migrations WHERE version < 6;
             DETACH fresh;",
            fresh.display()
        ),
    );
    sqlite3(&legacy, "PRAGMA user_version = 5;");
    sqlite3(
        &legacy,
        "INSERT INTO workspaces (id, name, root_path, next_feature_seq, created_at, updated_at)
         VALUES ('ws', 'Legacy', NULL, 3, '2020-01-01T00:00:00.000Z', '2020-01-01T00:00:00.000Z');
         INSERT INTO features (
            id, workspace_id, readable_id, title, description, status, current_step, created_at, updated_at
         ) VALUES
            ('feat-step', 'ws', 'FEAT-1', 'Started', 'desc', 'running', 'developer',
             '2020-01-01T00:00:00.000Z', '2020-01-02T00:00:00.000Z'),
            ('feat-plain', 'ws', 'FEAT-2', 'Plain', 'desc', 'running', 'setter',
             '2020-01-01T00:00:00.000Z', '2020-01-03T00:00:00.000Z'),
            ('feat-done', 'ws', 'FEAT-3', 'Done', 'desc', 'completed', NULL,
             '2020-01-01T00:00:00.000Z', '2020-01-04T00:00:00.000Z');
         INSERT INTO feature_briefs (id, feature_id, version, brief_json, created_at, approved_at)
         VALUES
            ('b1', 'feat-step', 1, '{\"v\":1}', '2020-01-01T00:00:00.000Z', NULL),
            ('b2', 'feat-step', 2, '{\"v\":2}', '2020-01-01T00:00:01.000Z', NULL);
         INSERT INTO feature_brief_messages (id, feature_id, version, role, text, created_at)
         VALUES
            ('m1', 'feat-step', 1, 'user', 'first adjustment', '2020-01-01T00:00:00.000Z'),
            ('m2', 'feat-step', 2, 'user', 'still pending', '2020-01-01T00:00:02.000Z');
         INSERT INTO feature_steps (
            id, feature_id, step_index, step_id, cycle, status, output_json, findings_json, started_at, finished_at
         ) VALUES (
            'step-1', 'feat-step', 2, 'developer', 1, 'done',
            '{\"repos\":[{\"repoId\":\"repo-1\",\"repoName\":\"api\",\"finalText\":\"done\"}]}',
            NULL, '2020-01-02T00:00:00.000Z', '2020-01-02T00:00:01.000Z'
         );",
    );

    let store = Store::open(&legacy).await.unwrap();
    let stepped = store.get_feature("feat-step").await.unwrap();
    assert_eq!(
        stepped.workflow_started_at.as_deref(),
        Some("2020-01-02T00:00:00.000Z")
    );
    let plain = store.get_feature("feat-plain").await.unwrap();
    assert!(plain.workflow_started_at.is_none());
    let done = store.get_feature("feat-done").await.unwrap();
    assert_eq!(
        done.workflow_started_at.as_deref(),
        Some("2020-01-04T00:00:00.000Z")
    );
    let messages = store
        .list_feature_brief_messages("feat-step")
        .await
        .unwrap();
    let first = messages.iter().find(|message| message.id == "m1").unwrap();
    let second = messages.iter().find(|message| message.id == "m2").unwrap();
    assert_eq!(first.consumed_by_version, Some(2));
    assert_eq!(second.consumed_by_version, None);
    let step = store
        .get_feature_step("feat-step", "developer", 1)
        .await
        .unwrap()
        .unwrap();
    assert!(step.output_json.is_some());
    let turns = store
        .materialize_legacy_repo_turns("feat-step", "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].repo_id, "repo-1");
    assert_eq!(turns[0].status, store::RepoTurnStatus::Done);
    let again = store
        .materialize_legacy_repo_turns("feat-step", "developer", 1)
        .await
        .unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, turns[0].id);
}

fn sqlite3(db: &std::path::Path, sql: &str) {
    let output = std::process::Command::new("sqlite3")
        .arg(db)
        .arg(sql)
        .output()
        .expect("sqlite3");
    assert!(
        output.status.success(),
        "sqlite3 failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
