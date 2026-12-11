//! Git worktree lifecycle: base branch detection, safe ref fetching, worktree
//! creation/reuse, manifest fingerprinting and dependency installation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use walkdir::WalkDir;

use crate::changes::{ChangeSet, collect_changes};
use crate::cleanup::{CleanupResult, cleanup_worktrees_on_cancel};
use crate::error::GitError;
use crate::git_cli::{GitCli, GitConfig};

/// Maximum length for generated ASCII branch/path slugs.
pub const MAX_SLUG_LEN: usize = 48;

const SKIP_DIRS: [&str; 7] = [
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "dist",
    "build",
];

static REPO_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();

/// Serializes the git operations that write to one repository's shared state
/// (`fetch` into `refs/kern/bases`, `worktree add`). Features have their own
/// engine gate, but two features of the same repo would otherwise race on the
/// same refs, and a lost `fetch` silently falls back to a stale local base.
///
/// The lock is process-wide because `WorktreeManager` is created per call.
/// Never hold it across `install`, and never take it twice in one call chain.
async fn lock_repo(repo_path: &Path) -> OwnedMutexGuard<()> {
    let key = tokio::fs::canonicalize(repo_path)
        .await
        .unwrap_or_else(|_| repo_path.to_path_buf());
    let gate = {
        let mut locks = REPO_LOCKS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        locks.entry(key).or_default().clone()
    };
    gate.lock_owned().await
}

/// Converts arbitrary text into a safe, bounded lowercase ASCII slug (`[a-z0-9-]`).
pub fn slugify(input: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_len));
    let mut prev_dash = true;
    for ch in input.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "item".to_owned()
    } else {
        trimmed
    }
}

/// Parameters describing the isolated worktree to ensure for one feature and repository.
#[derive(Debug, Clone)]
pub struct WorktreeSpec {
    pub workspace_slug: String,
    pub feature_readable_id: String,
    pub feature_id: String,
    pub feature_slug: String,
    pub repo_name: String,
    pub repo_path: PathBuf,
    pub install_cmd: Option<String>,
    /// Branch name template of the developer step (`{task}` = slug of the task
    /// title). `None` keeps the Kern default `kern/<id>-<slug>`.
    pub branch_template: Option<String>,
}

/// Metadata describing an active isolated worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub repo_path: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    pub base_branch: String,
    pub base_sha: String,
    pub manifest_fingerprint: String,
    pub installed: bool,
}

/// Manages isolated git worktrees without ever mutating the user's checkout or branches.
#[derive(Debug, Clone)]
pub struct WorktreeManager {
    cli: GitCli,
}

impl WorktreeManager {
    pub fn new(config: GitConfig) -> Self {
        Self {
            cli: GitCli::new(config),
        }
    }

    pub fn with_cli(cli: GitCli) -> Self {
        Self { cli }
    }

    pub fn cli(&self) -> &GitCli {
        &self.cli
    }

    pub fn config(&self) -> &GitConfig {
        self.cli.config()
    }

    /// Ensures a worktree and branch exist for `spec`, reusing an existing worktree
    /// at the expected path or creating a fresh one from the updated base branch.
    pub async fn ensure(&self, spec: WorktreeSpec) -> Result<WorktreeInfo, GitError> {
        let (branch, target_path) = self.location(&spec);
        let branch = self.free_branch(&spec, branch, &target_path).await?;

        self.ensure_at_path(
            &spec.repo_path,
            &target_path,
            &branch,
            spec.install_cmd.as_deref(),
        )
        .await
    }

    /// Creates the worktree and branch without running the repository install command.
    ///
    /// Installation is a supervised setup step owned by the executor, so a pnpm
    /// retry or a local-setup failure does not get mixed into checkout creation.
    pub async fn ensure_checkout(&self, mut spec: WorktreeSpec) -> Result<WorktreeInfo, GitError> {
        spec.install_cmd = None;
        self.ensure(spec).await
    }

    /// Returns the new manifest fingerprint when it differs from `info`.
    pub async fn changed_manifest_fingerprint(
        &self,
        info: &WorktreeInfo,
    ) -> Result<Option<String>, GitError> {
        let current = compute_manifest_fingerprint(&info.path).await?;
        if current == info.manifest_fingerprint {
            Ok(None)
        } else {
            Ok(Some(current))
        }
    }

