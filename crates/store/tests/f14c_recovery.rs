#![allow(clippy::unwrap_used, clippy::expect_used)]

use kern_core::{HumanTaskKind, HumanTaskOption, HumanTaskResponse};
use store::review_state::ExecutionCursorRecord;
use store::{
    BeginRepoTurn, BlockedResumePlan, FeatureTaskUpdate, NewFeatureTask, NewHumanTask,
    NewRepository, NewWorkspace, RepoCommands, RepoStack, RepoTurnRef, RepoTurnStatus,
    RepoTurnUpdate, ServicePermissionRecord, Store, TurnRecovery,
};

async fn store_with_feature() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "WS".to_owned(),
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
    let (feature, _) = store
        .create_running_feature_at(&ws.workspace.id, "F", "d", "developer", 1_700_000_000_000)
        .await
        .unwrap();
    (dir, store, feature.id)
}

fn turn<'a>(feature_id: &'a str) -> RepoTurnRef<'a> {
    RepoTurnRef {
        feature_id,
        step_id: "developer",
        cycle: 1,
        execution_key: "",
        repo_id: "api",
    }
}

async fn begin_turn(store: &Store, feature_id: &str) {
    store
        .ensure_repo_turn(BeginRepoTurn {
            feature_id: feature_id.to_owned(),
            step_id: "developer".to_owned(),
            cycle: 1,
            execution_key: String::new(),
            repo_id: "api".to_owned(),
            repo_name: "api".to_owned(),
            agent_id: "developer".to_owned(),
            permission: "write".to_owned(),
            prompt_text: "p".to_owned(),
        })
        .await
        .unwrap();
}

async fn only_turn(store: &Store, feature_id: &str) -> store::FeatureStepRepoTurnRecord {
    store
        .list_repo_turns(feature_id, "developer", 1)
        .await
        .unwrap()
        .remove(0)
}

#[tokio::test]
async fn a_crash_counts_towards_the_limit_and_a_pause_does_not() {
    let (_dir, store, feature) = store_with_feature().await;
    begin_turn(&store, &feature).await;
    for _ in 0..5 {
        store
            .update_repo_turn(&feature, "developer", 1, "", "api", RepoTurnUpdate::Running)
            .await
            .unwrap();
        store
            .update_repo_turn(
                &feature,
                "developer",
                1,
                "",
                "api",
                RepoTurnUpdate::Interrupted,
            )
            .await
            .unwrap();
        let outcome = store
            .recover_repo_turn(turn(&feature), false, 3)
            .await
            .unwrap();
        assert_eq!(outcome, TurnRecovery::Recovered { recoveries: 0 });
    }
    let stored = only_turn(&store, &feature).await;
    assert_eq!(stored.status, RepoTurnStatus::Pending);
    assert!(stored.interrupted);

    for expected in 1..=3 {
        let outcome = store
            .recover_repo_turn(turn(&feature), true, 3)
            .await
            .unwrap();
        assert_eq!(
            outcome,
            TurnRecovery::Recovered {
                recoveries: expected
            }
        );
    }
    let outcome = store
        .recover_repo_turn(turn(&feature), true, 3)
        .await
        .unwrap();
    assert_eq!(outcome, TurnRecovery::LimitReached { recoveries: 3 });
    assert_eq!(only_turn(&store, &feature).await.recoveries, 3);
}

