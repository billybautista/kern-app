//! Read-only views of a worktree for the app: a diff with both sides of every
//! file, the file tree and the content of one file. Nothing here writes to the
//! worktree, and files that look like secrets are never read.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::changes::{FileChangeStatus, collect_changes};
use crate::delivery::is_sensitive_file_path;
use crate::error::GitError;
use crate::git_cli::GitCli;
use crate::worktree::WorktreeInfo;

/// Text files above this size are listed in a diff but their sides are not sent.
pub const MAX_DIFF_SIDE_BYTES: usize = 1024 * 1024;
/// Text files above this size are not shown by the viewer.
pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
/// Images and PDFs above this size are not shown by the viewer.
pub const MAX_MEDIA_BYTES: u64 = 10 * 1024 * 1024;
/// Entries of the tree sent at once.
pub const MAX_TREE_ENTRIES: usize = 20_000;

/// One file of a diff, with the text of both sides when it can be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDiffFile {
    pub path: String,
    pub status: FileChangeStatus,
    pub additions: u64,
    pub deletions: u64,
    pub binary: bool,
    /// Too big to send; the sides are empty.
    pub truncated: bool,
    pub original: String,
    pub modified: String,
}

/// Files that differ between `from_ref` and what the worktree holds now,
/// untracked files included. With `since`, only files edited at or after it.
pub async fn diff_since(
    cli: &GitCli,
    worktree: &Path,
    from_ref: &str,
    since: Option<SystemTime>,
) -> Result<Vec<RepoDiffFile>, GitError> {
    let info = WorktreeInfo {
        repo_path: worktree.to_owned(),
        path: worktree.to_owned(),
        branch: String::new(),
        base_branch: String::new(),
        base_sha: from_ref.to_owned(),
        manifest_fingerprint: String::new(),
        installed: true,
    };
    let changes = collect_changes(cli, &info).await?;
    let mut out = Vec::with_capacity(changes.files.len());
    for change in changes.files {
        if is_sensitive_file_path(&change.path) || !is_relative_inside(&change.path) {
            continue;
        }
        let on_disk = worktree.join(&change.path);
        if let Some(since) = since {
            let edited = std::fs::metadata(&on_disk).and_then(|meta| meta.modified());
            match edited {
                Ok(time) if time >= since => {}
                _ => continue,
            }
        }
        let original = match change.status {
            FileChangeStatus::Added | FileChangeStatus::Untracked => Some(Vec::new()),
            _ => show_at(cli, worktree, from_ref, &change.path).await,
        };
        let modified = match change.status {
            FileChangeStatus::Deleted => Some(Vec::new()),
            _ => read_regular_file(&on_disk),
        };
        out.push(build_file(
            change.path,
            change.status,
            change.additions,
            change.deletions,
            original,
            modified,
        ));
    }
    Ok(out)
}

fn build_file(
    path: String,
    status: FileChangeStatus,
    additions: u64,
    deletions: u64,
    original: Option<Vec<u8>>,
    modified: Option<Vec<u8>>,
) -> RepoDiffFile {
    let original = original.unwrap_or_default();
    let modified = modified.unwrap_or_default();
    let binary = looks_binary(&original) || looks_binary(&modified);
    let truncated =
        !binary && (original.len() > MAX_DIFF_SIDE_BYTES || modified.len() > MAX_DIFF_SIDE_BYTES);
    let (original, modified) = if binary || truncated {
        (String::new(), String::new())
    } else {
        (
            String::from_utf8_lossy(&original).into_owned(),
            String::from_utf8_lossy(&modified).into_owned(),
        )
    };
    RepoDiffFile {
        path,
        status,
        additions,
        deletions,
        binary,
        truncated,
        original,
        modified,
    }
}

async fn show_at(cli: &GitCli, worktree: &Path, from_ref: &str, path: &str) -> Option<Vec<u8>> {
    cli.run(worktree, ["show", &format!("{from_ref}:{path}")])
        .await
        .ok()
        .map(|output| output.stdout_bytes)
}

fn read_regular_file(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    std::fs::read(path).ok()
}

/// Same rule git uses: a NUL byte in the first 8 KiB.
pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&b| b == 0)
}

