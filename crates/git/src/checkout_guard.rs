//! Guard that verifies the user's original checkout was never modified.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::GitError;
use crate::git_cli::GitCli;

/// Point-in-time snapshot of a user checkout's HEAD, branch and dirty status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutSnapshot {
    pub repo_path: PathBuf,
    pub head_sha: Option<String>,
    pub head_ref: Option<String>,
    /// Map of relative path -> `(porcelain_xy, content_fingerprint)`.
    pub porcelain_status: BTreeMap<String, (String, u64)>,
}

impl CheckoutSnapshot {
    /// Captures the current HEAD, branch and `git status --porcelain` of `repo_path`.
    pub async fn capture(cli: &GitCli, repo_path: &Path) -> Result<Self, GitError> {
        let head_out = cli
            .run_raw(repo_path, ["rev-parse", "--verify", "HEAD"])
            .await?;
        let head_sha = if head_out.success {
            Some(head_out.stdout_lossy().trim().to_owned())
        } else {
            None
        };

        let ref_out = cli
            .run_raw(repo_path, ["symbolic-ref", "--quiet", "--short", "HEAD"])
            .await?;
        let head_ref = if ref_out.success {
            Some(ref_out.stdout_lossy().trim().to_owned())
        } else {
            None
        };

        let status_out = cli
            .run(
                repo_path,
                ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            )
            .await?;

        let mut porcelain_status = BTreeMap::new();
        let mut parts = status_out.stdout_bytes.split(|&b| b == 0);
        while let Some(entry_bytes) = parts.next() {
            if entry_bytes.len() < 4 {
                continue;
            }
            let entry = String::from_utf8_lossy(entry_bytes);
            let xy = entry[..2].to_owned();
            let path = entry[3..].to_owned();
            if xy.starts_with('R') || xy.starts_with('C') {
                let _orig = parts.next();
            }
            let fp = hash_file_or_absent(&repo_path.join(&path));
            porcelain_status.insert(path, (xy, fp));
        }

        Ok(Self {
            repo_path: repo_path.to_path_buf(),
            head_sha,
            head_ref,
            porcelain_status,
        })
    }

    /// Returns a sorted list of paths or refs that changed between `before` and `after`.
    pub fn diff(before: &Self, after: &Self) -> Vec<String> {
        let mut changed = BTreeSet::new();
        if before.head_sha != after.head_sha {
            changed.insert("HEAD".to_owned());
        }
        if before.head_ref != after.head_ref {
            changed.insert("HEAD (branch)".to_owned());
        }
        for (path, before_val) in &before.porcelain_status {
            if after.porcelain_status.get(path) != Some(before_val) {
                changed.insert(path.clone());
            }
        }
        for (path, after_val) in &after.porcelain_status {
            if before.porcelain_status.get(path) != Some(after_val) {
                changed.insert(path.clone());
            }
        }
        changed.into_iter().collect()
    }
}

fn hash_file_or_absent(path: &Path) -> u64 {
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for &b in &bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}