    /// A templated branch name that does not clash with a branch someone else
    /// already owns: a retry of the same task keeps the branch its worktree
    /// has; otherwise `-2`, `-3`… are tried. Untemplated names are returned as
    /// they are (their clash is reported by the creation itself).
    async fn free_branch(
        &self,
        spec: &WorktreeSpec,
        branch: String,
        target_path: &Path,
    ) -> Result<String, GitError> {
        if spec.branch_template.is_none() {
            return Ok(branch);
        }
        if let Some(Some(existing)) =
            find_registered_worktree(&self.cli, &spec.repo_path, target_path).await?
        {
            return Ok(existing);
        }
        for attempt in 1..=MAX_BRANCH_ATTEMPTS {
            let candidate = if attempt == 1 {
                branch.clone()
            } else {
                format!("{branch}-{attempt}")
            };
            let ref_name = format!("refs/heads/{candidate}");
            let taken = self
                .cli
                .run_raw(
                    &spec.repo_path,
                    ["show-ref", "--verify", "--quiet", &ref_name],
                )
                .await?
                .success;
            if !taken {
                return Ok(candidate);
            }
        }
        Err(GitError::BranchAlreadyExists {
            branch,
            repo_path: spec.repo_path.clone(),
        })
    }

    /// The branch and folder of the worktree of one repository of a task.
    fn location(&self, spec: &WorktreeSpec) -> (String, PathBuf) {
        let ws_slug = slugify(&spec.workspace_slug, MAX_SLUG_LEN);
        let feat_dir = sanitize_path_segment(&spec.feature_readable_id, "FEAT");
        let repo_dir = slugify(&spec.repo_name, MAX_SLUG_LEN);

        let feat_id_part = slugify(
            if spec.feature_readable_id.trim().is_empty() {
                &spec.feature_id
            } else {
                &spec.feature_readable_id
            },
            24,
        );
        let slug_part = slugify(&spec.feature_slug, 32);
        let branch = match &spec.branch_template {
            Some(template) => render_branch_template(template, &spec.feature_slug),
            None => format!("kern/{feat_id_part}-{slug_part}"),
        };

        let target_path = self
            .config()
            .worktrees_root
            .join(ws_slug)
            .join(feat_dir)
            .join(repo_dir);

        (branch, target_path)
    }

    /// Like [`Self::ensure_checkout`], starting at the local branch `start` instead of
    /// the base: a task that depends on others sees their work.
    pub async fn ensure_checkout_from(
        &self,
        spec: WorktreeSpec,
        start: &str,
    ) -> Result<WorktreeInfo, GitError> {
        let (branch, target) = self.location(&spec);
        let branch = self.free_branch(&spec, branch, &target).await?;
        let start_ref = format!("refs/heads/{start}");
        let (base_branch, sha) = {
            let _repo = lock_repo(&spec.repo_path).await;
            let (base_branch, _, _) = resolve_base_ref(&self.cli, &spec.repo_path).await?;
            let head = self
                .cli
                .run(&spec.repo_path, ["rev-parse", "--verify", &start_ref])
                .await?;
            (base_branch, head.stdout_lossy().trim().to_owned())
        };
        self.ensure_from_base(
            &spec.repo_path,
            &target,
            &branch,
            (base_branch, start_ref, sha),
            None,
        )
        .await
    }

    /// Ensures a dedicated worktree for a Chat session (`kern/chat-<id>`).
    pub async fn ensure_chat_worktree(
        &self,
        workspace_slug: &str,
        chat_id: &str,
        repo_name: &str,
        repo_path: &Path,
        install_cmd: Option<&str>,
    ) -> Result<WorktreeInfo, GitError> {
        let ws_slug = slugify(workspace_slug, MAX_SLUG_LEN);
        let chat_slug = slugify(chat_id, 36);
        let repo_dir = slugify(repo_name, MAX_SLUG_LEN);
        let branch = format!("kern/chat-{chat_slug}");
        let target_path = self
            .config()
            .worktrees_root
            .join(ws_slug)
            .join(format!("chat-{chat_slug}"))
            .join(repo_dir);

        self.ensure_at_path(repo_path, &target_path, &branch, install_cmd)
            .await
    }

