//! What a checkout holds beyond what is pushed: the branch and its upstream,
//! commits not pushed yet, and staged, unstaged, untracked or conflicted files.
//!
//! Read with `git status --porcelain=v2 --branch -z`, which never writes to the
//! index or the working tree.

use std::path::Path;

use crate::error::GitError;
use crate::git_cli::GitCli;
use crate::worktree::fetch_base_ref;

/// One changed file and its one-letter status (`M`, `A`, `D`, `R`, `C`, `T`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub status: char,
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckoutState {
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    /// `None` when the repository has no commit yet.
    pub head_sha: Option<String>,
    pub upstream: Option<String>,
    /// Commits on the branch that the upstream does not have.
    pub ahead: u32,
    /// Commits on the upstream that the branch does not have.
    pub behind: u32,
    pub staged: Vec<StatusEntry>,
    pub unstaged: Vec<StatusEntry>,
    pub untracked: Vec<String>,
    pub conflicted: Vec<String>,
}

impl CheckoutState {
    /// Files with work that is not in any commit.
    pub fn uncommitted_files(&self) -> usize {
        let mut paths: Vec<&str> = self
            .staged
            .iter()
            .chain(&self.unstaged)
            .map(|entry| entry.path.as_str())
            .chain(self.untracked.iter().map(String::as_str))
            .chain(self.conflicted.iter().map(String::as_str))
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths.len()
    }

    pub fn is_clean(&self) -> bool {
        self.uncommitted_files() == 0
    }
}

/// Reads the state of the checkout at `repo`.
pub async fn read_checkout_state(cli: &GitCli, repo: &Path) -> Result<CheckoutState, GitError> {
    let out = cli
        .run(
            repo,
            [
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--untracked-files=all",
            ],
        )
        .await?;
    Ok(parse_status_v2(&out.stdout_bytes))
}

/// Parses `git status --porcelain=v2 --branch -z`.
pub fn parse_status_v2(bytes: &[u8]) -> CheckoutState {
    let mut state = CheckoutState::default();
    let mut records = bytes.split(|&byte| byte == 0);
    while let Some(record) = records.next() {
        let line = String::from_utf8_lossy(record);
        if let Some(header) = line.strip_prefix("# ") {
            parse_header(header, &mut state);
            continue;
        }
        let mut fields = line.splitn(2, ' ');
        let kind = fields.next().unwrap_or_default();
        let rest = fields.next().unwrap_or_default();
        match kind {
            "1" => push_change(&mut state, rest, 8),
            "2" => {
                push_change(&mut state, rest, 9);
                // A rename is followed by the path it had before.
                let _ = records.next();
            }
            "u" => {
                if let Some(path) = rest.splitn(10, ' ').nth(9) {
                    state.conflicted.push(path.to_owned());
                }
            }
            "?" => state.untracked.push(rest.to_owned()),
            _ => {}
        }
    }
    state
}