fn is_relative_inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Paths of the files of the worktree git knows or would add (ignored files
/// left out), sorted. The flag is true when the list was cut at the limit.
pub async fn list_tree(cli: &GitCli, worktree: &Path) -> Result<(Vec<String>, bool), GitError> {
    let output = cli
        .run(
            worktree,
            [
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )
        .await?;
    let mut paths: Vec<String> = output
        .stdout_bytes
        .split(|&b| b == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf8_lossy(entry).into_owned())
        .filter(|path| is_relative_inside(path) && worktree.join(path).is_file())
        .collect();
    paths.sort();
    paths.dedup();
    let truncated = paths.len() > MAX_TREE_ENTRIES;
    paths.truncate(MAX_TREE_ENTRIES);
    Ok((paths, truncated))
}

/// What the viewer can do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileContentKind {
    Text,
    Markdown,
    Image,
    Pdf,
    /// Binary or too big: the viewer shows only that it cannot be shown.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContent {
    pub path: String,
    pub kind: FileContentKind,
    pub size: u64,
    /// Text for `Text` and `Markdown`; base64 for `Image` and `Pdf`.
    pub content: String,
    pub mime: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum FileReadError {
    #[error("file not found")]
    NotFound,
    #[error("path is outside the worktree")]
    Outside,
    #[error("file may hold secrets and is not shown")]
    Sensitive,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Reads one file of `worktree`. The path is relative; links that leave the
/// worktree and secret-looking files are refused.
pub fn read_worktree_file(worktree: &Path, relative: &str) -> Result<FileContent, FileReadError> {
    if !is_relative_inside(relative) {
        return Err(FileReadError::Outside);
    }
    if is_sensitive_file_path(relative) {
        return Err(FileReadError::Sensitive);
    }
    let root = worktree.canonicalize()?;
    let target: PathBuf = match root.join(relative).canonicalize() {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(FileReadError::NotFound);
        }
        Err(err) => return Err(err.into()),
    };
    if !target.starts_with(&root) {
        return Err(FileReadError::Outside);
    }
    let meta = std::fs::metadata(&target)?;
    if !meta.is_file() {
        return Err(FileReadError::NotFound);
    }
    let size = meta.len();
    let lower = relative.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let media = media_mime(extension);
    let unsupported = |size| FileContent {
        path: relative.to_owned(),
        kind: FileContentKind::Unsupported,
        size,
        content: String::new(),
        mime: None,
    };
    if let Some((kind, mime)) = media {
        if size > MAX_MEDIA_BYTES {
            return Ok(unsupported(size));
        }
        let bytes = std::fs::read(&target)?;
        return Ok(FileContent {
            path: relative.to_owned(),
            kind,
            size,
            content: base64_encode(&bytes),
            mime: Some(mime.to_owned()),
        });
    }
    if size > MAX_TEXT_BYTES {
        return Ok(unsupported(size));
    }
    let bytes = std::fs::read(&target)?;
    if looks_binary(&bytes) {
        return Ok(unsupported(size));
    }
    let kind = if matches!(extension, "md" | "markdown" | "mdx") {
        FileContentKind::Markdown
    } else {
        FileContentKind::Text
    };
    Ok(FileContent {
        path: relative.to_owned(),
        kind,
        size,
        content: String::from_utf8_lossy(&bytes).into_owned(),
        mime: None,
    })
}

fn media_mime(extension: &str) -> Option<(FileContentKind, &'static str)> {
    let image = |mime| Some((FileContentKind::Image, mime));
    match extension {
        "png" => image("image/png"),
        "jpg" | "jpeg" => image("image/jpeg"),
        "gif" => image("image/gif"),
        "webp" => image("image/webp"),
        "avif" => image("image/avif"),
        "bmp" => image("image/bmp"),
        "ico" => image("image/x-icon"),
        "pdf" => Some((FileContentKind::Pdf, "application/pdf")),
        _ => None,
    }
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding. Small enough to not need a dependency.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let index = |shift: u32| BASE64_ALPHABET[((n >> shift) & 63) as usize] as char;
        out.push(index(18));
        out.push(index(12));
        out.push(if chunk.len() > 1 { index(6) } else { '=' });
        out.push(if chunk.len() > 2 { index(0) } else { '=' });
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn paths_that_climb_or_are_absolute_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["../x", "/etc/passwd", "a/../../x", ""] {
            assert!(matches!(
                read_worktree_file(dir.path(), bad),
                Err(FileReadError::Outside)
            ));
        }
    }

    #[test]
    fn secret_files_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "TOKEN=abc").unwrap();
        assert!(matches!(
            read_worktree_file(dir.path(), ".env"),
            Err(FileReadError::Sensitive)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leaves_the_worktree_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("note.txt"), "hi").unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path().join("note.txt"), dir.path().join("link.txt"))
            .unwrap();
        assert!(matches!(
            read_worktree_file(dir.path(), "link.txt"),
            Err(FileReadError::Outside)
        ));
    }

    #[test]
    fn text_markdown_image_and_binary_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.path().join("a.md"), "# hi").unwrap();
        std::fs::write(dir.path().join("a.png"), [137, 80, 78, 71]).unwrap();
        std::fs::write(dir.path().join("a.bin"), [0, 1, 2]).unwrap();
        let kind = |name| read_worktree_file(dir.path(), name).unwrap().kind;
        assert_eq!(kind("a.rs"), FileContentKind::Text);
        assert_eq!(kind("a.md"), FileContentKind::Markdown);
        assert_eq!(kind("a.png"), FileContentKind::Image);
        assert_eq!(kind("a.bin"), FileContentKind::Unsupported);
    }

    #[test]
    fn a_binary_side_hides_both_texts() {
        let file = build_file(
            "a.bin".into(),
            FileChangeStatus::Modified,
            0,
            0,
            Some(vec![0, 1]),
            Some(b"text".to_vec()),
        );
        assert!(file.binary);
        assert!(file.original.is_empty() && file.modified.is_empty());
    }
}
