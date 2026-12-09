//! Cleaning a finished worktree and undoing what was changed in one.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use git::{
    GhCli, GitCli, GitConfig, KeepReason, WorktreeInfo, changed_paths, discard_worktrees,
    remove_build_outputs, remove_merged_worktree, restore_snapshot, snapshot_worktree,
};
use kern_core::EnvPolicy;

const BRANCH: &str = "kern/feature";

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(root: &Path, file: &str) -> String {
    std::fs::read_to_string(root.join(file)).unwrap()
}

struct Env {
    dir: tempfile::TempDir,
    repo: PathBuf,
    worktree: PathBuf,
    config: GitConfig,
}

/// A repository with its remote and a worktree whose commit is pushed.
fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("origin.git");
    let repo = dir.path().join("repo");
    let worktree = dir.path().join("worktree");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Test User"]);
    git_ok(&repo, &["config", "user.email", "test@example.com"]);
    write(&repo, ".gitignore", "target/\ndist/\ncache/\n");
    write(&repo, "src/a.rs", "a\n");
    write(&repo, "src/b.rs", "b\n");
    // A folder with a build name that holds a tracked file.
    write(&repo, "dist/kept.txt", "tracked\n");
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["add", "--force", "dist/kept.txt"]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    git_ok(
        &repo,
        &["worktree", "add", "-b", BRANCH, worktree.to_str().unwrap()],
    );
    write(&worktree, "src/c.rs", "c\n");
    git_ok(&worktree, &["add", "."]);
    git_ok(&worktree, &["commit", "-m", "work"]);
    git_ok(&worktree, &["push", "-u", "origin", BRANCH]);
    let config = GitConfig::new(dir.path().join("worktrees"))
        .with_gh_bin(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-gh.sh"))
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env(
            "FAKE_GH_STATE_DIR",
            dir.path().join("gh").to_string_lossy().into_owned(),
        );
    Env {
        dir,
        repo,
        worktree,
        config,
    }
}

impl Env {
    async fn open_pr(&self) {
        GhCli::new(self.config.clone())
            .ensure_pr("repo", &self.repo, BRANCH, "main", "title", "body")
            .await
            .unwrap();
    }