    /// Opens an isolated revision branch from the current remote base of a merged PR.
    pub async fn ensure_reopen_worktree(
        &self,
        spec: WorktreeSpec,
        revision: u32,
        base_branch: &str,
    ) -> Result<WorktreeInfo, GitError> {
        let repo_guard = lock_repo(&spec.repo_path).await;
        verify_git_repo(&self.cli, &spec.repo_path).await?;
        let branch = format!(
            "kern/{}-r{revision}",
            slugify(&spec.feature_id, MAX_SLUG_LEN)
        );
        let target_path = self
            .config()
            .worktrees_root
            .join(slugify(&spec.workspace_slug, MAX_SLUG_LEN))
            .join(sanitize_path_segment(&spec.feature_readable_id, "FEAT"))
            .join(format!("revision-{revision}"))
            .join(slugify(&spec.repo_name, MAX_SLUG_LEN));

        // Pin the starting commit so recovery can reuse an already-created worktree
        // even if the base branch moves before SQLite records it.
        let base_ref = format!("refs/kern/reopens/{branch}");
        let existing = self
            .cli
            .run_raw(&spec.repo_path, ["rev-parse", "--verify", &base_ref])
            .await?;
        let base_sha = if existing.success {
            existing.stdout_lossy().trim().to_owned()
        } else {
            let remote_ref = format!("refs/heads/{base_branch}");
            self.cli
                .run(&spec.repo_path, ["check-ref-format", &remote_ref])
                .await?;
            let refspec = format!("{remote_ref}:{base_ref}");
            self.cli
                .run(&spec.repo_path, ["fetch", "--no-tags", "origin", &refspec])
                .await?;
            self.cli
                .run(&spec.repo_path, ["rev-parse", "--verify", &base_ref])
                .await?
                .stdout_lossy()
                .trim()
                .to_owned()
        };
        drop(repo_guard);
        self.ensure_from_base(
            &spec.repo_path,
            &target_path,
            &branch,
            (base_branch.to_owned(), base_ref, base_sha),
            spec.install_cmd.as_deref(),
        )
        .await
    }

    async fn ensure_at_path(
        &self,
        repo_path: &Path,
        target_path: &Path,
        branch: &str,
        install_cmd: Option<&str>,
    ) -> Result<WorktreeInfo, GitError> {
        let base = {
            let _repo = lock_repo(repo_path).await;
            verify_git_repo(&self.cli, repo_path).await?;
            resolve_base_ref(&self.cli, repo_path).await?
        };
        self.ensure_from_base(repo_path, target_path, branch, base, install_cmd)
            .await
    }

    async fn ensure_from_base(
        &self,
        repo_path: &Path,
        target_path: &Path,
        branch: &str,
        (base_branch, start_point, base_sha): (String, String, String),
        install_cmd: Option<&str>,
    ) -> Result<WorktreeInfo, GitError> {
        let repo_guard = lock_repo(repo_path).await;
        // Check whether this exact worktree already exists and belongs to this branch.
        if let Some(existing_branch) =
            find_registered_worktree(&self.cli, repo_path, target_path).await?
        {
            if existing_branch.as_deref() == Some(branch) && target_path.exists() {
                let fp = compute_manifest_fingerprint(target_path).await?;
                return Ok(WorktreeInfo {
                    repo_path: repo_path.to_path_buf(),
                    path: target_path.to_path_buf(),
                    branch: branch.to_owned(),
                    base_branch,
                    base_sha,
                    manifest_fingerprint: fp,
                    installed: false,
                });
            }
            return Err(GitError::BranchAlreadyExists {
                branch: existing_branch.unwrap_or_else(|| branch.to_owned()),
                repo_path: repo_path.to_path_buf(),
            });
        }

        // If the branch already exists without a matching worktree for this feature, fail clearly.
        let ref_name = format!("refs/heads/{branch}");
        let ref_check = self
            .cli
            .run_raw(repo_path, ["show-ref", "--verify", "--quiet", &ref_name])
            .await?;
        if ref_check.success {
            return Err(GitError::BranchAlreadyExists {
                branch: branch.to_owned(),
                repo_path: repo_path.to_path_buf(),
            });
        }

        if let Some(parent) = target_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let target_str = target_path.to_string_lossy().into_owned();
        self.cli
            .run(
                repo_path,
                ["worktree", "add", "-b", branch, &target_str, &start_point],
            )
            .await?;
        drop(repo_guard);

        let installed = if let Some(cmd) = install_cmd.filter(|c| !c.trim().is_empty()) {
            self.cli.run_install(target_path, cmd).await?;
            true
        } else {
            false
        };

        let manifest_fingerprint = compute_manifest_fingerprint(target_path).await?;

        Ok(WorktreeInfo {
            repo_path: repo_path.to_path_buf(),
            path: target_path.to_path_buf(),
            branch: branch.to_owned(),
            base_branch,
            base_sha,
            manifest_fingerprint,
            installed,
        })
    }

