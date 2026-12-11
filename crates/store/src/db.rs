use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{ConnectOptions, Connection, SqliteConnection, SqlitePool};

use crate::error::StoreError;

/// Highest schema version supported by this binary.
/// Must be bumped whenever a new migration file is added under `migrations/`.
pub const SUPPORTED_SCHEMA_VERSION: i64 = 33;
const SET_USER_VERSION_SQL: &str = "PRAGMA user_version = 33";
const _: () = assert!(SUPPORTED_SCHEMA_VERSION == 33);

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: u32 = 5;

/// SQLite-backed persistence handle for Kern.
#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Open or create `<path>`, guarding against newer schema versions in
    /// read-only mode before modifying anything on disk.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }

        if path.exists() {
            check_schema_version_read_only(path).await?;
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT);

        let pool = SqlitePoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .connect_with(options)
            .await?;

        MIGRATOR.run(&pool).await?;

        sqlx::query(SET_USER_VERSION_SQL).execute(&pool).await?;

        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Starts an `IMMEDIATE` write transaction so concurrent writers wait on
    /// `busy_timeout` instead of failing immediately with `SQLITE_BUSY` on
    /// deferred read-to-write lock upgrades.
    pub(crate) async fn begin_write(
        &self,
    ) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>, StoreError> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

fn path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Inspects an existing database without writing to it or creating `-wal`/`-shm`
/// files. Rejects any database whose schema version exceeds [`SUPPORTED_SCHEMA_VERSION`].
async fn check_schema_version_read_only(path: &Path) -> Result<(), StoreError> {
    let has_wal = path_with_suffix(path, "-wal").exists();
    let mut options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .busy_timeout(BUSY_TIMEOUT);
    if !has_wal {
        options = options.immutable(true);
    }

    let mut conn: SqliteConnection = options.connect().await?;

    let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut conn)
        .await?;

    let has_migrations_table: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_one(&mut conn)
    .await?;

    let max_migration_version: i64 = if has_migrations_table > 0 {
        sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
            .fetch_one(&mut conn)
            .await?
    } else {
        0
    };

    conn.close().await?;

    let found = user_version.max(max_migration_version);
    if found > SUPPORTED_SCHEMA_VERSION {
        return Err(StoreError::FutureSchemaVersion {
            found,
            supported: SUPPORTED_SCHEMA_VERSION,
            path: path.to_path_buf(),
        });
    }

    Ok(())
}

/// Current UTC timestamp as epoch milliseconds.
pub(crate) fn now_epoch_ms() -> i64 {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    i64::try_from(nanos.div_euclid(1_000_000)).unwrap_or(0)
}

/// Current UTC timestamp formatted as RFC 3339 with millisecond precision.
pub(crate) fn now_rfc3339() -> String {
    let dt = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.millisecond(),
    )
}

/// Generates a new sortable ULID string.
pub(crate) fn new_ulid() -> String {
    ulid::Ulid::generate().to_string()
}