    /// Merging freezes the head the pull request had.
    fn merge_pr(&self) {
        let state = std::fs::read_dir(self.dir.path().join("gh"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .unwrap();
        let text = std::fs::read_to_string(&state).unwrap();
        std::fs::write(&state, text.replace("\"open\"", "\"merged\"")).unwrap();
    }

    async fn remove(&self) -> Option<KeepReason> {
        remove_merged_worktree(
            &GitCli::new(self.config.clone()),
            &GhCli::new(self.config.clone()),
            &self.repo,
            &self.worktree,
            BRANCH,
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_worktree_stays_while_its_pull_request_is_not_merged() {
    let env = env();
    assert_eq!(env.remove().await, Some(KeepReason::NotMerged));
    env.open_pr().await;
    assert_eq!(env.remove().await, Some(KeepReason::NotMerged));
    assert!(env.worktree.exists());
}

#[tokio::test]
async fn a_merged_worktree_stays_with_uncommitted_changes_or_unpushed_commits() {
    let env = env();
    env.open_pr().await;
    env.merge_pr();

    write(&env.worktree, "notes.txt", "untracked\n");
    assert_eq!(env.remove().await, Some(KeepReason::UncommittedChanges));
    std::fs::remove_file(env.worktree.join("notes.txt")).unwrap();

    write(&env.worktree, "src/a.rs", "edited\n");
    assert_eq!(env.remove().await, Some(KeepReason::UncommittedChanges));
    git_ok(&env.worktree, &["commit", "-am", "after the merge"]);
    assert_eq!(env.remove().await, Some(KeepReason::NotMerged));
    assert!(env.worktree.join("src/a.rs").exists());

    git_ok(&env.worktree, &["reset", "--hard", "--quiet", "HEAD~1"]);
    assert_eq!(env.remove().await, None);
    assert!(!env.worktree.exists());
    // The branch is not part of the cleanup.
    git_ok(&env.repo, &["rev-parse", "--verify", BRANCH]);
}

#[tokio::test]
async fn only_ignored_build_folders_that_git_does_not_track_are_removed() {
    let env = env();
    let root = &env.worktree;
    write(root, "target/debug/app", "binary\n");
    write(root, "web/target/out", "binary\n");
    write(root, "dist/bundle.js", "built\n");
    write(root, "cache/data", "ignored, but not a build folder\n");
    write(root, "build/source.rs", "not ignored\n");

    let freed = remove_build_outputs(&GitCli::new(env.config.clone()), root)
        .await
        .unwrap();

    assert!(freed > 0);
    assert!(!root.join("target").exists());
    assert!(!root.join("web/target").exists());
    assert_eq!(read(root, "dist/kept.txt"), "tracked\n");
    assert!(root.join("dist/bundle.js").exists());
    assert!(root.join("cache/data").exists());
    assert!(root.join("build/source.rs").exists());
}

#[tokio::test]
async fn restoring_a_snapshot_undoes_edits_new_files_deletions_and_commits() {
    let env = env();
    let root = &env.worktree;
    let cli = GitCli::new(env.config.clone());
    // Work not committed yet is part of what has to come back.
    write(root, "src/a.rs", "uncommitted\n");
    write(root, "src/new.rs", "untracked\n");
    let before = snapshot_worktree(&cli, root).await.unwrap();

    write(root, "src/a.rs", "changed\n");
    std::fs::remove_file(root.join("src/b.rs")).unwrap();
    std::fs::remove_file(root.join("src/new.rs")).unwrap();
    write(root, "src/added.rs", "added\n");
    git_ok(root, &["add", "--all"]);
    git_ok(root, &["commit", "-m", "should not stay"]);

    let after = snapshot_worktree(&cli, root).await.unwrap();
    let mut changed = changed_paths(&cli, root, &before, &after).await.unwrap();
    changed.sort();
    assert_eq!(
        changed,
        ["src/a.rs", "src/added.rs", "src/b.rs", "src/new.rs"]
    );

    restore_snapshot(&cli, root, &before).await.unwrap();
    assert_eq!(snapshot_worktree(&cli, root).await.unwrap(), before);
    assert_eq!(read(root, "src/a.rs"), "uncommitted\n");
    assert_eq!(read(root, "src/b.rs"), "b\n");
    assert_eq!(read(root, "src/new.rs"), "untracked\n");
    assert!(!root.join("src/added.rs").exists());
}

fn info_of(env: &Env, branch: &str) -> WorktreeInfo {
    WorktreeInfo {
        repo_path: env.repo.clone(),
        path: env.worktree.clone(),
        branch: branch.to_owned(),
        base_branch: "main".to_owned(),
        base_sha: "unused".to_owned(),
        manifest_fingerprint: String::new(),
        installed: true,
    }
}

fn branch_exists(env: &Env, branch: &str) -> bool {
    !git_ok(&env.repo, &["branch", "--list", branch]).is_empty()
}

#[tokio::test]
async fn discarding_a_worktree_removes_it_with_its_uncommitted_work() {
    let env = env();
    write(&env.worktree, "src/draft.rs", "not committed\n");
    write(&env.worktree, "src/a.rs", "changed\n");

    let removed = discard_worktrees(&GitCli::new(env.config.clone()), &[info_of(&env, BRANCH)])
        .await
        .unwrap();

    assert_eq!(removed, vec![env.worktree.clone()]);
    assert!(!env.worktree.exists());
    // The branch was pushed: the remote copy is not ours to delete.
    assert!(branch_exists(&env, BRANCH));
}

#[tokio::test]
async fn discarding_deletes_the_branch_that_was_never_pushed() {
    let env = env();
    let local = env.dir.path().join("local-worktree");
    git_ok(
        &env.repo,
        &[
            "worktree",
            "add",
            "-b",
            "kern/local",
            local.to_str().unwrap(),
        ],
    );
    write(&local, "src/wip.rs", "wip\n");
    git_ok(&local, &["add", "."]);
    git_ok(&local, &["commit", "-m", "unpushed work"]);
    let info = WorktreeInfo {
        path: local.clone(),
        ..info_of(&env, "kern/local")
    };

    discard_worktrees(&GitCli::new(env.config.clone()), &[info])
        .await
        .unwrap();

    assert!(!local.exists());
    assert!(!branch_exists(&env, "kern/local"));
}

#[tokio::test]
async fn discarding_a_worktree_that_is_already_gone_is_not_an_error() {
    let env = env();
    std::fs::remove_dir_all(&env.worktree).unwrap();

    discard_worktrees(&GitCli::new(env.config.clone()), &[info_of(&env, BRANCH)])
        .await
        .unwrap();
}
