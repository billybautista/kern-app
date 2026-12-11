//! Idempotent git delivery: secret scanning of staged changes, trailer-guarded
//! commits, fast-forward-only push and PR orchestration.

use std::collections::BTreeSet;
use std::path::Path;

use kern_core::{Redactor, RedactorBuilder};

use crate::error::DeliveryError;
use crate::gh_cli::{GhCli, PrRef};
use crate::git_cli::GitCli;
use crate::worktree::WorktreeInfo;

/// Outcome of [`Delivery::commit_once`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    Created(String),
    Existing(String),
    NothingToCommit,
}

/// Outcome of [`Delivery::push_ff_only`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushOutcome {
    UpToDate,
    Pushed,
}

/// Executes reconciled, secret-safe git delivery steps for feature worktrees.
#[derive(Debug, Clone)]
pub struct Delivery {
    cli: GitCli,
}

impl Delivery {
    pub fn new(cli: GitCli) -> Self {
        Self { cli }
    }

    pub fn cli(&self) -> &GitCli {
        &self.cli
    }

    pub fn gh(&self) -> GhCli {
        GhCli::from_git_cli(self.cli.clone())
    }

    /// Stages all worktree changes (`git add -A`) and scans staged filenames and
    /// staged diff additions for sensitive files and secrets.
    ///
    /// If any secret file or secret value is detected, resets the index cleanly
    /// and returns [`DeliveryError::SecretsStaged`] naming only the file paths.
    pub async fn stage_and_scan(
        &self,
        worktree: &WorktreeInfo,
        repo_dotenv_values: &[String],
    ) -> Result<(), DeliveryError> {
        self.cli.run(&worktree.path, ["add", "-A"]).await?;

        let staged_names_out = self
            .cli
            .run(&worktree.path, ["diff", "--cached", "--name-only", "-z"])
            .await?;

        let mut offending_files: BTreeSet<String> = BTreeSet::new();
        for raw_name in staged_names_out.stdout_bytes.split(|&b| b == 0) {
            if raw_name.is_empty() {
                continue;
            }
            let path = String::from_utf8_lossy(raw_name).into_owned();
            if is_sensitive_file_path(&path) {
                offending_files.insert(path);
            }
        }

        // Build an in-memory redactor containing the caller's dotenv values plus
        // any non-template `.env*` file of the original repo checkout, nested ones included.
        let nested = self
            .cli
            .run(
                &worktree.repo_path,
                ["ls-files", "--others", "--directory", "-z"],
            )
            .await
            .map(|out| untracked_dotenv_paths(&out.stdout_bytes))
            .unwrap_or_default();
        let scan_redactor = build_scan_redactor(&worktree.repo_path, &nested, repo_dotenv_values);
        let base_redactor = &self.cli.config().redactor;

        let diff_out = self
            .cli
            .run(
                &worktree.path,
                ["diff", "--cached", "--unified=0", "--no-color"],
            )
            .await?;
        let diff_text = diff_out.stdout_lossy();
        scan_diff_for_secrets(
            &diff_text,
            base_redactor,
            &scan_redactor,
            &mut offending_files,
        );

        if !offending_files.is_empty() {
            // Leave the index clean so secrets are never left staged.
            let _ = self.cli.run(&worktree.path, ["reset"]).await;
            return Err(DeliveryError::SecretsStaged {
                files: offending_files.into_iter().collect(),
            });
        }

        Ok(())
    }