#[tokio::test]
async fn a_finished_task_restarts_the_count_of_its_turn() {
    let (_dir, store, feature) = store_with_feature().await;
    begin_turn(&store, &feature).await;
    let task = NewFeatureTask {
        task_id: "t1".to_owned(),
        title: "t1".to_owned(),
        size: "normal".to_owned(),
    };
    store
        .sync_feature_tasks(&feature, "api", "developer", "plan", &[task])
        .await
        .unwrap();
    for _ in 0..2 {
        store
            .recover_repo_turn(turn(&feature), true, 3)
            .await
            .unwrap();
    }
    store
        .update_feature_task(&feature, "api", "t1", FeatureTaskUpdate::Running)
        .await
        .unwrap();
    assert_eq!(only_turn(&store, &feature).await.recoveries, 2);
    store
        .update_feature_task(
            &feature,
            "api",
            "t1",
            FeatureTaskUpdate::Done {
                summary: "ok".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(only_turn(&store, &feature).await.recoveries, 0);
}

#[tokio::test]
async fn a_turn_left_uncertain_by_an_older_version_can_be_recovered() {
    let (_dir, store, feature) = store_with_feature().await;
    begin_turn(&store, &feature).await;
    store
        .update_repo_turn(
            &feature,
            "developer",
            1,
            "",
            "api",
            RepoTurnUpdate::Uncertain,
        )
        .await
        .unwrap();
    assert_eq!(
        only_turn(&store, &feature).await.status,
        RepoTurnStatus::Uncertain
    );
    store
        .recover_repo_turn(turn(&feature), false, 3)
        .await
        .unwrap();
    let stored = only_turn(&store, &feature).await;
    assert_eq!(stored.status, RepoTurnStatus::Pending);
    store
        .update_repo_turn(&feature, "developer", 1, "", "api", RepoTurnUpdate::Running)
        .await
        .unwrap();
    assert_eq!(
        only_turn(&store, &feature).await.status,
        RepoTurnStatus::Running,
        "it can run again, which an uncertain row could not"
    );
}

#[tokio::test]
async fn a_finished_turn_cannot_be_recovered() {
    let (_dir, store, feature) = store_with_feature().await;
    begin_turn(&store, &feature).await;
    store
        .update_repo_turn(
            &feature,
            "developer",
            1,
            "",
            "api",
            RepoTurnUpdate::Done {
                output_json: "{}".to_owned(),
            },
        )
        .await
        .unwrap();
    assert!(
        store
            .recover_repo_turn(turn(&feature), true, 3)
            .await
            .is_err()
    );
}

async fn permission_task(store: &Store, feature_id: &str, key: &str, option: &str) -> String {
    let created = store
        .create_human_task_with_key(
            NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: "checks".to_owned(),
                kind: HumanTaskKind::Permission,
                title: "Levantar".to_owned(),
                instructions_md: "host".to_owned(),
                options: ["deny", "approve_once"]
                    .map(|id| HumanTaskOption {
                        id: id.to_owned(),
                        label: id.to_owned(),
                        description: None,
                    })
                    .to_vec(),
                expected_response: "x".to_owned(),
            },
            Some(key),
            None,
        )
        .await
        .unwrap();
    store
        .respond_human_task(
            &created.task.id,
            HumanTaskResponse {
                selected_option: Some(option.to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    created.task.id
}

#[tokio::test]
async fn resuming_a_block_forgets_what_would_block_again_without_looking() {
    let (_dir, store, feature) = store_with_feature().await;
    begin_turn(&store, &feature).await;
    store
        .update_repo_turn(
            &feature,
            "developer",
            1,
            "",
            "api",
            RepoTurnUpdate::Failed {
                findings_json: "[\"fallo\"]".to_owned(),
            },
        )
        .await
        .unwrap();
    let denied = permission_task(&store, &feature, "service:db.example", "deny").await;
    let setup_denied = permission_task(&store, &feature, "setup-permission:k", "deny").await;
    let approved = permission_task(&store, &feature, "service:other.example", "approve_once").await;
    store
        .save_service_permission(&ServicePermissionRecord {
            feature_id: feature.clone(),
            status: "denied".to_owned(),
            host: Some("db.example".to_owned()),
            decided_at: String::new(),
        })
        .await
        .unwrap();
    let blocked = store
        .block_feature_with_technical_task(
            &feature,
            "developer",
            "technical:developer",
            "razón",
            None,
        )
        .await
        .unwrap();

    let receipt = store
        .resume_blocked_feature(&feature, BlockedResumePlan::default(), None)
        .await
        .unwrap();
    assert_eq!(receipt.feature.status, "running");
    assert_eq!(receipt.cancelled_tasks.len(), 1);
    assert_eq!(receipt.cancelled_tasks[0].id, blocked.task.id);

    let turn = only_turn(&store, &feature).await;
    assert_eq!(
        turn.status,
        RepoTurnStatus::Pending,
        "the failure is not replayed"
    );
    assert!(turn.findings_json.is_none());
    for id in [&denied, &setup_denied] {
        let task = store.get_human_task(id).await.unwrap();
        assert!(
            task.logical_key.unwrap().contains(":denied:"),
            "the key is free, so the engine asks again"
        );
    }
    assert_eq!(
        store
            .get_human_task(&approved)
            .await
            .unwrap()
            .logical_key
            .as_deref(),
        Some("service:other.example"),
        "an approval stays"
    );
    assert!(
        store
            .get_service_permission(&feature)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn resuming_a_feature_that_is_not_blocked_is_rejected() {
    let (_dir, store, feature) = store_with_feature().await;
    assert!(
        store
            .resume_blocked_feature(&feature, BlockedResumePlan::default(), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn resuming_a_block_restarts_the_delivery_cursor_under_the_new_key() {
    let (_dir, store, feature) = store_with_feature().await;
    let cursor = ExecutionCursorRecord {
        feature_id: feature.clone(),
        execution_key: "delivery:1".to_owned(),
        revision: 1,
        resume_step_index: 2,
        end_step_index: 4,
        visible_cycle: 1,
        kind: "delivery_revision".to_owned(),
        agent_id: "developer".to_owned(),
        status: "active".to_owned(),
    };
    store.put_execution_cursor(&cursor).await.unwrap();
    store
        .block_feature_with_technical_task(
            &feature,
            "delivery",
            "technical:delivery:1",
            "falló",
            None,
        )
        .await
        .unwrap();
    store
        .resume_blocked_feature(
            &feature,
            BlockedResumePlan {
                restart_cursor: Some(ExecutionCursorRecord {
                    execution_key: "delivery:1:2".to_owned(),
                    ..cursor
                }),
            },
            None,
        )
        .await
        .unwrap();
    let stored = store.get_execution_cursor(&feature).await.unwrap().unwrap();
    assert_eq!(stored.execution_key, "delivery:1:2");
    assert_eq!(stored.status, "active");
    assert_eq!(stored.resume_step_index, 2);
}

#[tokio::test]
async fn a_new_attempt_does_not_inherit_the_approvals_of_the_earlier_one() {
    let (_dir, store, feature) = store_with_feature().await;
    let by_number = "permission:checks:1:api:req-1";
    permission_task(&store, &feature, by_number, "approve_once").await;
    permission_task(&store, &feature, "delegated-v2:ok", "approve_once").await;
    permission_task(&store, &feature, "delegated-v2:no", "deny").await;
    permission_task(&store, &feature, "service:db.example", "approve_once").await;

    for _ in 0..2 {
        store
            .retire_attempt_answers(&feature, "checks", "api")
            .await
            .unwrap();
    }

    let found = |key: &'static str| store.find_task_by_logical_key(&feature, key);
    assert!(found(by_number).await.unwrap().is_none());
    assert!(found("delegated-v2:ok").await.unwrap().is_none());
    assert!(
        found("delegated-v2:no").await.unwrap().is_some(),
        "a denied command is the same command: it stays denied"
    );
    assert!(
        found("service:db.example").await.unwrap().is_some(),
        "a service permission is for the feature, not for the attempt"
    );
}
