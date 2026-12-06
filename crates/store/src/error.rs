use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(
        "database {} uses schema version {found}, which is newer than the maximum supported version {supported}; upgrade Kern to open it",
        path.display()
    )]
    FutureSchemaVersion {
        found: i64,
        supported: i64,
        path: PathBuf,
    },

    #[error("not found: {0}")]
    NotFound(String),

    #[error("already exists: {0}")]
    AlreadyExists(String),

    #[error("invalid data: {0}")]
    InvalidData(String),

    #[error("invalid state: {0}")]
    InvalidState(String),

    #[error("brief version is stale: {0}")]
    BriefVersionStale(String),

    #[error("invalid workspace TOML: {0}")]
    InvalidToml(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),

    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
}
