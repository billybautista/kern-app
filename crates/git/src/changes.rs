//! Real change detection built exclusively from `git status` and `git diff`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::GitError;
use crate::git_cli::GitCli;
use crate::worktree::WorktreeInfo;

/// Classification of a file change in a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

/// One changed file detected via git.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    pub status: FileChangeStatus,
    pub additions: u64,
    pub deletions: u64,
}

/// Complete set of changes detected in a worktree relative to its base commit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSet {
    pub files: Vec<FileChange>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Inspects `worktree.path` using `git status --porcelain=v2 -z` and
/// `git diff --numstat <base_sha>` (plus committed diff vs `base_sha`).
pub async fn collect_changes(cli: &GitCli, info: &WorktreeInfo) -> Result<ChangeSet, GitError> {
    collect_changes_against(cli, &info.path, &info.base_sha).await
}

/// The changes of a checkout that has no worktree: what differs from `HEAD`.
pub async fn collect_checkout_changes(cli: &GitCli, path: &Path) -> Result<ChangeSet, GitError> {
    collect_changes_against(cli, path, "HEAD").await
}

async fn collect_changes_against(
    cli: &GitCli,
    root: &Path,
    base: &str,
) -> Result<ChangeSet, GitError> {
    let mut statuses: BTreeMap<String, FileChangeStatus> = BTreeMap::new();

    // 1. Committed + working-tree diff against base_sha for tracked files.
    let name_status = cli.run(root, ["diff", "--name-status", "-z", base]).await?;
    parse_diff_name_status_z(&name_status.stdout_bytes, &mut statuses);

    // 2. Live working tree status (catches untracked, staged-only, renamed, etc.).
    let status_out = cli
        .run(
            root,
            ["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    parse_porcelain_v2_z(&status_out.stdout_bytes, &mut statuses);

    // 3. Line counts from `git diff --numstat -z <base_sha>`.
    let numstat_out = cli.run(root, ["diff", "--numstat", "-z", base]).await?;
    let line_counts = parse_numstat_z(&numstat_out.stdout_bytes);

    let mut files = Vec::with_capacity(statuses.len());
    for (path, status) in statuses {
        let (additions, deletions) = if let Some(&(add, del)) = line_counts.get(&path) {
            (add, del)
        } else if status == FileChangeStatus::Untracked {
            (count_untracked_lines(root, &path), 0)
        } else {
            (0, 0)
        };
        files.push(FileChange {
            path,
            status,
            additions,
            deletions,
        });
    }

    Ok(ChangeSet { files })
}

fn parse_diff_name_status_z(bytes: &[u8], out: &mut BTreeMap<String, FileChangeStatus>) {
    let mut parts = bytes.split(|&b| b == 0).peekable();
    while let Some(code_bytes) = parts.next() {
        if code_bytes.is_empty() {
            continue;
        }
        let code = String::from_utf8_lossy(code_bytes);
        let first = code.chars().next();
        match first {
            Some('R') | Some('C') => {
                let _old = parts.next();
                if let Some(new_path) = parts.next() {
                    let p = String::from_utf8_lossy(new_path).into_owned();
                    out.insert(
                        p,
                        if first == Some('R') {
                            FileChangeStatus::Renamed
                        } else {
                            FileChangeStatus::Added
                        },
                    );
                }
            }
            Some('A') => {
                if let Some(path) = parts.next() {
                    out.insert(
                        String::from_utf8_lossy(path).into_owned(),
                        FileChangeStatus::Added,
                    );
                }
            }
            Some('D') => {
                if let Some(path) = parts.next() {
                    out.insert(
                        String::from_utf8_lossy(path).into_owned(),
                        FileChangeStatus::Deleted,
                    );
                }
            }
            Some(_) => {
                if let Some(path) = parts.next() {
                    out.insert(
                        String::from_utf8_lossy(path).into_owned(),
                        FileChangeStatus::Modified,
                    );
                }
            }
            None => {}
        }
    }
}

fn parse_porcelain_v2_z(bytes: &[u8], out: &mut BTreeMap<String, FileChangeStatus>) {
    let mut entries = bytes.split(|&b| b == 0);
    while let Some(entry_bytes) = entries.next() {
        if entry_bytes.is_empty() {
            continue;
        }
        let entry = String::from_utf8_lossy(entry_bytes);
        if let Some(rest) = entry.strip_prefix("? ") {
            out.entry(rest.to_owned())
                .or_insert(FileChangeStatus::Untracked);
        } else if let Some(rest) = entry.strip_prefix("1 ") {
            // `1 XY sub mH mI mW hH hI path` -> 8 space-separated fields before path.
            let mut fields = rest.splitn(8, ' ');
            let xy = fields.next().unwrap_or("");
            let path = fields.nth(6).unwrap_or("");
            if !path.is_empty() {
                let status = classify_xy(xy);
                out.entry(path.to_owned()).or_insert(status);
            }
        } else if let Some(rest) = entry.strip_prefix("2 ") {
            // `2 XY sub mH mI mW hH hI Xscore path\0origPath\0` -> 9 fields before path.
            let mut fields = rest.splitn(9, ' ');
            let _xy = fields.next();
            let path = fields.nth(7).unwrap_or("");
            let _orig_path = entries.next();
            if !path.is_empty() {
                out.insert(path.to_owned(), FileChangeStatus::Renamed);
            }
        } else if let Some(rest) = entry.strip_prefix("u ") {
            let mut fields = rest.splitn(10, ' ');
            let path = fields.nth(9).unwrap_or("");
            if !path.is_empty() {
                out.insert(path.to_owned(), FileChangeStatus::Modified);
            }
        }
    }
}

fn classify_xy(xy: &str) -> FileChangeStatus {
    let mut chars = xy.chars();
    let x = chars.next().unwrap_or('.');
    let y = chars.next().unwrap_or('.');
    if x == 'A' || y == 'A' {
        FileChangeStatus::Added
    } else if x == 'D' || y == 'D' {
        FileChangeStatus::Deleted
    } else if x == 'R' || y == 'R' {
        FileChangeStatus::Renamed
    } else {
        FileChangeStatus::Modified
    }
}

fn parse_numstat_z(bytes: &[u8]) -> BTreeMap<String, (u64, u64)> {
    let mut map = BTreeMap::new();
    let mut parts = bytes.split(|&b| b == 0);
    while let Some(part) = parts.next() {
        if part.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(part);
        let mut cols = line.splitn(3, '\t');
        let add_str = cols.next().unwrap_or("0");
        let del_str = cols.next().unwrap_or("0");
        let path_col = cols.next().unwrap_or("");
        let additions = add_str.parse::<u64>().unwrap_or(0);
        let deletions = del_str.parse::<u64>().unwrap_or(0);

        let path = if path_col.is_empty() {
            // Rename format under `-z`: `add\tdel\t\0old\0new\0`
            let _old = parts.next();
            match parts.next() {
                Some(new_p) => String::from_utf8_lossy(new_p).into_owned(),
                None => continue,
            }
        } else {
            path_col.to_owned()
        };
        map.insert(path, (additions, deletions));
    }
    map
}

/// Diff of the worktree against `base_sha`, including untracked eligible files.
/// Does not stage or otherwise modify the index. Sensitive paths are omitted.
pub async fn diff_for_review(
    cli: &GitCli,
    worktree: &Path,
    base_sha: &str,
) -> Result<String, GitError> {
    let prefix = cli.run(worktree, ["rev-parse", "--show-prefix"]).await?;
    if !prefix
        .stdout_lossy()
        .trim_end_matches(['\r', '\n'])
        .is_empty()
    {
        return Err(GitError::InvalidRepository {
            path: worktree.to_owned(),
        });
    }
    let tracked = cli
        .run(
            worktree,
            [
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--submodule=short",
                "--find-renames",
                "-l0",
                "--name-status",
                "-z",
                base_sha,
                "--",
            ],
        )
        .await?;
    let mut out = String::new();
    let mut allowed = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    let mut fields = review_paths(&tracked.stdout_bytes);
    while let Some(status) = fields.next() {
        let count = match status?.as_bytes().first() {
            Some(b'R' | b'C') => 2,
            Some(b'A' | b'D' | b'M' | b'T' | b'U' | b'X' | b'B') => 1,
            _ => return Err(GitError::Parse("invalid review diff status".to_owned())),
        };
        let paths = fields.by_ref().take(count).collect::<Result<Vec<_>, _>>()?;
        if paths.len() != count {
            return Err(GitError::Parse("missing review diff path".to_owned()));
        }
        if paths
            .iter()
            .any(|path| crate::delivery::is_sensitive_file_path(path))
        {
            for path in paths {
                out.push_str(&format!("# omitido por ser sensible: {path:?}\n"));
                excluded.insert(path);
            }
        } else {
            allowed.extend(paths);
        }
    }
    if allowed.iter().any(|path| !excluded.contains(path)) {
        let mut args = vec![
            "diff".to_owned(),
            "--no-ext-diff".to_owned(),
            "--no-textconv".to_owned(),
            "--submodule=short".to_owned(),
            "--find-renames".to_owned(),
            base_sha.to_owned(),
            "--".to_owned(),
        ];
        args.extend(
            allowed
                .difference(&excluded)
                .map(|path| format!(":(top,literal){path}")),
        );
        args.extend(
            excluded
                .iter()
                .map(|path| format!(":(top,exclude,literal){path}")),
        );
        out.push_str(&cli.run(worktree, args).await?.stdout_lossy());
    }

    let untracked = cli
        .run(
            worktree,
            ["ls-files", "--others", "--exclude-standard", "-z"],
        )
        .await?;
    for path in review_paths(&untracked.stdout_bytes) {
        let path = path?;
        if excluded.contains(path) || crate::delivery::is_sensitive_file_path(path) {
            out.push_str(&format!("# omitido por ser sensible: {path:?}\n"));
            continue;
        }
        // Git can enumerate embedded repositories as directory entries. A no-index
        // directory diff would recurse outside the admitted file list.
        let kind = tokio::fs::symlink_metadata(worktree.join(path))
            .await?
            .file_type();
        if kind.is_dir() {
            continue;
        }
        if !kind.is_file() && !kind.is_symlink() {
            return Err(GitError::Parse(format!(
                "unsupported review diff entry: {path:?}"
            )));
        }
        let literal_path = format!("./{path}");
        let generated = cli
            .run_raw(
                worktree,
                [
                    "diff",
                    "--no-index",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                    "/dev/null",
                    &literal_path,
                ],
            )
            .await?;
        if !matches!(generated.exit_code, Some(0 | 1))
            || (generated.exit_code == Some(1) && generated.stdout_bytes.is_empty())
        {
            return Err(GitError::CommandFailed {
                args: format!("diff --no-index -- {path}"),
                exit_code: generated.exit_code,
                stderr: generated.stderr_lossy(),
            });
        }
        out.push_str(&generated.stdout_lossy());
    }
    Ok(out)
}

fn review_paths(bytes: &[u8]) -> impl Iterator<Item = Result<&str, GitError>> {
    bytes
        .strip_suffix(&[0])
        .unwrap_or(bytes)
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(|field| std::str::from_utf8(field).map_err(|err| GitError::Parse(err.to_string())))
}

fn count_untracked_lines(worktree: &Path, rel_path: &str) -> u64 {
    let full = worktree.join(rel_path);
    match std::fs::read(&full) {
        Ok(bytes) => {
            if bytes.contains(&0) {
                return 0;
            }
            let text = String::from_utf8_lossy(&bytes);
            u64::try_from(text.lines().count()).unwrap_or(0)
        }
        Err(_) => 0,
    }
}