    /// Re-runs `install_cmd` only if the manifest fingerprint in `info.path` changed.
    /// Returns `true` if manifests changed (and install ran when configured).
    pub async fn reinstall_if_manifests_changed(
        &self,
        info: &mut WorktreeInfo,
        install_cmd: Option<&str>,
    ) -> Result<bool, GitError> {
        let current = compute_manifest_fingerprint(&info.path).await?;
        if current == info.manifest_fingerprint {
            return Ok(false);
        }
        if let Some(cmd) = install_cmd.filter(|c| !c.trim().is_empty()) {
            self.cli.run_install(&info.path, cmd).await?;
            info.installed = true;
        }
        info.manifest_fingerprint = current;
        Ok(true)
    }

    /// Computes real working-tree and branch changes from `git status` and `git diff`.
    pub async fn changes(&self, info: &WorktreeInfo) -> Result<ChangeSet, GitError> {
        collect_changes(&self.cli, info).await
    }

    /// Removes clean worktrees (and their unpushed, commit-free `kern/` branches)
    /// while preserving worktrees with uncommitted changes.
    pub async fn cleanup_on_cancel(
        &self,
        worktrees: &[WorktreeInfo],
    ) -> Result<Vec<(PathBuf, CleanupResult)>, GitError> {
        cleanup_worktrees_on_cancel(&self.cli, worktrees).await
    }
}

