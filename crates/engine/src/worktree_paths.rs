//! Keeps the path of the user's checkout out of what a writing agent reads.
//!
//! Plans, findings and briefs written by agents that read the original
//! checkout can carry its absolute paths. A developer that follows one edits the
//! user's checkout instead of its worktree, so those paths are rewritten to the
//! worktree before the prompt is sent. The filesystem sandbox is what actually
//! forbids the write; this keeps the agent from trying.

use std::path::Path;

/// Replaces every occurrence of a checkout path in `text` with the worktree.
pub(crate) fn keep_to_worktree(text: &str, checkouts: &[&Path], worktree: &Path) -> String {
    let worktree = worktree.to_string_lossy();
    let mut out = text.to_owned();
    // Longest first, so a checkout nested in another is not half replaced.
    let mut roots: Vec<String> = checkouts
        .iter()
        .flat_map(|root| {
            let plain = root.to_string_lossy().trim_end_matches('/').to_owned();
            let canonical = root
                .canonicalize()
                .map(|path| path.to_string_lossy().trim_end_matches('/').to_owned())
                .ok();
            [Some(plain), canonical]
        })
        .flatten()
        .filter(|root| !root.is_empty() && root != "/")
        .collect();
    roots.sort_by_key(|root| std::cmp::Reverse(root.len()));
    roots.dedup();
    for root in roots {
        out = out.replace(&root, &worktree);
    }
    out
}

/// What every writing agent is told about where it works.
pub(crate) fn worktree_notice(worktree: &Path) -> String {
    format!(
        "\n\n# Where you work\nEdit files only inside `{}`. Any other path, including the original checkout of the project, is off limits: it is not yours to change and writes there are blocked.",
        worktree.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkout_path_in_a_plan_becomes_the_worktree_path() {
        let text = "Edit /Users/me/tripwise/src/App.tsx and `/Users/me/tripwise/src/x.ts`; keep /Users/me/other.";
        let out = keep_to_worktree(
            text,
            &[Path::new("/Users/me/tripwise")],
            Path::new("/Users/me/.kern/worktrees/ws/F-1/tripwise"),
        );
        assert!(!out.contains("/Users/me/tripwise/"));
        assert!(out.contains("/Users/me/.kern/worktrees/ws/F-1/tripwise/src/App.tsx"));
        assert!(out.contains("/Users/me/other"));
    }

    #[test]
    fn a_trailing_slash_and_nested_checkouts_are_handled() {
        let out = keep_to_worktree(
            "/a/b/c/file and /a/b/file",
            &[Path::new("/a/b/"), Path::new("/a/b/c")],
            Path::new("/wt"),
        );
        assert_eq!(out, "/wt/file and /wt/file");
    }

    #[test]
    fn the_notice_names_the_worktree_only() {
        let notice = worktree_notice(Path::new("/wt/x"));
        assert!(notice.contains("/wt/x"));
    }
}
