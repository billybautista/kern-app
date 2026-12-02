use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepoStack {
    Node,
    Rust,
    Python,
    Go,
    Expo,
    Other,
}

impl RepoStack {
    pub const fn as_str(self) -> &'static str {
        match self {
            RepoStack::Node => "node",
            RepoStack::Rust => "rust",
            RepoStack::Python => "python",
            RepoStack::Go => "go",
            RepoStack::Expo => "expo",
            RepoStack::Other => "other",
        }
    }
}

impl fmt::Display for RepoStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RepoStack {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "node" => Ok(RepoStack::Node),
            "rust" => Ok(RepoStack::Rust),
            "python" => Ok(RepoStack::Python),
            "go" => Ok(RepoStack::Go),
            "expo" => Ok(RepoStack::Expo),
            "other" => Ok(RepoStack::Other),
            other => Err(StoreError::InvalidData(format!("unknown stack: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageManager {
    Pnpm,
    Npm,
    Yarn,
    Bun,
    Cargo,
    Uv,
    Poetry,
    Pipenv,
    Pip,
    Go,
}

impl PackageManager {
    pub const fn as_str(self) -> &'static str {
        match self {
            PackageManager::Pnpm => "pnpm",
            PackageManager::Npm => "npm",
            PackageManager::Yarn => "yarn",
            PackageManager::Bun => "bun",
            PackageManager::Cargo => "cargo",
            PackageManager::Uv => "uv",
            PackageManager::Poetry => "poetry",
            PackageManager::Pipenv => "pipenv",
            PackageManager::Pip => "pip",
            PackageManager::Go => "go",
        }
    }
}

impl fmt::Display for PackageManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PackageManager {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pnpm" => Ok(PackageManager::Pnpm),
            "npm" => Ok(PackageManager::Npm),
            "yarn" => Ok(PackageManager::Yarn),
            "bun" => Ok(PackageManager::Bun),
            "cargo" => Ok(PackageManager::Cargo),
            "uv" => Ok(PackageManager::Uv),
            "poetry" => Ok(PackageManager::Poetry),
            "pipenv" => Ok(PackageManager::Pipenv),
            "pip" => Ok(PackageManager::Pip),
            "go" => Ok(PackageManager::Go),
            other => Err(StoreError::InvalidData(format!(
                "unknown package manager: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoCommands {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typecheck: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
}

impl RepoCommands {
    pub fn is_empty(&self) -> bool {
        self.install.is_none()
            && self.lint.is_none()
            && self.typecheck.is_none()
            && self.test.is_none()
            && self.build.is_none()
            && self.start.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalKind {
    Active,
    HumanWait,
    ManualPause,
    TechBlocked,
    Interrupted,
}

impl IntervalKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            IntervalKind::Active => "active",
            IntervalKind::HumanWait => "human_wait",
            IntervalKind::ManualPause => "manual_pause",
            IntervalKind::TechBlocked => "tech_blocked",
            IntervalKind::Interrupted => "interrupted",
        }
    }
}

impl fmt::Display for IntervalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for IntervalKind {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(IntervalKind::Active),
            "human_wait" => Ok(IntervalKind::HumanWait),
            "manual_pause" => Ok(IntervalKind::ManualPause),
            "tech_blocked" => Ok(IntervalKind::TechBlocked),
            "interrupted" => Ok(IntervalKind::Interrupted),
            other => Err(StoreError::InvalidData(format!(
                "unknown interval kind: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub root_path: Option<String>,
    pub next_feature_seq: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSummary {
    pub id: String,
    pub name: String,
    pub root_path: Option<String>,
    pub repository_count: u32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceWithRepos {
    pub workspace: Workspace,
    pub repositories: Vec<Repository>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub path: String,
    pub stack: RepoStack,
    pub package_manager: Option<PackageManager>,
    pub commands: RepoCommands,
    pub port: Option<u16>,
    pub env_files: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkspace {
    pub name: String,
    pub root_path: Option<String>,
    pub repositories: Vec<NewRepository>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateWorkspace {
    pub name: Option<String>,
    pub root_path: Option<String>,
    pub repositories: Option<Vec<UpdateRepository>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRepository {
    pub name: String,
    pub path: String,
    pub stack: RepoStack,
    pub package_manager: Option<PackageManager>,
    pub commands: RepoCommands,
    pub port: Option<u16>,
    pub env_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRepository {
    pub id: String,
    pub name: Option<String>,
    pub stack: Option<RepoStack>,
    pub package_manager: Option<PackageManager>,
    pub commands: Option<RepoCommands>,
    pub port: Option<u16>,
    pub env_files: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    pub id: String,
    pub workspace_id: String,
    pub readable_id: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub current_step: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFeature {
    pub workspace_id: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub current_step: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureEvent {
    pub id: String,
    pub feature_id: String,
    pub seq: i64,
    pub kind: String,
    pub payload_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeInterval {
    pub id: String,
    pub feature_id: String,
    pub kind: IntervalKind,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub last_heartbeat_at: Option<String>,
}

/// Validates that an `env_files` entry is a plain filename without path
/// traversal or key/value syntax (values are never stored).
pub fn validate_env_file_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty() || name.trim().is_empty() {
        return Err(StoreError::InvalidData(
            "env file name must not be empty".to_owned(),
        ));
    }
    if name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.contains('=')
        || name.contains('\0')
        || name.contains('\n')
        || name.contains('\r')
    {
        return Err(StoreError::InvalidData(format!(
            "invalid env file name (must be a plain filename without path separators, '..' or '='): {name}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_port(port: Option<u16>) -> Result<(), StoreError> {
    if port == Some(0) {
        return Err(StoreError::InvalidData(
            "port must be between 1 and 65535".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_new_repository(repo: &NewRepository) -> Result<(), StoreError> {
    if repo.name.trim().is_empty() {
        return Err(StoreError::InvalidData(
            "repository name must not be empty".to_owned(),
        ));
    }
    if repo.path.trim().is_empty() {
        return Err(StoreError::InvalidData(
            "repository path must not be empty".to_owned(),
        ));
    }
    validate_port(repo.port)?;
    for env_file in &repo.env_files {
        validate_env_file_name(env_file)?;
    }
    Ok(())
}
