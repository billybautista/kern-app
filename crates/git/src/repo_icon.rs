//! The icon of a repository, when it ships one: the favicon or app icon of a
//! web project, the icon of a mobile app.

use std::path::Path;

/// Where projects usually keep an icon, best first. Vector and PNG before ICO,
/// which is often a blurry multi-size bundle.
const CANDIDATES: &[&str] = &[
    "app/icon.svg",
    "app/icon.png",
    "src/app/icon.svg",
    "src/app/icon.png",
    "assets/icon.png",
    "assets/images/icon.png",
    "assets/logo.svg",
    "assets/logo.png",
    "public/icon.svg",
    "public/icon.png",
    "public/logo.svg",
    "public/logo.png",
    "public/favicon.svg",
    "public/favicon.png",
    "static/favicon.svg",
    "static/favicon.png",
    "src/assets/logo.svg",
    "src/assets/logo.png",
    "build/icon.png",
    "resources/icon.png",
    "icon.svg",
    "icon.png",
    "logo.svg",
    "logo.png",
    "app/favicon.ico",
    "src/app/favicon.ico",
    "public/favicon.ico",
    "static/favicon.ico",
    "favicon.ico",
];

const MAX_ICON_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoIcon {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

fn mime_of(path: &str) -> Option<&'static str> {
    match path.rsplit_once('.')?.1 {
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

/// The first icon of the list that is a plain file inside `root`. Links are
/// skipped so a repository cannot point the answer at a file outside itself.
pub fn find_repo_icon(root: &Path) -> Option<RepoIcon> {
    CANDIDATES.iter().find_map(|relative| {
        let path = root.join(relative);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_BYTES {
            return None;
        }
        Some(RepoIcon {
            mime: mime_of(relative)?,
            bytes: std::fs::read(&path).ok()?,
        })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn nothing_without_an_icon() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_repo_icon(dir.path()), None);
    }

    #[test]
    fn prefers_a_vector_or_png_over_the_ico() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "public/favicon.ico", b"ico");
        write(dir.path(), "assets/icon.png", b"png");
        let icon = find_repo_icon(dir.path()).unwrap();
        assert_eq!(icon.mime, "image/png");
        assert_eq!(icon.bytes, b"png");
    }

    #[test]
    fn falls_back_to_the_ico() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "favicon.ico", b"ico");
        assert_eq!(find_repo_icon(dir.path()).unwrap().mime, "image/x-icon");
    }

    #[test]
    fn skips_empty_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "app/icon.png", b"");
        write(dir.path(), "assets/icon.png", &vec![0; 300 * 1024]);
        write(dir.path(), "logo.svg", b"<svg/>");
        assert_eq!(find_repo_icon(dir.path()).unwrap().mime, "image/svg+xml");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_links_out_of_the_repository() {
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.png", b"png");
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("app")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.png"),
            dir.path().join("app/icon.png"),
        )
        .unwrap();
        assert_eq!(find_repo_icon(dir.path()), None);
    }
}
