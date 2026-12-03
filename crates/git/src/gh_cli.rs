//! Wrapper around the GitHub CLI (`gh`) for idempotent pull request creation
//! and multi-repo PR cross-linking.

use std::path::{Path, PathBuf};

use agents::SpawnSpec;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::GitError;
use crate::git_cli::{GitCli, GitConfig, map_agent_error};

pub const RELATED_PRS_START: &str = "<!-- kern:related-prs -->";
pub const RELATED_PRS_END: &str = "<!-- /kern:related-prs -->";

/// Reference to a GitHub pull request created or reused by Kern.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrRef {
    pub repo_name: String,
    pub repo_path: PathBuf,
    pub number: u64,
    pub url: String,
    pub reused: bool,
}

/// Supervised executor for the `gh` CLI (binary path is configurable for tests and CLI flags).
#[derive(Debug, Clone)]
pub struct GhCli {
    cli: GitCli,
}

impl GhCli {
    pub fn new(config: GitConfig) -> Self {
        Self {
            cli: GitCli::new(config),
        }
    }

    pub fn from_git_cli(cli: GitCli) -> Self {
        Self { cli }
    }

    pub fn config(&self) -> &GitConfig {
        self.cli.config()
    }

    async fn run_gh<I, S>(&self, cwd: &Path, args: I) -> Result<String, GitError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let args_vec: Vec<String> = args.into_iter().map(Into::into).collect();
        let config = self.cli.config();
        let mut spec = SpawnSpec::new(config.gh_bin.to_string_lossy().into_owned(), cwd);
        spec.args = args_vec.clone();
        spec.env_policy = config.env_policy.clone();
        spec.env_overrides = config.extra_env.clone();

