#![allow(clippy::unwrap_used, clippy::expect_used)]

//! F-18c: the migration to project workflows and what it stores.

use std::path::{Path, PathBuf};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use store::{ProjectUpdate, Store};

const SIZES_MIGRATION: i64 = 24;

/// A database from before projects had a workflow, with a task that has its own
/// and one that has none.
async fn create_previous_database(db_path: &Path) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let partial = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(&source).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let version: i64 = name.split('_').next().unwrap().parse().unwrap();
        if version < SIZES_MIGRATION {
            std::fs::copy(&path, partial.path().join(name)).unwrap();
        }
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(db_path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(partial.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    for statement in [
        "INSERT INTO workspaces (id, name, root_path, next_feature_seq, created_at, updated_at)
         VALUES ('ws', 'Uno', NULL, 3, $now, $now)",
        "INSERT INTO projects (id, workspace_id, name, goal, is_general, created_at, updated_at)
         VALUES ('gen', 'ws', 'General', NULL, 1, $now, $now)",
        "INSERT INTO features (id, workspace_id, readable_id, title, description, status, current_step, workflow_started_at, created_at, updated_at)
         VALUES ('own', 'ws', 'FEAT-001', 'Propia', 'd', 'paused', 'developer', $now, $now, $now),
                ('inherits', 'ws', 'FEAT-002', 'Hereda', 'd', 'running', 'setter', NULL, $now, $now)",
        "INSERT INTO feature_workflows (feature_id, name, source, yaml, model_json, applied_at)
         VALUES ('own', 'Mío', 'custom', 'name: Mío', '{}', $now)",
        "INSERT INTO feature_briefs (id, feature_id, version, brief_json, created_at, approved_at)
         VALUES ('b-1', 'own', 1, '{\"summary\":\"viejo\"}', $now, $now)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(
            statement.replace("$now", "'2024-01-01T00:00:00.000Z'"),
        ))
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;
}

#[tokio::test]
async fn ac_9_migrating_keeps_workflows_and_briefs_and_adds_no_size() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");
    create_previous_database(&db_path).await;
    let store = Store::open(&db_path).await.unwrap();

    assert!(
        store
            .get_project("gen")
            .await
            .unwrap()
            .workflow_yaml
            .is_none()
    );
    let own = store.get_feature_workflow("own").await.unwrap().unwrap();
    assert_eq!((own.name.as_str(), own.yaml.as_str()), ("Mío", "name: Mío"));
    assert!(
        store
            .get_feature_workflow("inherits")
            .await
            .unwrap()
            .is_none()
    );
    let brief = store.get_feature_brief("own", None).await.unwrap().unwrap();
    assert_eq!(brief.brief_json, "{\"summary\":\"viejo\"}");
    let size = store.task_size("own").await.unwrap();
    assert!(size.chosen_size.is_none() && size.split_after_version.is_none());
}

#[tokio::test]
async fn ac_1_a_partial_update_keeps_the_workflow_and_an_empty_one_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");
    create_previous_database(&db_path).await;
    let store = Store::open(&db_path).await.unwrap();
    let with = |workflow_yaml: Option<&str>, name: Option<&str>| ProjectUpdate {
        name: name.map(str::to_owned),
        workflow_yaml: workflow_yaml.map(str::to_owned),
        ..ProjectUpdate::default()
    };

    store
        .update_project("gen", with(Some("name: A"), None))
        .await
        .unwrap();
    let renamed = store
        .update_project("gen", with(None, Some("Otro")))
        .await
        .unwrap();
    assert_eq!(renamed.workflow_yaml.as_deref(), Some("name: A"));
    let cleared = store
        .update_project("gen", with(Some(""), None))
        .await
        .unwrap();
    assert!(cleared.workflow_yaml.is_none());
}
