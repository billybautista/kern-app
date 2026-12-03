//! SQLite persistence layer for Kern.

pub mod db;
pub mod error;
pub mod features;
pub mod human_tasks;
pub mod models;
pub mod repositories;
pub mod transition;
pub mod workspace_toml;
pub mod workspaces;

pub use db::{SUPPORTED_SCHEMA_VERSION, Store};
pub use error::StoreError;
pub use human_tasks::{
    CreateHumanTaskReceipt, HumanTaskRecord, InboxFilter, NewHumanTask, RespondHumanTaskReceipt,
};
pub use models::{
    Feature, FeatureEvent, IntervalKind, NewFeature, NewRepository, NewWorkspace, PackageManager,
    RepoCommands, RepoStack, Repository, TimeInterval, UpdateRepository, UpdateWorkspace,
    Workspace, WorkspaceSummary, WorkspaceWithRepos, validate_env_file_name,
};
pub use transition::{
    DomainTransitionReceipt, OrphanRecoveryRecord, StateTransition, TransitionReceipt,
};
pub use workspace_toml::{
    WORKSPACE_TOML_REL_PATH, WORKSPACE_TOML_VERSION, export_workspace_toml, parse_workspace_toml,
    read_workspace_toml, write_workspace_toml,
};