        let output = self
            .cli
            .supervisor()
            .run_to_output(spec, config.git_timeout)
            .await
            .map_err(|err| map_agent_error(err, &config.redactor))?;

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let stderr_raw = if output.stderr.is_empty() {
                stdout
            } else {
                String::from_utf8_lossy(&output.stderr).into_owned()
            };
            return Err(GitError::GhCommandFailed {
                args: config.redactor.redact(&args_vec.join(" ")),
                exit_code: output.status.code(),
                stderr: config.redactor.redact(stderr_raw.trim()),
            });
        }

        Ok(stdout)
    }

    /// Reconciles against GitHub via `gh pr list --head <branch> --state open`
    /// and reuses an existing open PR or creates a new one with `--body-file`.
    pub async fn ensure_pr(
        &self,
        repo_name: &str,
        repo_path: &Path,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<PrRef, GitError> {
        let list_out = self
            .run_gh(
                repo_path,
                [
                    "pr",
                    "list",
                    "--head",
                    branch,
                    "--state",
                    "open",
                    "--json",
                    "number,url",
                ],
            )
            .await?;

        let existing: Vec<GhPrListItem> = serde_json::from_str(list_out.trim())
            .map_err(|err| GitError::Parse(format!("failed to parse gh pr list JSON: {err}")))?;

        if let Some(first) = existing.into_iter().next() {
            return Ok(PrRef {
                repo_name: repo_name.to_owned(),
                repo_path: repo_path.to_path_buf(),
                number: first.number,
                url: first.url,
                reused: true,
            });
        }

        let body_file = write_temp_body_file(body)?;
        let body_path_str = body_file.path().to_string_lossy().into_owned();

        let create_result = self
            .run_gh(
                repo_path,
                [
                    "pr",
                    "create",
                    "--head",
                    branch,
                    "--base",
                    base,
                    "--title",
                    title,
                    "--body-file",
                    &body_path_str,
                ],
            )
            .await;
        drop(body_file);
        create_result?;

        // Re-query the newly created PR to obtain both its number and canonical URL.
        let view_out = self
            .run_gh(repo_path, ["pr", "view", branch, "--json", "number,url"])
            .await?;
        let item: GhPrListItem = serde_json::from_str(view_out.trim())
            .map_err(|err| GitError::Parse(format!("failed to parse gh pr view JSON: {err}")))?;

        Ok(PrRef {
            repo_name: repo_name.to_owned(),
            repo_path: repo_path.to_path_buf(),
            number: item.number,
            url: item.url,
            reused: false,
        })
    }

    /// Idempotently updates the `<!-- kern:related-prs -->` block on every PR
    /// in a multi-repo feature so all PRs link to each other without duplicating blocks.
    pub async fn link_related_prs(&self, prs: &[PrRef]) -> Result<(), GitError> {
        if prs.len() <= 1 {
            return Ok(());
        }

        for pr in prs {
            let others: Vec<&PrRef> = prs
                .iter()
                .filter(|other| !(other.repo_path == pr.repo_path && other.number == pr.number))
                .collect();
            if others.is_empty() {
                continue;
            }

            let num_str = pr.number.to_string();
            let view_out = self
                .run_gh(&pr.repo_path, ["pr", "view", &num_str, "--json", "body"])
                .await?;
            let view_val: Value = serde_json::from_str(view_out.trim()).map_err(|err| {
                GitError::Parse(format!("failed to parse gh pr view body JSON: {err}"))
            })?;
            let current_body = view_val
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default();

            let block = render_related_prs_block(&others);
            let updated_body = upsert_related_prs_block(current_body, &block);

            let body_file = write_temp_body_file(&updated_body)?;
            let body_path_str = body_file.path().to_string_lossy().into_owned();
            let edit_result = self
                .run_gh(
                    &pr.repo_path,
                    ["pr", "edit", &num_str, "--body-file", &body_path_str],
                )
                .await;
            drop(body_file);
            edit_result?;
        }

        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct GhPrListItem {
    number: u64,
    url: String,
}

struct TempBodyFile {
    path: PathBuf,
}

impl TempBodyFile {
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempBodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn write_temp_body_file(content: &str) -> Result<TempBodyFile, GitError> {
    let unique = format!(
        "kern-pr-body-{}-{}.md",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::write(&path, content)?;
    Ok(TempBodyFile { path })
}

pub fn render_related_prs_block(others: &[&PrRef]) -> String {
    let mut lines = Vec::with_capacity(others.len() + 3);
    lines.push(RELATED_PRS_START.to_owned());
    lines.push("### Related PRs".to_owned());
    for other in others {
        lines.push(format!(
            "- **{}**: {} (#{})",
            other.repo_name, other.url, other.number
        ));
    }
    lines.push(RELATED_PRS_END.to_owned());
    lines.join("\n")
}

/// Replaces any existing `<!-- kern:related-prs -->...<!-- /kern:related-prs -->`
/// block in `body`, or appends `block` cleanly if absent.
pub fn upsert_related_prs_block(body: &str, block: &str) -> String {
    if let Some(start_idx) = body.find(RELATED_PRS_START)
        && let Some(end_rel) = body[start_idx..].find(RELATED_PRS_END)
    {
        let end_idx = start_idx + end_rel + RELATED_PRS_END.len();
        let mut out = String::with_capacity(body.len() + block.len());
        out.push_str(&body[..start_idx]);
        out.push_str(block);
        out.push_str(&body[end_idx..]);
        return out;
    }

    let trimmed = body.trim_end();
    if trimmed.is_empty() {
        block.to_owned()
    } else {
        format!("{trimmed}\n\n{block}")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn upsert_related_prs_block_is_idempotent() {
        let pr = PrRef {
            repo_name: "web".to_owned(),
            repo_path: PathBuf::from("/tmp/web"),
            number: 12,
            url: "https://github.com/org/web/pull/12".to_owned(),
            reused: false,
        };
        let block = render_related_prs_block(&[&pr]);
        let first = upsert_related_prs_block("Initial description", &block);
        let second = upsert_related_prs_block(&first, &block);
        assert_eq!(first, second);
        assert_eq!(first.matches(RELATED_PRS_START).count(), 1);
        assert_eq!(first.matches(RELATED_PRS_END).count(), 1);
    }
}
