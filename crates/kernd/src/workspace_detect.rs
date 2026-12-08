//! Git repository discovery and stack/command/env-file detection.
//!
//! Security invariant: `.env` and `.env.*` files are NEVER opened or read. Only
//! directory entry names are inspected.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use protocol::{DetectedRepository, PackageManager, RepoCommands, RepoStack};
use serde_json::Value;
use walkdir::WalkDir;

const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "__pycache__",
    "venv",
];

#[derive(Debug, thiserror::Error)]
pub enum DetectError {
    #[error("path does not exist or is not a directory: {}", .0.display())]
    InvalidPath(PathBuf),
    #[error("io error while scanning {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Discovers git repositories under `root_path`:
/// - depth 0 if `root_path` itself is a git repository (stops immediately so
///   internal submodules are not listed separately);
/// - otherwise depth 1 and depth 2 inside non-repository directories, stopping
///   descent whenever a git repository is found.
pub fn detect_workspace(
    root_path: &Path,
) -> Result<(PathBuf, Vec<DetectedRepository>), DetectError> {
    if !root_path.is_dir() {
        return Err(DetectError::InvalidPath(root_path.to_path_buf()));
    }
    let root = std::path::absolute(root_path).map_err(|source| DetectError::Io {
        path: root_path.to_path_buf(),
        source,
    })?;

    if is_git_repo(&root) {
        return Ok((root.clone(), vec![inspect_repo(&root)]));
    }

    let mut repo_paths = Vec::new();
    let mut it = WalkDir::new(&root)
        .min_depth(1)
        .max_depth(2)
        .sort_by_file_name()
        .into_iter();

    while let Some(entry_res) = it.next() {
        let Ok(entry) = entry_res else {
            continue;
        };
        if !entry.file_type().is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        if should_skip_dir(name) {
            it.skip_current_dir();
            continue;
        }
        if is_git_repo(entry.path()) {
            repo_paths.push(entry.path().to_path_buf());
            // Never recurse into a detected git repo (prevents listing submodules).
            it.skip_current_dir();
        }
    }

    let mut detected: Vec<DetectedRepository> =
        repo_paths.iter().map(|p| inspect_repo(p)).collect();
    disambiguate_names(&root, &mut detected);

    Ok((root, detected))
}

/// Inspects a single repository directory (used by `repo.add`).
pub fn detect_single_repo(repo_path: &Path) -> Result<DetectedRepository, DetectError> {
    if !repo_path.is_dir() {
        return Err(DetectError::InvalidPath(repo_path.to_path_buf()));
    }
    let abs = std::path::absolute(repo_path).map_err(|source| DetectError::Io {
        path: repo_path.to_path_buf(),
        source,
    })?;
    Ok(inspect_repo(&abs))
}

fn is_git_repo(dir: &Path) -> bool {
    dir.join(".git").symlink_metadata().is_ok()
}

fn should_skip_dir(name: &str) -> bool {
    name.starts_with('.') || IGNORED_DIRS.contains(&name)
}

fn disambiguate_names(root: &Path, repos: &mut [DetectedRepository]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for repo in repos.iter() {
        *counts.entry(repo.name.clone()).or_insert(0) += 1;
    }

    for repo in repos.iter_mut() {
        if counts.get(&repo.name).copied().unwrap_or(0) > 1
            && let Ok(rel) = Path::new(&repo.path).strip_prefix(root)
        {
            let disambiguated = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("-");
            if !disambiguated.is_empty() {
                repo.name = disambiguated;
            }
        }
    }
}

fn inspect_repo(repo_dir: &Path) -> DetectedRepository {
    let name = repo_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "repo".to_owned());

    let env_files = list_env_file_names(repo_dir);
    let path = repo_dir.to_string_lossy().into_owned();

    if repo_dir.join("package.json").is_file() {
        return inspect_node_or_expo(repo_dir, name, path, env_files);
    }
    if repo_dir.join("Cargo.toml").is_file() {
        return inspect_rust(repo_dir, name, path, env_files);
    }
    if is_python_repo(repo_dir) {
        return inspect_python(repo_dir, name, path, env_files);
    }
    if repo_dir.join("go.mod").is_file() {
        return inspect_go(repo_dir, name, path, env_files);
    }

