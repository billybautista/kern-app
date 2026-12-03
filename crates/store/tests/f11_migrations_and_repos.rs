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
            permission: ChatPermission::ReadOnly,
            title: "Test Chat".to_owned(),
            working_dir: "/tmp/api".to_owned(),
            worktree_branch: None,
        })
        .await
        .unwrap();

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
        Err(StoreError::InvalidState(_))
    ));
    let approved = store.approve_feature_brief(&feature_id, 2).await.unwrap();
    assert!(approved.approved_at.is_some());
}