fn parse_header(header: &str, state: &mut CheckoutState) {
    let Some((key, value)) = header.split_once(' ') else {
        return;
    };
    match key {
        "branch.oid" if value != "(initial)" => state.head_sha = Some(value.to_owned()),
        "branch.head" if value != "(detached)" => state.branch = Some(value.to_owned()),
        "branch.upstream" => state.upstream = Some(value.to_owned()),
        "branch.ab" => {
            for part in value.split(' ') {
                if let Some(count) = part.strip_prefix('+') {
                    state.ahead = count.parse().unwrap_or(0);
                } else if let Some(count) = part.strip_prefix('-') {
                    state.behind = count.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}

/// `rest` is a changed-entry record without its kind: `XY` then `fields - 1`
/// space-separated fields, then the path (which may contain spaces).
fn push_change(state: &mut CheckoutState, rest: &str, fields: usize) {
    let mut parts = rest.splitn(fields, ' ');
    let xy: Vec<char> = parts.next().unwrap_or_default().chars().collect();
    let Some(path) = parts.nth(fields - 2) else {
        return;
    };
    let (Some(&staged), Some(&unstaged)) = (xy.first(), xy.get(1)) else {
        return;
    };
    if staged != '.' {
        state.staged.push(StatusEntry {
            status: staged,
            path: path.to_owned(),
        });
    }
    if unstaged != '.' {
        state.unstaged.push(StatusEntry {
            status: unstaged,
            path: path.to_owned(),
        });
    }
}

/// What a checkout has that a new worktree, which starts from the base branch
/// on `origin`, would not get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalWork {
    pub branch: Option<String>,
    /// The branch new worktrees start from.
    pub base_branch: String,
    /// Commits in HEAD that the base does not have.
    pub commits_missing: u32,
    pub uncommitted_files: usize,
}

impl LocalWork {
    pub fn is_empty(&self) -> bool {
        self.commits_missing == 0 && self.uncommitted_files == 0
    }

    pub fn on_base_branch(&self) -> bool {
        self.branch.as_deref() == Some(self.base_branch.as_str())
    }
}

/// Compares the checkout at `repo` with the base new worktrees start from.
/// Fetches that base from `origin` first, without touching any user ref.
pub async fn local_work(cli: &GitCli, repo: &Path) -> Result<LocalWork, GitError> {
    let state = read_checkout_state(cli, repo).await?;
    let (base_branch, base_ref, _) = fetch_base_ref(cli, repo).await?;
    let commits_missing = if state.head_sha.is_some() {
        let range = format!("{base_ref}..HEAD");
        let out = cli.run(repo, ["rev-list", "--count", &range]).await?;
        out.stdout_lossy().trim().parse().unwrap_or(0)
    } else {
        0
    };
    Ok(LocalWork {
        branch: state.branch.clone(),
        base_branch,
        commits_missing,
        uncommitted_files: state.uncommitted_files(),
    })
}

/// Commits `paths` of the checkout at `repo` on its current branch and pushes
/// that branch to `base_branch` on `origin`, never forcing. Only those paths go
/// in the commit, even if other files are staged. Returns the new commit, or
/// `None` when there was nothing to commit and only the push was left.
pub async fn commit_and_push_to_base(
    cli: &GitCli,
    repo: &Path,
    base_branch: &str,
    paths: &[String],
    message: &str,
) -> Result<Option<String>, GitError> {
    let mut commit = None;
    if !paths.is_empty() {
        let mut add = vec!["add", "-A", "--"];
        add.extend(paths.iter().map(String::as_str));
        cli.run(repo, add).await?;
        let mut args = vec!["commit", "--quiet", "-m", message, "--"];
        args.extend(paths.iter().map(String::as_str));
        cli.run(repo, args).await?;
        let head = cli.run(repo, ["rev-parse", "HEAD"]).await?;
        commit = Some(head.stdout_lossy().trim().to_owned());
    }
    let target = format!("HEAD:refs/heads/{base_branch}");
    cli.run(repo, ["push", "--quiet", "origin", &target])
        .await?;
    Ok(commit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(records: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for record in records {
            bytes.extend_from_slice(record.as_bytes());
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn reads_branch_upstream_and_counts() {
        let state = parse_status_v2(&status(&[
            "# branch.oid 462b9da0000000000000000000000000000000000",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
        ]));
        assert_eq!(state.branch.as_deref(), Some("main"));
        assert_eq!(state.upstream.as_deref(), Some("origin/main"));
        assert_eq!((state.ahead, state.behind), (2, 1));
        assert!(state.head_sha.is_some());
        assert!(state.is_clean());
    }

    #[test]
    fn detached_and_initial_have_no_branch_or_head() {
        let state = parse_status_v2(&status(&[
            "# branch.oid (initial)",
            "# branch.head (detached)",
        ]));
        assert_eq!(state.branch, None);
        assert_eq!(state.head_sha, None);
    }

    #[test]
    fn splits_staged_unstaged_untracked_and_conflicts() {
        let state = parse_status_v2(&status(&[
            "# branch.head main",
            "1 A. N... 000000 100644 100644 0000000 1111111 app/page.tsx",
            "1 .M N... 100644 100644 100644 1111111 1111111 README.md",
            "1 MM N... 100644 100644 100644 1111111 2222222 lib/with space.ts",
            "2 R. N... 100644 100644 100644 1111111 1111111 R100 lib/new.ts",
            "lib/old.ts",
            "u UU N... 100644 100644 100644 100644 1111111 2222222 3333333 types/index.ts",
            "? notes.md",
        ]));
        let staged: Vec<(char, &str)> = state
            .staged
            .iter()
            .map(|entry| (entry.status, entry.path.as_str()))
            .collect();
        assert_eq!(
            staged,
            vec![
                ('A', "app/page.tsx"),
                ('M', "lib/with space.ts"),
                ('R', "lib/new.ts")
            ]
        );
        let unstaged: Vec<(char, &str)> = state
            .unstaged
            .iter()
            .map(|entry| (entry.status, entry.path.as_str()))
            .collect();
        assert_eq!(
            unstaged,
            vec![('M', "README.md"), ('M', "lib/with space.ts")]
        );
        assert_eq!(state.conflicted, vec!["types/index.ts"]);
        assert_eq!(state.untracked, vec!["notes.md"]);
        // A file both staged and changed again counts once.
        assert_eq!(state.uncommitted_files(), 6);
    }
}