    /// Creates at most one commit per `(feature_id, step_key)` by first reconciling
    /// `git log base_sha..HEAD` for existing `Kern-Feature` and `Kern-Step` trailers.
    pub async fn commit_once(
        &self,
        worktree: &WorktreeInfo,
        feature_id: &str,
        step_key: &str,
        message: &str,
    ) -> Result<CommitOutcome, DeliveryError> {
        if let Some(existing_sha) =
            find_existing_commit_by_trailers(&self.cli, worktree, feature_id, step_key).await?
        {
            return Ok(CommitOutcome::Existing(existing_sha));
        }

        // Check whether anything is staged for commit.
        let cached_check = self
            .cli
            .run_raw(&worktree.path, ["diff", "--cached", "--quiet"])
            .await?;
        if cached_check.success {
            // The agent may have committed its work itself: that is what ships.
            return Ok(match commits_since_base(&self.cli, worktree).await? {
                Some(head) => CommitOutcome::Existing(head),
                None => CommitOutcome::NothingToCommit,
            });
        }

        let full_message = format_commit_message_with_trailers(message, feature_id, step_key);
        let commit_out = self
            .cli
            .run_raw(&worktree.path, ["commit", "-m", &full_message])
            .await?;
        if !commit_out.success {
            let raw = if commit_out.stderr_bytes.is_empty() {
                commit_out.stdout_lossy()
            } else {
                commit_out.stderr_lossy()
            };
            let details = self.cli.config().redactor.redact(raw.trim());
            return Err(DeliveryError::CommitFailed { details });
        }

        let sha = self
            .cli
            .run(&worktree.path, ["rev-parse", "HEAD"])
            .await?
            .stdout_lossy()
            .trim()
            .to_owned();
        Ok(CommitOutcome::Created(sha))
    }

    /// Pushes `branch` to `origin` strictly as a fast-forward (never `--force`),
    /// reconciling first via `git ls-remote` and `git merge-base --is-ancestor`.
    pub async fn push_ff_only(
        &self,
        worktree: &WorktreeInfo,
        branch: &str,
    ) -> Result<PushOutcome, DeliveryError> {
        let local_sha = self
            .cli
            .run(&worktree.path, ["rev-parse", "HEAD"])
            .await?
            .stdout_lossy()
            .trim()
            .to_owned();

        self.push_commit_ff_only(worktree, branch, &local_sha).await
    }

    /// Pushes exactly the supplied commit, even if the local branch has moved.
    pub async fn push_commit_ff_only(
        &self,
        worktree: &WorktreeInfo,
        branch: &str,
        local_sha: &str,
    ) -> Result<PushOutcome, DeliveryError> {
        let remote_ref = format!("refs/heads/{branch}");
        let ls_out = self
            .cli
            .run(
                &worktree.path,
                ["ls-remote", "--heads", "origin", &remote_ref],
            )
            .await?;
        let ls_stdout = ls_out.stdout_lossy();
        let remote_sha = ls_stdout
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().next())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if let Some(r_sha) = remote_sha {
            if r_sha == local_sha {
                return Ok(PushOutcome::UpToDate);
            }

            // Fetch remote branch tip into a Kern-owned ref so we can verify ancestry safely.
            let fetch_spec = format!("+refs/heads/{branch}:refs/kern/remotes/{branch}");
            let _ = self
                .cli
                .run_raw(
                    &worktree.path,
                    ["fetch", "--no-tags", "origin", &fetch_spec],
                )
                .await;

            let ancestor_check = self
                .cli
                .run_raw(
                    &worktree.path,
                    ["merge-base", "--is-ancestor", &r_sha, local_sha],
                )
                .await?;
            if !ancestor_check.success {
                return Err(DeliveryError::RemoteDiverged {
                    branch: branch.to_owned(),
                    details: format!(
                        "remote ref {r_sha} is not an ancestor of local HEAD {local_sha}"
                    ),
                });
            }
        }

        let push_spec = format!("{local_sha}:{remote_ref}");
        let push_out = self
            .cli
            .run_raw(&worktree.path, ["push", "origin", &push_spec])
            .await?;
        if !push_out.success {
            let stderr = self
                .cli
                .config()
                .redactor
                .redact(push_out.stderr_lossy().trim());
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("non-fast-forward")
                || lower.contains("rejected")
                || lower.contains("fetch first")
            {
                return Err(DeliveryError::RemoteDiverged {
                    branch: branch.to_owned(),
                    details: stderr,
                });
            }
            return Err(DeliveryError::Git(crate::error::GitError::CommandFailed {
                args: format!("push origin {push_spec}"),
                exit_code: push_out.exit_code,
                stderr,
            }));
        }

