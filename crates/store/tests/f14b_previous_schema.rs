#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use store::{SUPPORTED_SCHEMA_VERSION, Store};

fn migration_version(path: &Path) -> i64 {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap();
    name.split('_').next().unwrap().parse().unwrap()
}

/// Copies every migration except the latest file and applies that schema.
async fn open_previous_schema(db_path: &Path) -> (tempfile::TempDir, i64) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let partial_dir = tempfile::tempdir().unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&source)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("sql"))
        .collect();
    files.sort();
    let skipped = files.pop().unwrap();
    let skipped_version = migration_version(&skipped);
    assert!(skipped_version > 1, "need an older schema to migrate from");
    for file in &files {
        std::fs::copy(file, partial_dir.path().join(file.file_name().unwrap())).unwrap();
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
    sqlx::migrate::Migrator::new(partial_dir.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO workspaces (id, name, root_path, next_feature_seq, created_at, updated_at)
         VALUES ('ws-kept', 'Kept workspace', NULL, 1, '2024-01-01T00:00:00.000Z', '2024-01-01T00:00:00.000Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO features (
            id, workspace_id, readable_id, title, description, status, current_step, created_at, updated_at
         ) VALUES (
            'feat-kept', 'ws-kept', '1', 'Kept feature', 'still here', 'completed', NULL,
            '2024-01-01T00:00:00.000Z', '2024-01-01T00:00:00.000Z'
         )",
    )
    .execute(&pool)
    .await
    .unwrap();

    let applied: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        applied < skipped_version,
        "previous schema already included migration {skipped_version}"
    );

    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    (partial_dir, skipped_version)
}

async fn user_version(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn opening_a_previous_schema_migrates_and_keeps_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");
    let (_partial, skipped_version) = open_previous_schema(&db_path).await;

    let store = Store::open(&db_path).await.unwrap();
    assert_eq!(user_version(store.pool()).await, SUPPORTED_SCHEMA_VERSION);
    let kept = store.get_workspace("ws-kept").await.unwrap().workspace;
    assert_eq!(kept.agent_idle_timeout_seconds, 600);

    let applied: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert!(applied >= skipped_version);

    let workspaces = store.list_workspaces().await.unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].name, "Kept workspace");
    let features = store.list_features("ws-kept").await.unwrap();
    assert_eq!(features.len(), 1);
    assert_eq!(features[0].title, "Kept feature");
    assert_eq!(features[0].description, "still here");
    assert_eq!(features[0].status, "completed");
    store.close().await;
}
