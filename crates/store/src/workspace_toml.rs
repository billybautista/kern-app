use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::error::StoreError;
use crate::models::{
    NewRepository, NewWorkspace, PackageManager, RepoCommands, RepoStack, WorkspaceWithRepos,
    validate_env_file_name, validate_port,
};

pub const WORKSPACE_TOML_VERSION: u32 = 1;
pub const WORKSPACE_TOML_REL_PATH: &str = ".kern/workspace.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkspaceToml {
    version: u32,
    name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repositories: Vec<WorkspaceTomlRepo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkspaceTomlRepo {
    name: String,
    path: String,
    stack: RepoStack,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package_manager: Option<PackageManager>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    env_files: Vec<String>,
    // Keep table field last so TOML serialization never emits a value after a table.
    #[serde(default, skip_serializing_if = "RepoCommands::is_empty")]
    commands: RepoCommands,
}

fn export_repo_path(repo_path: &str, root_path: Option<&Path>) -> String {
    let Some(root) = root_path else {
        return repo_path.to_owned();
    };
    let path = Path::new(repo_path);
    match path.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_owned(),
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => repo_path.to_owned(),
    }
}

fn import_repo_path(raw_path: &str, root_path: Option<&Path>) -> String {
    let path = Path::new(raw_path);
    if path.is_absolute() {
        return raw_path.to_owned();
    }
    let Some(root) = root_path else {
        return raw_path.to_owned();
    };
    if raw_path == "." {
        return root.to_string_lossy().into_owned();
    }
    let cleaned = raw_path.strip_prefix("./").unwrap_or(raw_path);
    root.join(cleaned).to_string_lossy().into_owned()
}

/// Serializes a workspace and its repositories into the `.kern/workspace.toml` format.
pub fn export_workspace_toml(workspace: &WorkspaceWithRepos) -> Result<String, StoreError> {
    let root = workspace.workspace.root_path.as_deref().map(Path::new);
    let mut repositories = Vec::with_capacity(workspace.repositories.len());

    for repo in &workspace.repositories {
        for env_file in &repo.env_files {
            validate_env_file_name(env_file)?;
        }
        validate_port(repo.port)?;
        repositories.push(WorkspaceTomlRepo {
            name: repo.name.clone(),
            path: export_repo_path(&repo.path, root),
            stack: repo.stack,
            package_manager: repo.package_manager,
            port: repo.port,
            env_files: repo.env_files.clone(),
            commands: repo.commands.clone(),
        });
    }

    let doc = WorkspaceToml {
        version: WORKSPACE_TOML_VERSION,
        name: workspace.workspace.name.clone(),
        repositories,
    };

    toml::to_string_pretty(&doc).map_err(|err| StoreError::InvalidToml(err.to_string()))
}

/// Parses and validates `.kern/workspace.toml` contents into a [`NewWorkspace`].
pub fn parse_workspace_toml(
    content: &str,
    root_path: Option<&Path>,
) -> Result<NewWorkspace, StoreError> {
    let doc: WorkspaceToml =
        toml::from_str(content).map_err(|err| StoreError::InvalidToml(err.to_string()))?;

    if doc.version != WORKSPACE_TOML_VERSION {
        return Err(StoreError::InvalidToml(format!(
            "unsupported workspace.toml version {} (supported: {WORKSPACE_TOML_VERSION})",
            doc.version
        )));
    }
    if doc.name.trim().is_empty() {
        return Err(StoreError::InvalidToml(
            "workspace name must not be empty".to_owned(),
        ));
    }

    let mut seen_names = HashSet::new();
    let mut seen_paths = HashSet::new();
    let mut repositories = Vec::with_capacity(doc.repositories.len());

    for repo in doc.repositories {
        if repo.name.trim().is_empty() {
            return Err(StoreError::InvalidToml(
                "repository name must not be empty".to_owned(),
            ));
        }
        if repo.path.trim().is_empty() {
            return Err(StoreError::InvalidToml(format!(
                "repository '{}' has an empty path",
                repo.name
            )));
        }
        if !seen_names.insert(repo.name.clone()) {
            return Err(StoreError::InvalidToml(format!(
                "duplicate repository name '{}'",
                repo.name
            )));
        }

        let resolved_path = import_repo_path(&repo.path, root_path);
        if !seen_paths.insert(resolved_path.clone()) {
            return Err(StoreError::InvalidToml(format!(
                "duplicate repository path '{resolved_path}'"
            )));
        }

        validate_port(repo.port).map_err(|err| StoreError::InvalidToml(err.to_string()))?;
        for env_file in &repo.env_files {
            validate_env_file_name(env_file)
                .map_err(|err| StoreError::InvalidToml(err.to_string()))?;
        }

        repositories.push(NewRepository {
            name: repo.name,
            path: resolved_path,
            stack: repo.stack,
            package_manager: repo.package_manager,
            commands: repo.commands,
            port: repo.port,
            env_files: repo.env_files,
        });
    }

    Ok(NewWorkspace {
        name: doc.name,
        root_path: root_path.map(|p| p.to_string_lossy().into_owned()),
        repositories,
    })
}