/// Maps SQLite unique constraint errors into [`StoreError::AlreadyExists`].
pub(crate) fn map_sqlx_error(
    err: sqlx::Error,
    conflict_context: impl FnOnce() -> String,
) -> StoreError {
    if let sqlx::Error::Database(ref db_err) = err
        && db_err.kind() == sqlx::error::ErrorKind::UniqueViolation
    {
        return StoreError::AlreadyExists(conflict_context());
    }
    StoreError::Sqlx(err)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    // A migration added without bumping the constant passes a fresh open but
    // locks the user out on the next start, since the check runs before migrating.
    #[test]
    fn supported_version_matches_newest_migration() {
        let newest = MIGRATOR.iter().map(|m| m.version).max().unwrap();
        assert_eq!(newest, SUPPORTED_SCHEMA_VERSION);
    }

    #[tokio::test]
    async fn migrated_database_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kern.db");

        let store = Store::open(&db_path).await.unwrap();
        store.pool().close().await;

        Store::open(&db_path).await.unwrap();
    }

    #[tokio::test]
    async fn migrations_create_schema_with_wal_and_foreign_keys() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kern.db");

        let store = Store::open(&db_path).await.unwrap();

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(journal_mode.to_lowercase(), "wal");

        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(foreign_keys, 1);

        let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(user_version, SUPPORTED_SCHEMA_VERSION);

        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .fetch_all(store.pool())
        .await
        .unwrap();

        for expected in [
            "_sqlx_migrations",
            "agent_sessions",
            "chat_events",
            "chat_messages",
            "chats",
            "agent_performance",
            "feature_attachments",
            "feature_checklist_items",
            "feature_delivery_revisions",
            "feature_execution_cursors",
            "feature_finding_observations",
            "feature_finding_responses",
            "feature_findings",
            "feature_pr_reconciliations",
            "feature_repair_attempts",
            "feature_briefs",
            "feature_deliveries",
            "feature_events",
            "feature_step_cycles",
            "feature_step_repo_turns",
            "feature_steps",
            "feature_workflows",
            "feature_worktrees",
            "features",
            "human_tasks",
            "projects",
            "repositories",
            "threads",
            "time_intervals",
            "workspace_agents",
            "project_agent_rules",
            "workspaces",
        ] {
            assert!(
                tables.iter().any(|t| t == expected),
                "missing table {expected}, found {tables:?}"
            );
        }
        assert!(
            tables.iter().all(|t| t != "workspace_role_settings"),
            "the team replaced workspace role settings: {tables:?}"
        );
        for gone in ["feature_brief_messages", "feature_role_assignments"] {
            assert!(
                tables.iter().all(|t| t != gone),
                "the Setter is gone and so is {gone}: {tables:?}"
            );
        }

        let columns = store.agent_performance_columns().await.unwrap();
        for forbidden in ["prompt", "code", "secret", "diff", "body"] {
            assert!(
                columns.iter().all(|column| column != forbidden),
                "agent_performance must not store {forbidden}: {columns:?}"
            );
        }
        assert!(columns.iter().any(|column| column == "input_tokens"));
        assert!(columns.iter().any(|column| column == "cost_usd"));

        store.close().await;
    }

    #[tokio::test]
    async fn future_schema_via_user_version_is_rejected_without_modifying_file() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kern.db");

        // Create a valid database, then bump user_version and checkpoint/close cleanly.
        let store = Store::open(&db_path).await.unwrap();
        sqlx::query("PRAGMA user_version = 99")
            .execute(store.pool())
            .await
            .unwrap();
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(store.pool())
            .await
            .unwrap();
        store.close().await;

        // Remove any lingering wal/shm so we can verify none are created on rejection.
        let wal_path = path_with_suffix(&db_path, "-wal");
        let shm_path = path_with_suffix(&db_path, "-shm");
        let _ = std::fs::remove_file(&wal_path);
        let _ = std::fs::remove_file(&shm_path);

        let before_bytes = std::fs::read(&db_path).unwrap();

        let err = Store::open(&db_path).await.unwrap_err();
        match err {
            StoreError::FutureSchemaVersion {
                found,
                supported,
                path,
            } => {
                assert_eq!(found, 99);
                assert_eq!(supported, SUPPORTED_SCHEMA_VERSION);
                assert_eq!(path, db_path);
            }
            other => panic!("expected FutureSchemaVersion, got {other:?}"),
        }

        let after_bytes = std::fs::read(&db_path).unwrap();
        assert_eq!(before_bytes, after_bytes, "kern.db bytes changed");
        assert!(!wal_path.exists(), "-wal file was created");
        assert!(!shm_path.exists(), "-shm file was created");
    }

    #[tokio::test]
    async fn future_schema_via_migrations_table_is_rejected_without_modifying_file() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("kern.db");

        let store = Store::open(&db_path).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, installed_on, success, checksum, execution_time)
             VALUES (42, 'future_migration', CURRENT_TIMESTAMP, 1, X'00', 1)",
        )
        .execute(store.pool())
        .await
        .unwrap();
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(store.pool())
            .await
            .unwrap();
        store.close().await;

        let wal_path = path_with_suffix(&db_path, "-wal");
        let shm_path = path_with_suffix(&db_path, "-shm");
        let _ = std::fs::remove_file(&wal_path);
        let _ = std::fs::remove_file(&shm_path);

        let before_bytes = std::fs::read(&db_path).unwrap();

        let err = Store::open(&db_path).await.unwrap_err();
        assert!(matches!(
            err,
            StoreError::FutureSchemaVersion {
                found: 42,
                supported: SUPPORTED_SCHEMA_VERSION,
                ..
            }
        ));

        let after_bytes = std::fs::read(&db_path).unwrap();
        assert_eq!(before_bytes, after_bytes, "kern.db bytes changed");
        assert!(!wal_path.exists(), "-wal file was created");
        assert!(!shm_path.exists(), "-shm file was created");
    }
}
