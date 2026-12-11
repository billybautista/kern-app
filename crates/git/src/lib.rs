//! Git worktrees, change detection, checkout guard and idempotent delivery over
//! the `git` and `gh` CLIs.

pub mod changes;
pub mod checkout_guard;
pub mod checkout_state;
pub mod cleanup;
pub mod content_version;
pub mod delivery;
pub mod error;
pub mod gh_cli;
pub mod git_cli;
pub mod integration;
pub mod repo_icon;
pub mod repo_ops;
pub mod repo_view;
pub mod side_branch;
pub mod worktree;
pub mod worktree_disk;
pub mod worktree_snapshot;

pub use changes::{
    ChangeSet, FileChange, FileChangeStatus, collect_checkout_changes, diff_for_review,
};
pub use checkout_guard::CheckoutSnapshot;
pub use checkout_state::{
    CheckoutState, LocalWork, StatusEntry, commit_and_push_to_base, local_work, parse_status_v2,
    read_checkout_state,
};
pub use cleanup::{CleanupResult, discard_worktrees};
pub use content_version::content_version;
pub use delivery::{CommitOutcome, Delivery, PushOutcome, is_sensitive_file_path};
pub use error::{DeliveryError, GitError};
pub use gh_cli::{
    DO_NOT_MERGE_END, DO_NOT_MERGE_START, GH_AUTH_TIMEOUT, GhAuth, GhCli, PrRef, RELATED_PRS_END,
    RELATED_PRS_START, classify_gh_auth, remove_delimited_block, render_do_not_merge_notice,
    render_related_prs_block, upsert_delimited_block, upsert_related_prs_block,
};
pub use git_cli::{DEFAULT_GIT_TIMEOUT, DEFAULT_INSTALL_TIMEOUT, GitCli, GitConfig, GitOutput};
pub use integration::{MergeOutcome, ensure_integration_worktree, merge_task, task_changed_files};
pub use repo_icon::{RepoIcon, find_repo_icon};
pub use repo_ops::{
    BranchList, clone_folder_name, clone_repository, clone_url, list_branches, switch_branch,
};
pub use repo_view::{
    FileContent, FileContentKind, FileReadError, RepoDiffFile, base64_encode, diff_since,
    list_tree, read_worktree_file,
};
pub use side_branch::commit_paths_to_branch;
pub use worktree::{
    MAX_SLUG_LEN, WorktreeInfo, WorktreeManager, WorktreeSpec, compute_manifest_fingerprint,
    fast_forward_untouched, fetch_base_ref, is_manifest_file, slugify,
};
pub use worktree_disk::{
    BUILD_OUTPUT_DIRS, KeepReason, build_outputs, has_uncommitted_changes, remove_build_outputs,
    remove_merged_worktree, size_on_disk,
};
pub use worktree_snapshot::{WorktreeSnapshot, changed_paths, restore_snapshot, snapshot_worktree};
