#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use git::{CheckoutSnapshot, GitCli, GitConfig, WorktreeManager, WorktreeSpec};

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn checkout_guard_keeps_original_checkout_intact_and_detects_writes_outside_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("origin.git");
    let repo = dir.path().join("user-checkout");
    let worktrees = dir.path().join("worktrees");

    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);

    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Dev"]);
    git_ok(&repo, &["config", "user.email", "dev@example.com"]);
    std::fs::write(repo.join("app.txt"), "v1\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);

    // User switches to their own WIP branch with uncommitted edits and untracked files.
    git_ok(&repo, &["checkout", "-b", "user/wip-branch"]);
    std::fs::write(repo.join("app.txt"), "user local edit\n").unwrap();
    std::fs::write(repo.join("scratch.txt"), "do not touch\n").unwrap();

    let status_before = git_ok(&repo, &["status", "--porcelain"]);
    let head_before = git_ok(&repo, &["rev-parse", "HEAD"]);
    let branch_before = git_ok(&repo, &["symbolic-ref", "--short", "HEAD"]);
    let main_sha_before = git_ok(&repo, &["rev-parse", "refs/heads/main"]);
    let wip_sha_before = git_ok(&repo, &["rev-parse", "refs/heads/user/wip-branch"]);

    let config = GitConfig::new(&worktrees);
    let cli = GitCli::new(config.clone());
    let manager = WorktreeManager::new(config);

    let snap_before = CheckoutSnapshot::capture(&cli, &repo).await.unwrap();

    // Perform full worktree creation, edits, commit and push from the worktree.
    let wt = manager
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-001".to_owned(),
            feature_id: "f1".to_owned(),
            feature_slug: "safe-work".to_owned(),
            repo_name: "app".to_owned(),
            repo_path: repo.clone(),
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();

    std::fs::write(wt.path.join("worktree_file.txt"), "safe change\n").unwrap();
    git_ok(&wt.path, &["add", "."]);
    git_ok(&wt.path, &["commit", "-m", "worktree commit"]);
    git_ok(&wt.path, &["push", "origin", &wt.branch]);

    let snap_after = CheckoutSnapshot::capture(&cli, &repo).await.unwrap();
    assert!(
        CheckoutSnapshot::diff(&snap_before, &snap_after).is_empty(),
        "user checkout must remain untouched"
    );

    assert_eq!(git_ok(&repo, &["status", "--porcelain"]), status_before);
    assert_eq!(git_ok(&repo, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(
        git_ok(&repo, &["symbolic-ref", "--short", "HEAD"]),
        branch_before
    );
    assert_eq!(
        git_ok(&repo, &["rev-parse", "refs/heads/main"]),
        main_sha_before
    );
    assert_eq!(
        git_ok(&repo, &["rev-parse", "refs/heads/user/wip-branch"]),
        wip_sha_before
    );

    // Now simulate a misbehaving agent writing directly into the user's checkout.
    std::fs::write(repo.join("rogue.txt"), "written outside worktree\n").unwrap();
    let snap_after_rogue = CheckoutSnapshot::capture(&cli, &repo).await.unwrap();
    let diff = CheckoutSnapshot::diff(&snap_before, &snap_after_rogue);
    assert_eq!(diff, vec!["rogue.txt".to_owned()]);
}