/// Writes `<root_dir>/.kern/workspace.toml`, creating `.kern/` if necessary.
pub fn write_workspace_toml(
    workspace: &WorkspaceWithRepos,
    root_dir: &Path,
) -> Result<PathBuf, StoreError> {
    let target = root_dir.join(WORKSPACE_TOML_REL_PATH);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let content = export_workspace_toml(workspace)?;
    std::fs::write(&target, content)?;
    Ok(target)
}

/// Reads and validates `<root_dir>/.kern/workspace.toml`.
pub fn read_workspace_toml(root_dir: &Path) -> Result<NewWorkspace, StoreError> {
    let target = root_dir.join(WORKSPACE_TOML_REL_PATH);
    let content = std::fs::read_to_string(&target)?;
    parse_workspace_toml(&content, Some(root_dir))
}

impl Store {
    /// Imports `<root_dir>/.kern/workspace.toml` and persists it as a workspace.
    pub async fn import_workspace_toml(
        &self,
        root_dir: &Path,
    ) -> Result<WorkspaceWithRepos, StoreError> {
        let parsed = read_workspace_toml(root_dir)?;
        self.create_workspace(parsed).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workspace_toml_roundtrip_preserves_full_config_across_databases() {
        let root_dir = tempfile::tempdir().unwrap();
        let external_dir = tempfile::tempdir().unwrap();
        let db1_dir = tempfile::tempdir().unwrap();
        let db2_dir = tempfile::tempdir().unwrap();

        let store1 = Store::open(&db1_dir.path().join("kern.db")).await.unwrap();
        let api_path = root_dir.path().join("services").join("api");
        let web_path = root_dir.path().join("web");
        let ext_path = external_dir.path().join("shared-lib");

        let original = store1
            .create_workspace(NewWorkspace {
                name: "Platform Monospace".to_owned(),
                root_path: Some(root_dir.path().to_string_lossy().into_owned()),
                repositories: vec![
                    NewRepository {
                        name: "api".to_owned(),
                        path: api_path.to_string_lossy().into_owned(),
                        stack: RepoStack::Rust,
                        package_manager: Some(PackageManager::Cargo),
                        commands: RepoCommands {
                            install: Some("cargo fetch".to_owned()),
                            lint: Some("cargo clippy --all-targets -- -D warnings".to_owned()),
                            typecheck: Some("cargo check --all-targets".to_owned()),
                            test: Some("cargo test".to_owned()),
                            build: Some("cargo build".to_owned()),
                            start: Some("cargo run".to_owned()),
                            e2e: None,
                        },
                        port: Some(8080),
                        env_files: vec![".env".to_owned(), ".env.local".to_owned()],
                    },
                    NewRepository {
                        name: "web".to_owned(),
                        path: web_path.to_string_lossy().into_owned(),
                        stack: RepoStack::Node,
                        package_manager: Some(PackageManager::Pnpm),
                        commands: RepoCommands {
                            install: Some("pnpm install".to_owned()),
                            lint: Some("pnpm lint".to_owned()),
                            typecheck: Some("pnpm typecheck".to_owned()),
                            test: Some("pnpm test".to_owned()),
                            build: Some("pnpm build".to_owned()),
                            start: Some("pnpm dev".to_owned()),
                            e2e: None,
                        },
                        port: Some(3000),
                        env_files: vec![".env.development".to_owned()],
                    },
                    NewRepository {
                        name: "shared".to_owned(),
                        path: ext_path.to_string_lossy().into_owned(),
                        stack: RepoStack::Go,
                        package_manager: Some(PackageManager::Go),
                        commands: RepoCommands {
                            install: Some("go mod download".to_owned()),
                            lint: Some("go vet ./...".to_owned()),
                            typecheck: None,
                            test: Some("go test ./...".to_owned()),
                            build: Some("go build ./...".to_owned()),
                            start: None,
                            e2e: None,
                        },
                        port: None,
                        env_files: vec![],
                    },
                ],
            })
            .await
            .unwrap();

        let written_path = write_workspace_toml(&original, root_dir.path()).unwrap();
        assert_eq!(written_path, root_dir.path().join(".kern/workspace.toml"));

        let raw_toml = std::fs::read_to_string(&written_path).unwrap();
        assert!(raw_toml.contains("version = 1"));
        assert!(raw_toml.contains("path = \"services/api\""));
        assert!(raw_toml.contains("path = \"web\""));
        assert!(raw_toml.contains(ext_path.to_string_lossy().as_ref()));

        let store2 = Store::open(&db2_dir.path().join("kern.db")).await.unwrap();
        let imported = store2.import_workspace_toml(root_dir.path()).await.unwrap();

        assert_eq!(imported.workspace.name, original.workspace.name);
        assert_eq!(imported.workspace.root_path, original.workspace.root_path);
        assert_eq!(imported.repositories.len(), original.repositories.len());

        for (lhs, rhs) in original
            .repositories
            .iter()
            .zip(imported.repositories.iter())
        {
            assert_eq!(lhs.name, rhs.name);
            assert_eq!(lhs.path, rhs.path);
            assert_eq!(lhs.stack, rhs.stack);
            assert_eq!(lhs.package_manager, rhs.package_manager);
            assert_eq!(lhs.commands, rhs.commands);
            assert_eq!(lhs.port, rhs.port);
            assert_eq!(lhs.env_files, rhs.env_files);
        }
    }

    #[test]
    fn workspace_toml_rejects_invalid_inputs() {
        let future = r#"
version = 99
name = "Future"
"#;
        assert!(matches!(
            parse_workspace_toml(future, None),
            Err(StoreError::InvalidToml(_))
        ));

        assert!(matches!(
            parse_workspace_toml("not valid = [toml", None),
            Err(StoreError::InvalidToml(_))
        ));

        let dup_names = r#"
version = 1
name = "Dup"

[[repositories]]
name = "app"
path = "/a"
stack = "node"

[[repositories]]
name = "app"
path = "/b"
stack = "rust"
"#;
        assert!(matches!(
            parse_workspace_toml(dup_names, None),
            Err(StoreError::InvalidToml(_))
        ));

        let dup_paths = r#"
version = 1
name = "DupPath"

[[repositories]]
name = "a"
path = "same"
stack = "node"

[[repositories]]
name = "b"
path = "./same"
stack = "rust"
"#;
        assert!(matches!(
            parse_workspace_toml(dup_paths, Some(Path::new("/root"))),
            Err(StoreError::InvalidToml(_))
        ));

        for bad_env in ["API_KEY=secret", "../.env", "sub/.env", ""] {
            let doc = format!(
                r#"
version = 1
name = "BadEnv"

[[repositories]]
name = "app"
path = "/a"
stack = "node"
env_files = ["{bad_env}"]
"#
            );
            assert!(
                matches!(
                    parse_workspace_toml(&doc, None),
                    Err(StoreError::InvalidToml(_))
                ),
                "expected rejection for env_file={bad_env:?}"
            );
        }

        let bad_port = r#"
version = 1
name = "BadPort"

[[repositories]]
name = "app"
path = "/a"
stack = "node"
port = 0
"#;
        assert!(matches!(
            parse_workspace_toml(bad_port, None),
            Err(StoreError::InvalidToml(_))
        ));
    }
}
