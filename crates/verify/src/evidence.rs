//! Private per-run directory for redacted logs and screenshots.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};

const PRIVATE_DIR_MODE: u32 = 0o700;

pub(crate) fn prepare_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, Permissions::from_mode(PRIVATE_DIR_MODE))?;
    Ok(())
}

/// Relative path using `/`, or `None` when `path` is outside `root`.
///
/// Both sides are canonicalized so a symlink cannot escape the run directory.
pub(crate) fn relative_inside(root: &Path, path: &Path) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    let rel = path.strip_prefix(&root).ok()?;
    if rel
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    let text = rel
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    if text.is_empty() { None } else { Some(text) }
}

pub(crate) fn safe_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.bytes().all(|byte| byte == b'.') {
        "item".to_owned()
    } else {
        out
    }
}
