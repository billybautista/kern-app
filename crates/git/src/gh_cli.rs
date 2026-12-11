//! Wrapper around the GitHub CLI (`gh`) for idempotent pull request creation
//! and multi-repo PR cross-linking.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agents::SpawnSpec;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::GitError;
use crate::git_cli::{GitCli, GitConfig, map_agent_error};

pub const RELATED_PRS_START: &str = "<!-- kern:related-prs -->";
pub const RELATED_PRS_END: &str = "<!-- /kern:related-prs -->";
pub const DO_NOT_MERGE_START: &str = "<!-- kern:do-not-merge -->";
pub const DO_NOT_MERGE_END: &str = "<!-- /kern:do-not-merge -->";

/// How long `gh auth status` may take: it asks GitHub whether the token works.
pub const GH_AUTH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether `gh` can open pull requests for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhAuth {
    LoggedIn,
    /// Not logged in, or the saved token no longer works.
    LoggedOut,
    /// `gh` is not installed or not on `PATH`.
    Missing,
    /// It could not tell, for instance without network.
    Unknown,
}

/// Reads the answer of `gh auth status` without keeping any of its text.
pub fn classify_gh_auth(success: bool, output: &str) -> GhAuth {
    if success {
        return GhAuth::LoggedIn;
    }
    let text = output.to_ascii_lowercase();
    let offline = [
        "error connecting",
        "could not resolve",
        "timeout",
        "timed out",
        "network",
    ];
    if offline.iter().any(|needle| text.contains(needle)) {
        return GhAuth::Unknown;
    }
    let logged_out = [
        "not logged in",
        "gh auth login",
        "token",
        "failed to log in",
    ];
    if logged_out.iter().any(|needle| text.contains(needle)) {
        return GhAuth::LoggedOut;
    }
    GhAuth::Unknown
}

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

    /// Whether `gh` is logged in to GitHub. Its output names the account, so
    /// it is only classified here and then dropped.
    pub async fn auth_status(&self) -> GhAuth {
        let config = self.cli.config();
        let mut spec = SpawnSpec::new(config.gh_bin.to_string_lossy().into_owned(), Path::new("/"));
        spec.args = vec!["auth".to_owned(), "status".to_owned()];
        spec.env_policy = config.env_policy.clone();
        spec.env_overrides = config.extra_env.clone();
        match self
            .cli
            .supervisor()
            .run_to_output(spec, GH_AUTH_TIMEOUT)
            .await
        {
            Ok(output) => {
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stderr));
                classify_gh_auth(output.status.success(), &text)
            }
            Err(agents::AgentError::ProcessSpawn { .. }) => GhAuth::Missing,
            Err(_) => GhAuth::Unknown,
        }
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

    async fn list_branch_prs<T: serde::de::DeserializeOwned>(
        &self,
        repo_path: &Path,
        branch: &str,
        state: &str,
        fields: &str,
    ) -> Result<Vec<T>, GitError> {
        let out = self
            .run_gh(
                repo_path,
                [
                    "pr", "list", "--head", branch, "--state", state, "--json", fields,
                ],
            )
            .await?;
        serde_json::from_str(out.trim())
            .map_err(|err| GitError::Parse(format!("failed to parse gh pr list JSON: {err}")))
    }

    pub async fn has_open_pr(&self, repo_path: &Path, branch: &str) -> Result<bool, GitError> {
        let open: Vec<GhPrListItem> = self
            .list_branch_prs(repo_path, branch, "open", "number,url")
            .await?;
        Ok(!open.is_empty())
    }

    /// Whether a merged PR of `branch` already delivered `head_sha`. Compares the
    /// PR head, so it also holds after a squash or rebase merge.
    pub async fn is_head_merged(
        &self,
        repo_path: &Path,
        branch: &str,
        head_sha: &str,
    ) -> Result<bool, GitError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct MergedHead {
            head_ref_oid: String,
        }
        let merged: Vec<MergedHead> = self
            .list_branch_prs(repo_path, branch, "merged", "headRefOid")
            .await?;
        Ok(merged.iter().any(|pr| pr.head_ref_oid == head_sha))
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
        let existing: Vec<GhPrListItem> = self
            .list_branch_prs(repo_path, branch, "open", "number,url")
            .await?;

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

    /// The state of a pull request (`OPEN`, `MERGED`, `CLOSED`) and its base.
    pub async fn pr_state(
        &self,
        repo_path: &Path,
        number: u64,
    ) -> Result<(String, String), GitError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PullRequestState {
            state: String,
            base_ref_name: String,
        }
        let output = self
            .run_gh(
                repo_path,
                [
                    "pr",
                    "view",
                    &number.to_string(),
                    "--json",
                    "state,baseRefName",
                ],
            )
            .await?;
        let pr: PullRequestState = serde_json::from_str(&output)
            .map_err(|err| GitError::Parse(format!("failed to parse PR state: {err}")))?;
        Ok((pr.state, pr.base_ref_name))
    }

    /// Points a pull request at another base branch.
    pub async fn retarget_pr(
        &self,
        repo_path: &Path,
        number: u64,
        base: &str,
    ) -> Result<(), GitError> {
        self.run_gh(
            repo_path,
            ["pr", "edit", &number.to_string(), "--base", base],
        )
        .await
        .map(|_| ())
    }

    /// Leaves a comment on a pull request.
    pub async fn comment_pr(
        &self,
        repo_path: &Path,
        number: u64,
        body: &str,
    ) -> Result<(), GitError> {
        let body_file = write_temp_body_file(body)?;
        let body_path = body_file.path().to_string_lossy().into_owned();
        let result = self
            .run_gh(
                repo_path,
                [
                    "pr",
                    "comment",
                    &number.to_string(),
                    "--body-file",
                    &body_path,
                ],
            )
            .await;
        drop(body_file);
        result.map(|_| ())
    }

    /// Returns the base branch when this PR was merged.
    pub async fn merged_pr_base(
        &self,
        repo_path: &Path,
        number: u64,
    ) -> Result<Option<String>, GitError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PullRequestState {
            state: String,
            base_ref_name: String,
        }
        let output = self
            .run_gh(
                repo_path,
                [
                    "pr",
                    "view",
                    &number.to_string(),
                    "--json",
                    "state,baseRefName",
                ],
            )
            .await?;
        let pr: PullRequestState = serde_json::from_str(&output)
            .map_err(|err| GitError::Parse(format!("failed to parse PR state: {err}")))?;
        match pr.state.as_str() {
            "MERGED" => Ok(Some(pr.base_ref_name)),
            "OPEN" | "CLOSED" => Ok(None),
            _ => Err(GitError::Parse("unknown PR state".to_owned())),
        }
    }

    pub async fn pull_request_body(
        &self,
        repo_path: &Path,
        number: u64,
    ) -> Result<String, GitError> {
        let num_str = number.to_string();
        let view_out = self
            .run_gh(repo_path, ["pr", "view", &num_str, "--json", "body"])
            .await?;
        let view_val: Value = serde_json::from_str(view_out.trim()).map_err(|err| {
            GitError::Parse(format!("failed to parse gh pr view body JSON: {err}"))
        })?;
        Ok(view_val
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    pub async fn set_pull_request_body(
        &self,
        repo_path: &Path,
        number: u64,
        body: &str,
    ) -> Result<(), GitError> {
        let num_str = number.to_string();
        let body_file = write_temp_body_file(body)?;
        let body_path_str = body_file.path().to_string_lossy().into_owned();
        let edit_result = self
            .run_gh(
                repo_path,
                ["pr", "edit", &num_str, "--body-file", &body_path_str],
            )
            .await;
        drop(body_file);
        edit_result?;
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

static PR_BODY_SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes the PR body to a new file. The clock is not unique enough when two
/// features open a pull request in the same process, and a shared path lets one
/// body replace the other before `gh` reads it.
fn write_temp_body_file(content: &str) -> Result<TempBodyFile, GitError> {
    for _ in 0..8 {
        let seq = PR_BODY_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("kern-pr-body-{}-{seq}.md", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(content.as_bytes())?;
                return Ok(TempBodyFile { path });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(GitError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique PR body file",
    )))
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

pub fn render_do_not_merge_notice(criteria: &[String]) -> String {
    let mut lines = Vec::with_capacity(criteria.len() + 3);
    lines.push(DO_NOT_MERGE_START.to_owned());
    lines.push("No mergear. Criterios pendientes de verificación manual:".to_owned());
    for criterion in criteria {
        lines.push(format!("- {criterion}"));
    }
    lines.push(DO_NOT_MERGE_END.to_owned());
    lines.join("\n")
}

/// Removes one delimited Kern block and the blank line that followed it.
pub fn remove_delimited_block(body: &str, start: &str, end: &str) -> String {
    let Some(start_idx) = body.find(start) else {
        return body.to_owned();
    };
    let Some(end_rel) = body[start_idx..].find(end) else {
        return body.to_owned();
    };
    let end_idx = start_idx + end_rel + end.len();
    let mut rest = body[end_idx..].to_owned();
    while rest.starts_with('\n') {
        rest.remove(0);
    }
    format!("{}{rest}", &body[..start_idx])
}

/// Inserts `block` once. A leading block stays at the top of the body.
pub fn upsert_delimited_block(
    body: &str,
    start: &str,
    end: &str,
    block: &str,
    leading: bool,
) -> String {
    let stripped = remove_delimited_block(body, start, end);
    let rest = stripped.trim();
    if rest.is_empty() {
        return block.to_owned();
    }
    if leading {
        format!("{block}\n\n{rest}")
    } else {
        format!("{rest}\n\n{block}")
    }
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
mod gh_auth_tests {
    use super::*;

    #[test]
    fn a_successful_status_is_logged_in() {
        assert_eq!(
            classify_gh_auth(
                true,
                "github.com\n  Logged in to github.com account someone"
            ),
            GhAuth::LoggedIn
        );
    }

    #[test]
    fn no_account_or_a_bad_token_is_logged_out() {
        assert_eq!(
            classify_gh_auth(
                false,
                "You are not logged into any GitHub hosts. To log in, run: gh auth login"
            ),
            GhAuth::LoggedOut
        );
        assert_eq!(
            classify_gh_auth(
                false,
                "X Failed to log in to github.com account someone\n- The token in keyring is invalid."
            ),
            GhAuth::LoggedOut
        );
    }

    #[test]
    fn a_network_failure_is_unknown() {
        assert_eq!(
            classify_gh_auth(
                false,
                "X Failed to log in: error connecting to api.github.com"
            ),
            GhAuth::Unknown
        );
        assert_eq!(classify_gh_auth(false, "something else"), GhAuth::Unknown);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn do_not_merge_notice_replaces_only_its_block() {
        let notice = render_do_not_merge_notice(&["AC-2".to_owned(), "AC-9".to_owned()]);
        let body = "Edited PR body text";
        let with_notice =
            upsert_delimited_block(body, DO_NOT_MERGE_START, DO_NOT_MERGE_END, &notice, true);
        let again = upsert_delimited_block(
            &with_notice,
            DO_NOT_MERGE_START,
            DO_NOT_MERGE_END,
            &notice,
            true,
        );
        assert_eq!(again.matches(DO_NOT_MERGE_START).count(), 1);
        assert!(again.starts_with(DO_NOT_MERGE_START));
        assert!(again.contains("AC-2"));
        let cleared = remove_delimited_block(&again, DO_NOT_MERGE_START, DO_NOT_MERGE_END);
        assert_eq!(cleared, body);
    }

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

    #[test]
    fn concurrent_pr_body_files_keep_their_own_contents() {
        let handles: Vec<_> = (0..32)
            .map(|i| {
                std::thread::spawn(move || {
                    let body = format!("body-{i}");
                    let file = write_temp_body_file(&body).unwrap();
                    let read = std::fs::read_to_string(file.path()).unwrap();
                    let path = file.path().to_path_buf();
                    drop(file);
                    (path, read, body)
                })
            })
            .collect();
        let mut paths = std::collections::BTreeSet::new();
        for handle in handles {
            let (path, read, body) = handle.join().unwrap();
            assert_eq!(read, body);
            assert!(paths.insert(path));
        }
        assert_eq!(paths.len(), 32);
    }
}
