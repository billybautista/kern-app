//! What agents may run with git and the GitHub CLI.
//!
//! Agents use git like a developer does: the roles that write create branches,
//! commit, fetch, merge, resolve conflicts, push and open pull requests. The
//! read-only roles only read. The filesystem sandbox is what keeps the user's
//! checkout from moving, whatever command runs.

/// Commands that only read a repository or GitHub. A read-only role may run
/// these and no other command; a write still fails in its sandbox.
pub const READ_COMMANDS: &[&str] = &[
    "git status",
    "git log",
    "git diff",
    "git show",
    "git branch",
    "git blame",
    "git rev-parse",
    "git ls-files",
    "git ls-tree",
    "git ls-remote",
    "git remote",
    "git describe",
    "git tag",
    "git shortlog",
    "git grep",
    "git merge-base",
    "git cat-file",
    "git reflog",
    "git worktree list",
    "gh pr view",
    "gh pr list",
    "gh pr diff",
    "gh pr checks",
    "gh issue view",
    "gh issue list",
    "gh repo view",
    "gh run view",
    "gh run list",
];
