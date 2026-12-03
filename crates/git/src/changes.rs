//! Real change detection built exclusively from `git status` and `git diff`.

use std::collections::BTreeMap;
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
    let mut statuses: BTreeMap<String, FileChangeStatus> = BTreeMap::new();

    // 1. Committed + working-tree diff against base_sha for tracked files.
    let name_status = cli
        .run(&info.path, ["diff", "--name-status", "-z", &info.base_sha])
        .await?;
    parse_diff_name_status_z(&name_status.stdout_bytes, &mut statuses);

    // 2. Live working tree status (catches untracked, staged-only, renamed, etc.).
    let status_out = cli
        .run(
            &info.path,
            ["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    parse_porcelain_v2_z(&status_out.stdout_bytes, &mut statuses);

    // 3. Line counts from `git diff --numstat -z <base_sha>`.
    let numstat_out = cli
        .run(&info.path, ["diff", "--numstat", "-z", &info.base_sha])
        .await?;
    let line_counts = parse_numstat_z(&numstat_out.stdout_bytes);

    let mut files = Vec::with_capacity(statuses.len());
    for (path, status) in statuses {
        let (additions, deletions) = if let Some(&(add, del)) = line_counts.get(&path) {
            (add, del)
        } else if status == FileChangeStatus::Untracked {
            (count_untracked_lines(&info.path, &path), 0)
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