fn sanitize_path_segment(input: &str, fallback: &str) -> String {
    let cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(MAX_SLUG_LEN)
        .collect();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

async fn verify_git_repo(cli: &GitCli, repo_path: &Path) -> Result<(), GitError> {
    if !repo_path.is_dir() {
        return Err(GitError::InvalidRepository {
            path: repo_path.to_path_buf(),
        });
    }
    let out = cli
        .run_raw(repo_path, ["rev-parse", "--is-inside-work-tree"])
        .await?;
    if !out.success || out.stdout_lossy().trim() != "true" {
        return Err(GitError::InvalidRepository {
            path: repo_path.to_path_buf(),
        });
    }
    Ok(())
}

/// The base new worktrees start from, fetched from `origin` when there is one:
/// `(branch, ref, sha)`. Never touches a user ref.
pub async fn fetch_base_ref(
    cli: &GitCli,
    repo_path: &Path,
) -> Result<(String, String, String), GitError> {
    resolve_base_ref(cli, repo_path).await
}

/// Moves a worktree that has no work of its own yet (HEAD still at `base_sha`
/// and nothing changed) to the newest `base_branch` on `origin`. Returns the
/// new base sha, or `None` when there was nothing to do or the worktree
/// already has work: then the base is the developer's to merge.
pub async fn fast_forward_untouched(
    cli: &GitCli,
    worktree: &Path,
    base_branch: &str,
    base_sha: &str,
) -> Result<Option<String>, GitError> {
    let head = cli.run(worktree, ["rev-parse", "HEAD"]).await?;
    if head.stdout_lossy().trim() != base_sha {
        return Ok(None);
    }
    let status = crate::checkout_state::read_checkout_state(cli, worktree).await?;
    if !status.is_clean() {
        return Ok(None);
    }
    let refspec = format!("+refs/heads/{base_branch}:refs/kern/bases/{base_branch}");
    if !cli
        .run_raw(worktree, ["fetch", "--no-tags", "origin", &refspec])
        .await?
        .success
    {
        return Ok(None);
    }
    let kern_ref = format!("refs/kern/bases/{base_branch}");
    let newest = cli
        .run(worktree, ["rev-parse", "--verify", &kern_ref])
        .await?
        .stdout_lossy()
        .trim()
        .to_owned();
    if newest == base_sha {
        return Ok(None);
    }
    if !cli
        .run_raw(worktree, ["merge", "--ff-only", "--quiet", &newest])
        .await?
        .success
    {
        return Ok(None);
    }
    Ok(Some(newest))
}

/// Detects the base branch (`origin/HEAD` -> `main` -> `master` -> current branch)
/// and updates `refs/kern/bases/<base>` from `origin` without touching any user ref.
async fn resolve_base_ref(
    cli: &GitCli,
    repo_path: &Path,
) -> Result<(String, String, String), GitError> {
    let has_origin = cli
        .run_raw(repo_path, ["remote", "get-url", "origin"])
        .await?
        .success;

    // 1. Detect base branch name.
    let base_branch = detect_base_branch(cli, repo_path, has_origin).await?;

    // 2. If `origin` exists and we have a branch name, fetch directly into `refs/kern/bases/<base>`.
    if has_origin && base_branch != "HEAD" {
        let refspec = format!("+refs/heads/{base_branch}:refs/kern/bases/{base_branch}");
        let fetch = cli
            .run_raw(repo_path, ["fetch", "--no-tags", "origin", &refspec])
            .await?;
        if fetch.success {
            let kern_ref = format!("refs/kern/bases/{base_branch}");
            let sha = cli
                .run(repo_path, ["rev-parse", "--verify", &kern_ref])
                .await?
                .stdout_lossy()
                .trim()
                .to_owned();
            return Ok((base_branch, kern_ref, sha));
        }
        tracing::warn!(
            repo = %repo_path.display(),
            base = %base_branch,
            "fetching the base branch failed; using the local copy, which may be behind origin"
        );
    }

    // 3. Fallback to local base branch or HEAD.
    let candidates = if base_branch == "HEAD" {
        vec!["HEAD".to_owned()]
    } else {
        vec![
            format!("refs/heads/{base_branch}"),
            format!("refs/remotes/origin/{base_branch}"),
            "HEAD".to_owned(),
        ]
    };

    for candidate in candidates {
        let rev = cli
            .run_raw(repo_path, ["rev-parse", "--verify", &candidate])
            .await?;
        if rev.success {
            let sha = rev.stdout_lossy().trim().to_owned();
            return Ok((base_branch, candidate, sha));
        }
    }

    Err(GitError::InvalidRepository {
        path: repo_path.to_path_buf(),
    })
}

async fn detect_base_branch(
    cli: &GitCli,
    repo_path: &Path,
    has_origin: bool,
) -> Result<String, GitError> {
    if has_origin {
        let sym = cli
            .run_raw(
                repo_path,
                [
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )
            .await?;
        if sym.success {
            let raw = sym.stdout_lossy().trim().to_owned();
            if let Some(stripped) = raw.strip_prefix("origin/")
                && !stripped.is_empty()
            {
                return Ok(stripped.to_owned());
            }
        }
    }

    for branch in ["main", "master"] {
        let local_ref = format!("refs/heads/{branch}");
        if cli
            .run_raw(repo_path, ["show-ref", "--verify", "--quiet", &local_ref])
            .await?
            .success
        {
            return Ok(branch.to_owned());
        }
        if has_origin {
            let remote_ref = format!("refs/remotes/origin/{branch}");
            if cli
                .run_raw(repo_path, ["show-ref", "--verify", "--quiet", &remote_ref])
                .await?
                .success
            {
                return Ok(branch.to_owned());
            }
        }
    }

    let current = cli
        .run_raw(repo_path, ["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await?;
    if current.success {
        let name = current.stdout_lossy().trim().to_owned();
        if !name.is_empty() {
            return Ok(name);
        }
    }

    Ok("HEAD".to_owned())
}

async fn find_registered_worktree(
    cli: &GitCli,
    repo_path: &Path,
    target_path: &Path,
) -> Result<Option<Option<String>>, GitError> {
    let out = cli
        .run(repo_path, ["worktree", "list", "--porcelain"])
        .await?;
    let stdout = out.stdout_lossy();
    let canonical_target =
        std::fs::canonicalize(target_path).unwrap_or_else(|_| target_path.to_path_buf());

    let mut current_path: Option<PathBuf> = None;
    let mut current_branch: Option<String> = None;

    for line in stdout.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if let Some(path) = current_path.take() {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                if canon == canonical_target {
                    return Ok(Some(current_branch.take()));
                }
            }
            current_branch = None;
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            current_path = Some(PathBuf::from(p.trim()));
        } else if let Some(b) = line.strip_prefix("branch ") {
            let trimmed = b.trim();
            let short = trimmed
                .strip_prefix("refs/heads/")
                .unwrap_or(trimmed)
                .to_owned();
            current_branch = Some(short);
        }
    }

    Ok(None)
}

/// Checks whether a filename is one of the known dependency manifests.
pub fn is_manifest_file(file_name: &str) -> bool {
    matches!(
        file_name,
        "package.json"
            | "pnpm-lock.yaml"
            | "package-lock.json"
            | "yarn.lock"
            | "bun.lock"
            | "bun.lockb"
            | "Cargo.toml"
            | "Cargo.lock"
            | "pyproject.toml"
            | "go.mod"
            | "go.sum"
    ) || (file_name.starts_with("requirements") && file_name.ends_with(".txt"))
}

/// Computes a deterministic 128-bit hex fingerprint over all manifest files in `root`.
pub async fn compute_manifest_fingerprint(root: &Path) -> Result<String, GitError> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || compute_manifest_fingerprint_sync(&root))
        .await
        .map_err(|err| GitError::Process(err.to_string()))?
}