        Ok(PushOutcome::Pushed)
    }

    /// Whether the branch needs a PR: one is already open, or it has commits over
    /// its base that no merged PR delivered. GitHub rejects a PR otherwise.
    pub async fn needs_pr(
        &self,
        worktree_path: &Path,
        branch: &str,
        base_sha: &str,
    ) -> Result<bool, DeliveryError> {
        let gh = self.gh();
        if gh.has_open_pr(worktree_path, branch).await? {
            return Ok(true);
        }
        let range = format!("{base_sha}..HEAD");
        let ahead = self
            .cli
            .run(worktree_path, ["rev-list", "--count", &range])
            .await?;
        if ahead.stdout_lossy().trim() == "0" {
            return Ok(false);
        }
        let head = self.cli.run(worktree_path, ["rev-parse", "HEAD"]).await?;
        Ok(!gh
            .is_head_merged(worktree_path, branch, head.stdout_lossy().trim())
            .await?)
    }

    /// Reconciles and ensures an open PR exists for `branch` via `gh`.
    pub async fn ensure_pr(
        &self,
        repo_name: &str,
        repo_path: &Path,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<PrRef, DeliveryError> {
        Ok(self
            .gh()
            .ensure_pr(repo_name, repo_path, branch, base, title, body)
            .await?)
    }

    /// Links multi-repo PRs idempotently via `gh pr edit`.
    pub async fn link_related_prs(&self, prs: &[PrRef]) -> Result<(), DeliveryError> {
        Ok(self.gh().link_related_prs(prs).await?)
    }
}

/// Returns `true` if `rel_path` matches a forbidden secret filename pattern.
pub fn is_sensitive_file_path(rel_path: &str) -> bool {
    let file_name = Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(rel_path);
    let lower = file_name.to_ascii_lowercase();

    // `.env` and `.env.*`, except template files `.env.example` / `.env.sample` / `.env.template`.
    if lower == ".env" || lower.starts_with(".env.") {
        if matches!(
            lower.as_str(),
            ".env.example" | ".env.sample" | ".env.template"
        ) || lower.ends_with(".example")
            || lower.ends_with(".sample")
            || lower.ends_with(".template")
        {
            return false;
        }
        return true;
    }

    if lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
    {
        return true;
    }

    if lower == "id_rsa"
        || lower.starts_with("id_rsa.")
        || lower == "id_ed25519"
        || lower.starts_with("id_ed25519.")
        || lower == "id_dsa"
        || lower.starts_with("id_dsa.")
    {
        return true;
    }

    false
}

fn is_dotenv_file(rel_path: &str) -> bool {
    let name = Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(rel_path)
        .to_ascii_lowercase();
    (name == ".env" || name.starts_with(".env.")) && is_sensitive_file_path(&name)
}

/// `.env*` files among `git ls-files --others --directory -z`. Wholly untracked
/// directories such as `node_modules/` come back as one entry and are not walked.
fn untracked_dotenv_paths(listing: &[u8]) -> Vec<String> {
    listing
        .split(|&b| b == 0)
        .filter_map(|raw| std::str::from_utf8(raw).ok())
        .filter(|path| !path.ends_with('/') && is_dotenv_file(path))
        .map(str::to_owned)
        .collect()
}

fn build_scan_redactor(repo_path: &Path, nested: &[String], extra_values: &[String]) -> Redactor {
    let mut builder = RedactorBuilder::new();
    for val in extra_values {
        builder.add_secret(val);
    }
    for rel_path in nested {
        if let Ok(content) = std::fs::read_to_string(repo_path.join(rel_path)) {
            builder.add_dotenv_content(&content);
        }
    }
    // Load any top-level `.env*` files from the repo checkout strictly in memory.
    if let Ok(entries) = std::fs::read_dir(repo_path) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if is_sensitive_file_path(name_str)
                && (name_str.eq_ignore_ascii_case(".env")
                    || name_str.to_ascii_lowercase().starts_with(".env."))
                && let Ok(content) = std::fs::read_to_string(entry.path())
            {
                builder.add_dotenv_content(&content);
            }
        }
    }
    builder.build()
}

