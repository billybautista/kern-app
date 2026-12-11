//! The state of each repository of a chat, told to its agent before every turn:
//! the branch, what is not pushed, and the staged, unstaged and new files. The
//! agent then works from what is really in the checkout, not only from what is
//! committed.

use std::fmt::Write as _;
use std::path::PathBuf;

use git::{CheckoutState, GitCli, GitConfig, StatusEntry, read_checkout_state};

/// Files listed per group; the rest are counted.
const MAX_LISTED: usize = 30;

pub(crate) const REPO_STATE_PREFIX: &str = "[kern:repo-state] The repositories of this session as they are right now. Uncommitted work is the user's: read it (`git diff --cached`, `git diff`, the files themselves) when it matters and never discard it.";
pub(crate) const REPO_STATE_SUFFIX: &str = "[kern:repo-state-end]";

/// One block for every repository that git can read; `None` when there is none.
pub(crate) async fn repo_state_block(
    git_config: &GitConfig,
    repos: &[(String, PathBuf)],
) -> Option<String> {
    let cli = GitCli::new(git_config.clone());
    let mut lines = Vec::new();
    for (name, path) in repos {
        match read_checkout_state(&cli, path).await {
            Ok(state) => lines.push(render_repo(name, &path.display().to_string(), &state)),
            Err(err) => {
                tracing::debug!(repo = %name, error = %err, "could not read the repository state")
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "{REPO_STATE_PREFIX}\n{}\n{REPO_STATE_SUFFIX}",
        lines.join("\n")
    ))
}

fn render_repo(name: &str, path: &str, state: &CheckoutState) -> String {
    let mut text = format!("- {name} ({path}): ");
    match &state.branch {
        Some(branch) => {
            let _ = write!(text, "branch {branch}");
        }
        None => text.push_str("detached HEAD"),
    }
    if state.head_sha.is_none() {
        text.push_str(", no commits yet");
    }
    match &state.upstream {
        Some(upstream) => {
            let _ = write!(text, ", tracking {upstream}");
            match (state.ahead, state.behind) {
                (0, 0) => text.push_str(", everything committed is pushed"),
                (ahead, behind) => {
                    if ahead > 0 {
                        let _ = write!(text, ", {ahead} commit(s) not pushed");
                    }
                    if behind > 0 {
                        let _ = write!(text, ", {behind} commit(s) behind");
                    }
                }
            }
        }
        None if state.branch.is_some() => text.push_str(", not pushed (no upstream)"),
        None => {}
    }
    text.push('.');
    if state.is_clean() {
        text.push_str(" No uncommitted changes.");
        return text;
    }
    push_entries(&mut text, "Staged", &state.staged);
    push_entries(&mut text, "Not staged", &state.unstaged);
    push_paths(&mut text, "Untracked", &state.untracked);
    push_paths(&mut text, "Conflicts", &state.conflicted);
    text
}

fn push_entries(text: &mut String, label: &str, entries: &[StatusEntry]) {
    let listed: Vec<String> = entries
        .iter()
        .map(|entry| format!("{} {}", entry.status, entry.path))
        .collect();
    push_list(text, label, &listed);
}

fn push_paths(text: &mut String, label: &str, paths: &[String]) {
    push_list(text, label, paths);
}

fn push_list(text: &mut String, label: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let _ = write!(text, "\n  {label} ({}): ", items.len());
    let shown: Vec<&str> = items.iter().take(MAX_LISTED).map(String::as_str).collect();
    text.push_str(&shown.join(", "));
    if items.len() > MAX_LISTED {
        let _ = write!(text, ", and {} more", items.len() - MAX_LISTED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(status: char, path: &str) -> StatusEntry {
        StatusEntry {
            status,
            path: path.to_owned(),
        }
    }

    #[test]
    fn a_clean_pushed_repository_is_one_line() {
        let state = CheckoutState {
            branch: Some("main".to_owned()),
            head_sha: Some("abc".to_owned()),
            upstream: Some("origin/main".to_owned()),
            ..CheckoutState::default()
        };
        assert_eq!(
            render_repo("ditto", "/repos/ditto", &state),
            "- ditto (/repos/ditto): branch main, tracking origin/main, everything committed is pushed. No uncommitted changes."
        );
    }

    #[test]
    fn lists_what_is_not_pushed_staged_unstaged_and_new() {
        let state = CheckoutState {
            branch: Some("main".to_owned()),
            head_sha: Some("abc".to_owned()),
            upstream: Some("origin/main".to_owned()),
            ahead: 2,
            behind: 1,
            staged: vec![entry('A', "app/page.tsx")],
            unstaged: vec![entry('M', "README.md")],
            untracked: vec!["notes.md".to_owned()],
            conflicted: Vec::new(),
        };
        assert_eq!(
            render_repo("ditto", "/repos/ditto", &state),
            "- ditto (/repos/ditto): branch main, tracking origin/main, 2 commit(s) not pushed, 1 commit(s) behind.\n  Staged (1): A app/page.tsx\n  Not staged (1): M README.md\n  Untracked (1): notes.md"
        );
    }

    #[test]
    fn long_lists_are_cut_and_counted() {
        let state = CheckoutState {
            branch: Some("feature".to_owned()),
            head_sha: Some("abc".to_owned()),
            untracked: (0..MAX_LISTED + 3).map(|n| format!("f{n}.ts")).collect(),
            ..CheckoutState::default()
        };
        let text = render_repo("ditto", "/r", &state);
        assert!(text.contains("not pushed (no upstream)"), "{text}");
        assert!(text.contains(&format!("Untracked ({}):", MAX_LISTED + 3)));
        assert!(text.ends_with(", and 3 more"), "{text}");
        assert!(!text.contains(&format!("f{MAX_LISTED}.ts")));
    }
}