fn compute_manifest_fingerprint_sync(root: &Path) -> Result<String, GitError> {
    let mut manifests: Vec<(String, PathBuf)> = Vec::new();
    let walker = WalkDir::new(root)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_dir()
                && let Some(name) = entry.file_name().to_str()
                && SKIP_DIRS.contains(&name)
            {
                return false;
            }
            true
        });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        if !is_manifest_file(name) {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            manifests.push((rel_str, entry.path().to_path_buf()));
        }
    }

    manifests.sort_by(|a, b| a.0.cmp(&b.0));

    // Deterministic 128-bit FNV-1a over sorted relative path + file contents.
    const FNV_OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const FNV_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = FNV_OFFSET_BASIS;

    for (rel, full_path) in manifests {
        for &b in rel.as_bytes() {
            hash ^= u128::from(b);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        hash ^= 0u128;
        hash = hash.wrapping_mul(FNV_PRIME);

        let bytes = std::fs::read(&full_path)?;
        for &b in &bytes {
            hash ^= u128::from(b);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        hash ^= 0xffu128;
        hash = hash.wrapping_mul(FNV_PRIME);
    }

    Ok(format!("{hash:032x}"))
}

const MAX_BRANCH_ATTEMPTS: u32 = 50;
const MAX_TASK_SLUG_LEN: usize = 40;

/// Fills a branch template with the slug of the task title.
pub fn render_branch_template(template: &str, task_title: &str) -> String {
    let slug = slugify(task_title, MAX_TASK_SLUG_LEN);
    template.replace("{task}", &slug)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn slugify_bounds_and_normalizes_ascii() {
        assert_eq!(slugify("Add OAuth2 Login!", 48), "add-oauth2-login");
        assert_eq!(slugify("   ///   ", 48), "item");
        assert_eq!(slugify("a".repeat(100).as_str(), 12).len(), 12);
    }

    #[test]
    fn manifest_matcher_recognizes_known_files() {
        assert!(is_manifest_file("package.json"));
        assert!(is_manifest_file("pnpm-lock.yaml"));
        assert!(is_manifest_file("Cargo.toml"));
        assert!(is_manifest_file("Cargo.lock"));
        assert!(is_manifest_file("pyproject.toml"));
        assert!(is_manifest_file("requirements.txt"));
        assert!(is_manifest_file("requirements-dev.txt"));
        assert!(is_manifest_file("go.mod"));
        assert!(is_manifest_file("go.sum"));
        assert!(!is_manifest_file("README.md"));
        assert!(!is_manifest_file("src/main.rs"));
    }
}