    DetectedRepository {
        name,
        path,
        stack: RepoStack::Other,
        package_manager: None,
        commands: RepoCommands::default(),
        port: None,
        env_files,
    }
}

/// Lists `.env` and `.env.*` filenames in `repo_dir` without ever opening them.
fn list_env_file_names(repo_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(repo_dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !(file_type.is_file() || file_type.is_symlink()) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == ".env" || name.starts_with(".env.") {
            names.push(name);
        }
    }
    names.sort();
    names
}

fn inspect_node_or_expo(
    repo_dir: &Path,
    name: String,
    path: String,
    env_files: Vec<String>,
) -> DetectedRepository {
    let pkg: Option<Value> = std::fs::read_to_string(repo_dir.join("package.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());

    let is_expo = is_expo_project(repo_dir, pkg.as_ref());
    let stack = if is_expo {
        RepoStack::Expo
    } else {
        RepoStack::Node
    };

    let pm = detect_node_package_manager(repo_dir, pkg.as_ref());
    let scripts = pkg
        .as_ref()
        .and_then(|v| v.get("scripts"))
        .and_then(Value::as_object);

    let has_script = |key: &str| scripts.is_some_and(|s| s.contains_key(key));

    let install = Some(match pm {
        PackageManager::Pnpm => "pnpm install".to_owned(),
        PackageManager::Yarn => "yarn install".to_owned(),
        PackageManager::Bun => "bun install".to_owned(),
        _ => "npm install".to_owned(),
    });

    let lint = has_script("lint").then(|| node_run(pm, "lint"));

    let typecheck = if has_script("typecheck") {
        Some(node_run(pm, "typecheck"))
    } else if has_script("type-check") {
        Some(node_run(pm, "type-check"))
    } else if has_script("check-types") {
        Some(node_run(pm, "check-types"))
    } else if repo_dir.join("tsconfig.json").is_file() {
        Some(node_exec(pm, "tsc --noEmit"))
    } else {
        None
    };

    let test = has_script("test").then(|| match pm {
        PackageManager::Pnpm => "pnpm test".to_owned(),
        PackageManager::Yarn => "yarn test".to_owned(),
        PackageManager::Bun => "bun test".to_owned(),
        _ => "npm test".to_owned(),
    });

    let build = has_script("build").then(|| node_run(pm, "build"));

    let start = if has_script("dev") {
        Some(node_run(pm, "dev"))
    } else if has_script("start") {
        Some(match pm {
            PackageManager::Npm => "npm start".to_owned(),
            _ => node_run(pm, "start"),
        })
    } else if is_expo {
        Some(node_exec(pm, "expo start"))
    } else {
        None
    };

    let port = if is_expo {
        Some(8081)
    } else {
        detect_node_port(scripts, pkg.as_ref())
    };

    DetectedRepository {
        name,
        path,
        stack,
        package_manager: Some(pm),
        commands: RepoCommands {
            install,
            lint,
            typecheck,
            test,
            build,
            start,
            e2e: None,
        },
        port,
        env_files,
    }
}

fn is_expo_project(repo_dir: &Path, pkg: Option<&Value>) -> bool {
    if has_node_dep(pkg, "expo") {
        return true;
    }
    if let Ok(raw) = std::fs::read_to_string(repo_dir.join("app.json"))
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && val.get("expo").is_some()
    {
        return true;
    }
    false
}

fn has_node_dep(pkg: Option<&Value>, dep: &str) -> bool {
    let Some(pkg) = pkg else {
        return false;
    };
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .any(|section| {
            pkg.get(*section)
                .and_then(Value::as_object)
                .is_some_and(|map| map.contains_key(dep))
        })
}

fn detect_node_package_manager(repo_dir: &Path, pkg: Option<&Value>) -> PackageManager {
    if repo_dir.join("pnpm-lock.yaml").is_file() {
        return PackageManager::Pnpm;
    }
    if repo_dir.join("yarn.lock").is_file() {
        return PackageManager::Yarn;
    }
    if repo_dir.join("bun.lock").is_file() || repo_dir.join("bun.lockb").is_file() {
        return PackageManager::Bun;
    }
    if repo_dir.join("package-lock.json").is_file() {
        return PackageManager::Npm;
    }
    if let Some(pm_field) = pkg
        .and_then(|v| v.get("packageManager"))
        .and_then(Value::as_str)
    {
        if pm_field.starts_with("pnpm@") {
            return PackageManager::Pnpm;
        }
        if pm_field.starts_with("yarn@") {
            return PackageManager::Yarn;
        }
        if pm_field.starts_with("bun@") {
            return PackageManager::Bun;
        }
        if pm_field.starts_with("npm@") {
            return PackageManager::Npm;
        }
    }
    PackageManager::Npm
}

fn node_run(pm: PackageManager, script: &str) -> String {
    match pm {
        PackageManager::Pnpm => format!("pnpm {script}"),
        PackageManager::Yarn => format!("yarn {script}"),
        PackageManager::Bun => format!("bun run {script}"),
        _ => format!("npm run {script}"),
    }
}

fn node_exec(pm: PackageManager, command: &str) -> String {
    match pm {
        PackageManager::Pnpm => format!("pnpm exec {command}"),
        PackageManager::Yarn => format!("yarn {command}"),
        PackageManager::Bun => format!("bunx {command}"),
        _ => format!("npx {command}"),
    }
}

fn detect_node_port(
    scripts: Option<&serde_json::Map<String, Value>>,
    pkg: Option<&Value>,
) -> Option<u16> {
    if let Some(scripts) = scripts {
        for key in ["dev", "start"] {
            if let Some(cmd) = scripts.get(key).and_then(Value::as_str)
                && let Some(port) = extract_port_from_command(cmd)
            {
                return Some(port);
            }
        }
    }

    if has_node_dep(pkg, "vite") {
        return Some(5173);
    }
    if has_node_dep(pkg, "astro") {
        return Some(4321);
    }
    if has_node_dep(pkg, "@angular/core") {
        return Some(4200);
    }
    for dep in [
        "next",
        "nuxt",
        "react-scripts",
        "express",
        "fastify",
        "hono",
        "@nestjs/core",
    ] {
        if has_node_dep(pkg, dep) {
            return Some(3000);
        }
    }
    None
}

fn extract_port_from_command(cmd: &str) -> Option<u16> {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    for (idx, token) in tokens.iter().enumerate() {
        if let Some(rest) = token
            .strip_prefix("--port=")
            .or_else(|| token.strip_prefix("-p="))
            .or_else(|| token.strip_prefix("PORT="))
            && let Ok(port) = rest.parse::<u16>()
            && port > 0
        {
            return Some(port);
        }
        if (*token == "--port" || *token == "-p")
            && let Some(next) = tokens.get(idx + 1)
            && let Ok(port) = next.parse::<u16>()
            && port > 0
        {
            return Some(port);
        }
    }
    None
}

fn inspect_rust(
    repo_dir: &Path,
    name: String,
    path: String,
    env_files: Vec<String>,
) -> DetectedRepository {
    let cargo_toml = std::fs::read_to_string(repo_dir.join("Cargo.toml")).unwrap_or_default();
    let has_bin = repo_dir.join("src").join("main.rs").is_file() || cargo_toml.contains("[[bin]]");

    DetectedRepository {
        name,
        path,
        stack: RepoStack::Rust,
        package_manager: Some(PackageManager::Cargo),
        commands: RepoCommands {
            install: Some("cargo fetch".to_owned()),
            lint: Some("cargo clippy --all-targets -- -D warnings".to_owned()),
            typecheck: Some("cargo check --all-targets".to_owned()),
            test: Some("cargo test".to_owned()),
            build: Some("cargo build".to_owned()),
            start: has_bin.then(|| "cargo run".to_owned()),
            e2e: None,
        },
        port: None,
        env_files,
    }
}

fn is_python_repo(repo_dir: &Path) -> bool {
    repo_dir.join("pyproject.toml").is_file()
        || repo_dir.join("requirements.txt").is_file()
        || repo_dir.join("Pipfile").is_file()
        || repo_dir.join("setup.py").is_file()
}

fn inspect_python(
    repo_dir: &Path,
    name: String,
    path: String,
    env_files: Vec<String>,
) -> DetectedRepository {
    let pyproject = std::fs::read_to_string(repo_dir.join("pyproject.toml")).unwrap_or_default();
    let requirements =
        std::fs::read_to_string(repo_dir.join("requirements.txt")).unwrap_or_default();
    let combined = format!("{pyproject}\n{requirements}").to_lowercase();

    let pm = if repo_dir.join("uv.lock").is_file() {
        PackageManager::Uv
    } else if repo_dir.join("poetry.lock").is_file() || pyproject.contains("[tool.poetry]") {
        PackageManager::Poetry
    } else if repo_dir.join("Pipfile").is_file() || repo_dir.join("Pipfile.lock").is_file() {
        PackageManager::Pipenv
    } else {
        PackageManager::Pip
    };

    let run_prefix = |cmd: &str| match pm {
        PackageManager::Uv => format!("uv run {cmd}"),
        PackageManager::Poetry => format!("poetry run {cmd}"),
        PackageManager::Pipenv => format!("pipenv run {cmd}"),
        _ => cmd.to_owned(),
    };

    let install = Some(match pm {
        PackageManager::Uv => "uv sync".to_owned(),
        PackageManager::Poetry => "poetry install".to_owned(),
        PackageManager::Pipenv => "pipenv install".to_owned(),
        _ if repo_dir.join("requirements.txt").is_file() => {
            "pip install -r requirements.txt".to_owned()
        }
        _ => "pip install -e .".to_owned(),
    });

    let lint = Some(run_prefix("ruff check ."));
    let typecheck = if combined.contains("pyright") {
        Some(run_prefix("pyright"))
    } else if combined.contains("mypy") {
        Some(run_prefix("mypy ."))
    } else {
        None
    };
    let test = Some(run_prefix("pytest"));

    let (start, port) = if combined.contains("fastapi") || combined.contains("uvicorn") {
        (Some(run_prefix("uvicorn main:app --reload")), Some(8000))
    } else if combined.contains("django") {
        (Some(run_prefix("python manage.py runserver")), Some(8000))
    } else if combined.contains("flask") {
        (Some(run_prefix("flask run")), Some(5000))
    } else {
        (None, None)
    };

    DetectedRepository {
        name,
        path,
        stack: RepoStack::Python,
        package_manager: Some(pm),
        commands: RepoCommands {
            install,
            lint,
            typecheck,
            test,
            build: None,
            start,
            e2e: None,
        },
        port,
        env_files,
    }
}

fn inspect_go(
    repo_dir: &Path,
    name: String,
    path: String,
    env_files: Vec<String>,
) -> DetectedRepository {
    let has_main = repo_dir.join("main.go").is_file();
    DetectedRepository {
        name,
        path,
        stack: RepoStack::Go,
        package_manager: Some(PackageManager::Go),
        commands: RepoCommands {
            install: Some("go mod download".to_owned()),
            lint: Some("go vet ./...".to_owned()),
            typecheck: None,
            test: Some("go test ./...".to_owned()),
            build: Some("go build ./...".to_owned()),
            start: has_main.then(|| "go run .".to_owned()),
            e2e: None,
        },
        port: None,
        env_files,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn make_git_dir(dir: &Path) {
        std::fs::create_dir_all(dir.join(".git")).unwrap();
    }

    fn make_git_file(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
    }

    #[test]
    fn workspace_detect_node_pnpm_npm_yarn_and_bun() {
        let root = tempfile::tempdir().unwrap();

        let pnpm_repo = root.path().join("pnpm-app");
        make_git_dir(&pnpm_repo);
        std::fs::write(pnpm_repo.join("pnpm-lock.yaml"), "lockfileVersion: 9\n").unwrap();
        std::fs::write(
            pnpm_repo.join("package.json"),
            r#"{
                "name": "pnpm-app",
                "scripts": {
                    "lint": "biome check .",
                    "typecheck": "tsc --noEmit",
                    "test": "vitest run",
                    "build": "vite build",
                    "dev": "vite --port 4000"
                },
                "devDependencies": { "vite": "^6.0.0" }
            }"#,
        )
        .unwrap();

        let npm_repo = root.path().join("npm-app");
        make_git_dir(&npm_repo);
        std::fs::write(npm_repo.join("package-lock.json"), "{}\n").unwrap();
        std::fs::write(
            npm_repo.join("package.json"),
            r#"{
                "name": "npm-app",
                "scripts": { "test": "jest", "start": "next start" },
                "dependencies": { "next": "15.0.0" }
            }"#,
        )
        .unwrap();

        let yarn_repo = root.path().join("yarn-app");
        make_git_dir(&yarn_repo);
        std::fs::write(yarn_repo.join("yarn.lock"), "# yarn\n").unwrap();
        std::fs::write(yarn_repo.join("tsconfig.json"), "{}\n").unwrap();
        std::fs::write(
            yarn_repo.join("package.json"),
            r#"{
                "name": "yarn-app",
                "scripts": { "lint": "eslint .", "build": "tsc" }
            }"#,
        )
        .unwrap();

        let (_, repos) = detect_workspace(root.path()).unwrap();
        assert_eq!(repos.len(), 3);

        let by_name = |name: &str| repos.iter().find(|r| r.name == name).unwrap();

        let p = by_name("pnpm-app");
        assert_eq!(p.stack, RepoStack::Node);
        assert_eq!(p.package_manager, Some(PackageManager::Pnpm));
        assert_eq!(p.commands.install.as_deref(), Some("pnpm install"));
        assert_eq!(p.commands.lint.as_deref(), Some("pnpm lint"));
        assert_eq!(p.commands.typecheck.as_deref(), Some("pnpm typecheck"));
        assert_eq!(p.commands.test.as_deref(), Some("pnpm test"));
        assert_eq!(p.commands.build.as_deref(), Some("pnpm build"));
        assert_eq!(p.commands.start.as_deref(), Some("pnpm dev"));
        assert_eq!(p.port, Some(4000));

        let n = by_name("npm-app");
        assert_eq!(n.stack, RepoStack::Node);
        assert_eq!(n.package_manager, Some(PackageManager::Npm));
        assert_eq!(n.commands.install.as_deref(), Some("npm install"));
        assert_eq!(n.commands.test.as_deref(), Some("npm test"));
        assert_eq!(n.commands.start.as_deref(), Some("npm start"));
        assert_eq!(n.port, Some(3000));

        let y = by_name("yarn-app");
        assert_eq!(y.stack, RepoStack::Node);
        assert_eq!(y.package_manager, Some(PackageManager::Yarn));
        assert_eq!(y.commands.install.as_deref(), Some("yarn install"));
        assert_eq!(y.commands.lint.as_deref(), Some("yarn lint"));
        assert_eq!(y.commands.typecheck.as_deref(), Some("yarn tsc --noEmit"));
        assert_eq!(y.commands.build.as_deref(), Some("yarn build"));
    }

    #[test]
    fn workspace_detect_rust_python_go_and_expo() {
        let root = tempfile::tempdir().unwrap();

        let rust_repo = root.path().join("rust-svc");
        make_git_dir(&rust_repo);
        std::fs::create_dir_all(rust_repo.join("src")).unwrap();
        std::fs::write(rust_repo.join("Cargo.toml"), "[package]\nname = \"svc\"\n").unwrap();
        std::fs::write(rust_repo.join("src/main.rs"), "fn main() {}\n").unwrap();

        let py_repo = root.path().join("py-api");
        make_git_dir(&py_repo);
        std::fs::write(py_repo.join("uv.lock"), "").unwrap();
        std::fs::write(
            py_repo.join("pyproject.toml"),
            "[project]\ndependencies = [\"fastapi\", \"mypy\"]\n",
        )
        .unwrap();

        let go_repo = root.path().join("go-worker");
        make_git_dir(&go_repo);
        std::fs::write(go_repo.join("go.mod"), "module example.com/worker\n").unwrap();
        std::fs::write(go_repo.join("main.go"), "package main\nfunc main() {}\n").unwrap();

        let expo_repo = root.path().join("mobile");
        make_git_dir(&expo_repo);
        std::fs::write(expo_repo.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            expo_repo.join("package.json"),
            r#"{"name":"mobile","dependencies":{"expo":"~52.0.0"}}"#,
        )
        .unwrap();

        let (_, repos) = detect_workspace(root.path()).unwrap();
        assert_eq!(repos.len(), 4);
        let by_name = |name: &str| repos.iter().find(|r| r.name == name).unwrap();

        let r = by_name("rust-svc");
        assert_eq!(r.stack, RepoStack::Rust);
        assert_eq!(r.package_manager, Some(PackageManager::Cargo));
        assert_eq!(r.commands.install.as_deref(), Some("cargo fetch"));
        assert_eq!(r.commands.test.as_deref(), Some("cargo test"));
        assert_eq!(r.commands.build.as_deref(), Some("cargo build"));
        assert_eq!(r.commands.start.as_deref(), Some("cargo run"));

        let py = by_name("py-api");
        assert_eq!(py.stack, RepoStack::Python);
        assert_eq!(py.package_manager, Some(PackageManager::Uv));
        assert_eq!(py.commands.install.as_deref(), Some("uv sync"));
        assert_eq!(py.commands.typecheck.as_deref(), Some("uv run mypy ."));
        assert_eq!(py.commands.test.as_deref(), Some("uv run pytest"));
        assert_eq!(py.port, Some(8000));

        let g = by_name("go-worker");
        assert_eq!(g.stack, RepoStack::Go);
        assert_eq!(g.package_manager, Some(PackageManager::Go));
        assert_eq!(g.commands.install.as_deref(), Some("go mod download"));
        assert_eq!(g.commands.lint.as_deref(), Some("go vet ./..."));
        assert_eq!(g.commands.test.as_deref(), Some("go test ./..."));
        assert_eq!(g.commands.start.as_deref(), Some("go run ."));

        let e = by_name("mobile");
        assert_eq!(e.stack, RepoStack::Expo);
        assert_eq!(e.package_manager, Some(PackageManager::Pnpm));
        assert_eq!(e.commands.start.as_deref(), Some("pnpm exec expo start"));
        assert_eq!(e.port, Some(8081));
    }

    #[test]
    fn workspace_detect_multi_repo_depth_0_1_and_2() {
        // Depth 0: root itself is a git repo.
        let single_root = tempfile::tempdir().unwrap();
        make_git_dir(single_root.path());
        std::fs::write(single_root.path().join("Cargo.toml"), "[package]\n").unwrap();
        let (_, repos) = detect_workspace(single_root.path()).unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].stack, RepoStack::Rust);

        // Depth 1 & Depth 2 inside non-git folders, depth 3 ignored.
        let multi_root = tempfile::tempdir().unwrap();
        let lvl1 = multi_root.path().join("frontend");
        make_git_dir(&lvl1);
        std::fs::write(lvl1.join("package.json"), "{}").unwrap();

        let lvl2 = multi_root.path().join("services").join("billing");
        make_git_dir(&lvl2);
        std::fs::write(lvl2.join("go.mod"), "module billing\n").unwrap();

        let lvl3 = multi_root.path().join("a").join("b").join("too-deep");
        make_git_dir(&lvl3);
        std::fs::write(lvl3.join("Cargo.toml"), "[package]\n").unwrap();

        let ignored = multi_root.path().join("node_modules").join("dep-repo");
        make_git_dir(&ignored);

        let (_, repos) = detect_workspace(multi_root.path()).unwrap();
        let names: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["frontend", "billing"]);
    }

    #[test]
    fn workspace_detect_ignores_git_submodules_inside_repos() {
        // Case 1: root itself is a git repo containing a submodule (.git file).
        let root_repo = tempfile::tempdir().unwrap();
        make_git_dir(root_repo.path());
        std::fs::write(root_repo.path().join("Cargo.toml"), "[package]\n").unwrap();
        let sub = root_repo.path().join("libs").join("submod");
        make_git_file(&sub);
        std::fs::write(sub.join("Cargo.toml"), "[package]\n").unwrap();

        let (_, repos) = detect_workspace(root_repo.path()).unwrap();
        assert_eq!(repos.len(), 1);

        // Case 2: non-git root with depth-1 repo that has a submodule at depth 2.
        let parent = tempfile::tempdir().unwrap();
        let child_repo = parent.path().join("app");
        make_git_dir(&child_repo);
        std::fs::write(child_repo.join("package.json"), "{}").unwrap();
        let nested_sub = child_repo.join("submod");
        make_git_file(&nested_sub);
        std::fs::write(nested_sub.join("Cargo.toml"), "[package]\n").unwrap();

        let (_, repos) = detect_workspace(parent.path()).unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "app");
    }

    #[tokio::test]
    async fn env_files_never_read_even_with_chmod_000_and_sentinel_secret() {
        use std::os::unix::fs::PermissionsExt;

        let sentinel = "KERN_SENTINEL_SECRET_VALUE_DO_NOT_READ_987654321";
        let repo_root = tempfile::tempdir().unwrap();
        let db_dir = tempfile::tempdir().unwrap();

        let repo = repo_root.path().join("api");
        make_git_dir(&repo);
        std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"api\"\n").unwrap();

        let env_path = repo.join(".env");
        let env_local_path = repo.join(".env.local");
        std::fs::write(&env_path, format!("DATABASE_SECRET={sentinel}\n")).unwrap();
        std::fs::write(&env_local_path, format!("API_TOKEN={sentinel}\n")).unwrap();

        // Remove all read/write/exec permissions from `.env` so any open() would fail.
        std::fs::set_permissions(&env_path, std::fs::Permissions::from_mode(0o000)).unwrap();

        let detected_result = detect_workspace(repo_root.path());

        // Restore permissions immediately so tempdir cleanup always succeeds.
        let _ = std::fs::set_permissions(&env_path, std::fs::Permissions::from_mode(0o600));

        let (_, repos) = detected_result.unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].env_files, vec![".env", ".env.local"]);

        let detected_json = serde_json::to_string(&repos).unwrap();
        assert!(!detected_json.contains(sentinel));

        // Persist into SQLite and export workspace.toml; verify sentinel never appears anywhere.
        let db_path = db_dir.path().join("kern.db");
        let store = store::Store::open(&db_path).await.unwrap();
        let ws = store
            .create_workspace(store::NewWorkspace {
                name: "SecTest".to_owned(),
                root_path: Some(repo_root.path().to_string_lossy().into_owned()),
                repositories: vec![store::NewRepository {
                    name: repos[0].name.clone(),
                    path: repos[0].path.clone(),
                    stack: store::RepoStack::Rust,
                    package_manager: Some(store::PackageManager::Cargo),
                    commands: store::RepoCommands::default(),
                    port: repos[0].port,
                    env_files: repos[0].env_files.clone(),
                }],
            })
            .await
            .unwrap();

        let exported_toml = store::export_workspace_toml(&ws).unwrap();
        assert!(exported_toml.contains(".env"));
        assert!(exported_toml.contains(".env.local"));
        assert!(!exported_toml.contains(sentinel));
        store.close().await;

        let db_bytes = std::fs::read(&db_path).unwrap();
        assert!(
            !db_bytes
                .windows(sentinel.len())
                .any(|w| w == sentinel.as_bytes()),
            "sentinel secret leaked into SQLite database"
        );
    }
}
