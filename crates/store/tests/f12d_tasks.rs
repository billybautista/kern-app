#![allow(clippy::unwrap_used, clippy::expect_used)]

use store::{
    FeatureTaskStatus, FeatureTaskUpdate, NewFeatureTask, NewRepository, NewWorkspace,
    RepoCommands, RepoStack, Store,
};

fn task(id: &str) -> NewFeatureTask {
    NewFeatureTask {
        task_id: id.to_owned(),
        title: format!("Tarea {id}"),
        size: "normal".to_owned(),
    }
}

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
        .create_running_feature_at(&ws.workspace.id, "F", "d", "setter", 1_700_000_000_000)
        .await
        .unwrap();
    (dir, store, feature.id)
}

#[tokio::test]
async fn ac_3_the_same_plan_keeps_progress_and_a_new_plan_replaces_the_rows() {
    let (_dir, store, feature) = store_with_feature().await;
    let tasks = [task("t1"), task("t2")];
    store
        .sync_feature_tasks(&feature, "api", "developer", "plan-a", &tasks)
        .await
        .unwrap();
    store
        .update_feature_task(
            &feature,
            "api",
            "t1",
            FeatureTaskUpdate::Done {
                summary: "listo".to_owned(),
            },
        )
        .await
        .unwrap();

    let same = store
        .sync_feature_tasks(&feature, "api", "developer", "plan-a", &tasks)
        .await
        .unwrap();
    assert_eq!(same[0].status, FeatureTaskStatus::Done);
    assert_eq!(same[0].summary.as_deref(), Some("listo"));

    let replaced = store
        .sync_feature_tasks(&feature, "api", "developer", "plan-b", &tasks)
        .await
        .unwrap();
    assert!(
        replaced
            .iter()
            .all(|row| row.status == FeatureTaskStatus::Pending)
    );
}

#[tokio::test]
async fn ac_3_a_done_task_never_changes_and_a_running_one_keeps_its_start() {
    let (_dir, store, feature) = store_with_feature().await;
    store
        .sync_feature_tasks(&feature, "api", "developer", "p", &[task("t1"), task("t2")])
        .await
        .unwrap();
    store
        .update_feature_task(&feature, "api", "t1", FeatureTaskUpdate::Running)
        .await
        .unwrap();
    store
        .update_feature_task(
            &feature,
            "api",
            "t2",
            FeatureTaskUpdate::Done {
                summary: "ok".to_owned(),
            },
        )
        .await
        .unwrap();
    let after = store
        .update_feature_task(&feature, "api", "t2", FeatureTaskUpdate::Running)
        .await
        .unwrap();
    assert_eq!(after.status, FeatureTaskStatus::Done);
    let all = store.list_feature_tasks(&feature).await.unwrap();
    assert_eq!(all[0].status, FeatureTaskStatus::Running);
    assert!(all[0].started_at.is_some());
    assert_eq!(all[1].status, FeatureTaskStatus::Done);
}