fn scan_diff_for_secrets(
    diff_text: &str,
    base_redactor: &Redactor,
    extra_redactor: &Redactor,
    offending: &mut BTreeSet<String>,
) {
    let mut current_file: Option<String> = None;
    for line in diff_text.lines() {
        if let Some(rest) = line.strip_prefix("+++ b/") {
            current_file = Some(rest.to_owned());
            continue;
        }
        if line.starts_with("+++ /dev/null") {
            current_file = None;
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            if line.starts_with("+++") {
                continue;
            }
            let flagged =
                base_redactor.redact(added) != added || extra_redactor.redact(added) != added;
            if flagged && let Some(ref file) = current_file {
                offending.insert(file.clone());
            }
        }
    }
}

/// The worktree's `HEAD` when it has commits the base does not.
async fn commits_since_base(
    cli: &GitCli,
    worktree: &WorktreeInfo,
) -> Result<Option<String>, DeliveryError> {
    let range = format!("{}..HEAD", worktree.base_sha);
    let count = cli
        .run_raw(&worktree.path, ["rev-list", "--count", &range])
        .await?;
    if !count.success || count.stdout_lossy().trim() == "0" {
        return Ok(None);
    }
    let head = cli.run_raw(&worktree.path, ["rev-parse", "HEAD"]).await?;
    if !head.success {
        return Ok(None);
    }
    Ok(Some(head.stdout_lossy().trim().to_owned()))
}

async fn find_existing_commit_by_trailers(
    cli: &GitCli,
    worktree: &WorktreeInfo,
    feature_id: &str,
    step_key: &str,
) -> Result<Option<String>, DeliveryError> {
    let range = format!("{}..HEAD", worktree.base_sha);
    let log_out = cli
        .run_raw(&worktree.path, ["log", "--format=%H%x1f%B%x1e", &range])
        .await?;
    if !log_out.success {
        return Ok(None);
    }

    let expected_feature = format!("Kern-Feature: {feature_id}");
    let expected_step = format!("Kern-Step: {step_key}");

    let stdout = log_out.stdout_lossy();
    for record in stdout.split('\x1e') {
        let trimmed = record.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((sha, body)) = trimmed.split_once('\x1f') else {
            continue;
        };
        let has_feature = body.lines().any(|l| l.trim() == expected_feature);
        let has_step = body.lines().any(|l| l.trim() == expected_step);
        if has_feature && has_step {
            return Ok(Some(sha.trim().to_owned()));
        }
    }

    Ok(None)
}

fn format_commit_message_with_trailers(message: &str, feature_id: &str, step_key: &str) -> String {
    let base = message.trim_end();
    let feature_trailer = format!("Kern-Feature: {feature_id}");
    let step_trailer = format!("Kern-Step: {step_key}");

    let mut out = base.to_owned();
    let needs_feature = !base.lines().any(|l| l.trim() == feature_trailer);
    let needs_step = !base.lines().any(|l| l.trim() == step_trailer);

    if needs_feature || needs_step {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        if needs_feature {
            out.push_str(&feature_trailer);
            if needs_step {
                out.push('\n');
            }
        }
        if needs_step {
            out.push_str(&step_trailer);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn nested_untracked_dotenv_files_are_scanned_without_walking_untracked_dirs() {
        let listing = b"apps/web/.env\0apps/web/.env.local\0apps/web/.env.example\0node_modules/\0src/env.ts\0.env\0";
        assert_eq!(
            untracked_dotenv_paths(listing),
            ["apps/web/.env", "apps/web/.env.local", ".env"]
        );
    }

    #[test]
    fn sensitive_file_matcher_blocks_secrets_and_allows_templates() {
        assert!(is_sensitive_file_path(".env"));
        assert!(is_sensitive_file_path("apps/api/.env.local"));
        assert!(is_sensitive_file_path(".env.production"));
        assert!(is_sensitive_file_path("certs/server.pem"));
        assert!(is_sensitive_file_path("private.key"));
        assert!(is_sensitive_file_path("keys/id_rsa"));
        assert!(is_sensitive_file_path("keys/id_rsa.pub"));
        assert!(is_sensitive_file_path("keystore.p12"));

        assert!(!is_sensitive_file_path(".env.example"));
        assert!(!is_sensitive_file_path(".env.sample"));
        assert!(!is_sensitive_file_path("api/.env.template"));
        assert!(!is_sensitive_file_path("src/main.rs"));
    }
}
