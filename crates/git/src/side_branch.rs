//! Commits files of a checkout onto another branch without touching the
//! checkout: its branch, index and working tree stay as they are.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::GitError;
use crate::git_cli::GitCli;

/// Commits the current content of `paths` in `repo` on top of `branch`, creating
/// it from `base` when it does not exist yet. A path missing from the working
/// tree is deleted in the commit. Uses a throwaway index at `index_file`.
///
/// Returns the new commit, or `None` when the paths already match the branch.
pub async fn commit_paths_to_branch(
    cli: &GitCli,
    repo: &Path,
    branch: &str,
    base: &str,
    paths: &[String],
    message: &str,
    index_file: &Path,
) -> Result<Option<String>, GitError> {
    if paths.is_empty() {
        return Ok(None);
    }
    let branch_ref = format!("refs/heads/{branch}");
    let existing = cli
        .run_raw(repo, ["rev-parse", "--verify", "--quiet", &branch_ref])
        .await?;
    let parent = if existing.success {
        existing.stdout_lossy().trim().to_owned()
    } else {
        let resolved = cli
            .run(
                repo,
                ["rev-parse", "--verify", &format!("{base}^{{commit}}")],
            )
            .await?;
        resolved.stdout_lossy().trim().to_owned()
    };
    let env = BTreeMap::from([(
        "GIT_INDEX_FILE".to_owned(),
        index_file.to_string_lossy().into_owned(),
    )]);
    let result = async {
        run_ok(cli, repo, &["read-tree", &parent], &env).await?;
        let mut args = vec!["update-index", "--add", "--remove", "--"];
        args.extend(paths.iter().map(String::as_str));
        run_ok(cli, repo, &args, &env).await?;
        let tree = run_ok(cli, repo, &["write-tree"], &env).await?;
        let parent_tree = cli
            .run(repo, ["rev-parse", &format!("{parent}^{{tree}}")])
            .await?
            .stdout_lossy()
            .trim()
            .to_owned();
        if tree == parent_tree {
            return Ok(None);
        }
        let commit = cli
            .run(repo, ["commit-tree", &tree, "-p", &parent, "-m", message])
            .await?
            .stdout_lossy()
            .trim()
            .to_owned();
        // Only moves the branch if nobody else moved it meanwhile.
        let expected = if existing.success {
            parent.clone()
        } else {
            String::new()
        };
        cli.run(repo, ["update-ref", &branch_ref, &commit, &expected])
            .await?;
        Ok(Some(commit))
    }
    .await;
    let _ = tokio::fs::remove_file(index_file).await;
    result
}

async fn run_ok(
    cli: &GitCli,
    repo: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
) -> Result<String, GitError> {
    let out = cli
        .run_raw_with_env(repo, args.iter().copied(), env.clone())
        .await?;
    if !out.success {
        return Err(GitError::CommandFailed {
            args: args.join(" "),
            exit_code: out.exit_code,
            stderr: cli.config().redactor.redact(out.stderr_lossy().trim()),
        });
    }
    Ok(out.stdout_lossy().trim().to_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::git_cli::GitConfig;
    use std::process::Command;

    fn git(repo: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[tokio::test]
    async fn commits_only_the_given_paths_and_leaves_the_checkout_alone() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("app");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "kern@example.com"]);
        git(&repo, &["config", "user.name", "Kern"]);
        std::fs::write(repo.join("keep.txt"), "one\n").unwrap();
        std::fs::write(repo.join("gone.txt"), "bye\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);

        // The user's own change, and the agent's.
        std::fs::write(repo.join("keep.txt"), "mine\n").unwrap();
        std::fs::write(repo.join("new.txt"), "agent\n").unwrap();
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        let status = git(&repo, &["status", "--porcelain"]);

        let cli = GitCli::new(GitConfig::new(dir.path().join("worktrees")));
        let index = dir.path().join("index");
        let paths = vec!["new.txt".to_owned(), "gone.txt".to_owned()];
        let commit =
            commit_paths_to_branch(&cli, &repo, "kern/chat", "HEAD", &paths, "Agent", &index)
                .await
                .unwrap()
                .unwrap();

        assert_eq!(git(&repo, &["rev-parse", "kern/chat^"]), head);
        let files = git(&repo, &["ls-tree", "-r", "--name-only", &commit]);
        assert_eq!(files, "keep.txt\nnew.txt");
        assert_eq!(git(&repo, &["show", &format!("{commit}:keep.txt")]), "one");
        // The checkout did not move.
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&repo, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!(git(&repo, &["status", "--porcelain"]), status);
        assert!(!index.exists());

        // Nothing new: no commit. A later change goes on top of the branch.
        let again =
            commit_paths_to_branch(&cli, &repo, "kern/chat", "HEAD", &paths, "Agent", &index)
                .await
                .unwrap();
        assert!(again.is_none());
        std::fs::write(repo.join("new.txt"), "agent 2\n").unwrap();
        let next = commit_paths_to_branch(
            &cli,
            &repo,
            "kern/chat",
            "HEAD",
            &["new.txt".to_owned()],
            "More",
            &index,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(git(&repo, &["rev-parse", &format!("{next}^")]), commit);
    }
}
