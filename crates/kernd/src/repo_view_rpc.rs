//! JSON-RPC handlers for `git.diff`, `files.tree` and `files.read`: read-only
//! views of a feature worktree (or of the repo checkout for files).

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use git::{FileContentKind, FileReadError, GitCli, RepoDiffFile};
use protocol::{
    DiffFileInfo, DiffFileStatus, DiffSource, FileContentKindInfo, FilesReadParams,
    FilesReadResult, FilesTreeParams, FilesTreeResult, GitDiffParams, GitDiffResult,
    RepoIconParams, RepoIconResult, RpcError,
};
use serde_json::Value;
use store::WorktreeState;

use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};

struct ViewTarget {
    path: PathBuf,
    base_sha: Option<String>,
}

pub async fn handle_diff(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: GitDiffParams = parse_params(params)?;
    let target = resolve_target(
        ctx,
        &params.workspace_id,
        &params.repo_id,
        params.feature_id.as_deref(),
    )
    .await?;
    let cli = GitCli::new(ctx.git_config.clone());

    // A checkout has no base commit or steps: what is not committed is all there is.
    let (source, from_ref, since) = match (&params.feature_id, target.base_sha) {
        (Some(feature_id), Some(base_sha)) => match params.source {
            DiffSource::Feature => (params.source, base_sha, None),
            DiffSource::Uncommitted => (params.source, "HEAD".to_owned(), None),
            DiffSource::LastStep => (
                params.source,
                base_sha,
                last_step_start(ctx, feature_id).await?,
            ),
        },
        _ => (DiffSource::Uncommitted, "HEAD".to_owned(), None),
    };
    let params = GitDiffParams { source, ..params };
    let tree = git::content_version(&cli, &target.path)
        .await
        .map_err(|err| map_git_error(&err, ctx))?;
    let since_ms = since.map(epoch_ms).unwrap_or_default();
    let version = format!("{}:{from_ref}:{since_ms}", source_name(params.source));
    let version = format!("{version}:{tree}");
    if params.known_version.as_deref() == Some(version.as_str()) {
        return to_value(&GitDiffResult {
            source: params.source,
            version,
            unchanged: true,
            files: Vec::new(),
        });
    }
    let files = git::diff_since(&cli, &target.path, &from_ref, since)
        .await
        .map_err(|err| map_git_error(&err, ctx))?;
    to_value(&GitDiffResult {
        source: params.source,
        version,
        unchanged: false,
        files: files
            .into_iter()
            .map(|file| diff_file_info(file, ctx))
            .collect(),
    })
}

pub async fn handle_tree(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FilesTreeParams = parse_params(params)?;
    let target = resolve_target(
        ctx,
        &params.workspace_id,
        &params.repo_id,
        params.feature_id.as_deref(),
    )
    .await?;
    let cli = GitCli::new(ctx.git_config.clone());
    let version = git::content_version(&cli, &target.path)
        .await
        .map_err(|err| map_git_error(&err, ctx))?;
    if params.known_version.as_deref() == Some(version.as_str()) {
        return to_value(&FilesTreeResult {
            version,
            unchanged: true,
            paths: Vec::new(),
            truncated: false,
        });
    }
    let (paths, truncated) = git::list_tree(&cli, &target.path)
        .await
        .map_err(|err| map_git_error(&err, ctx))?;
    to_value(&FilesTreeResult {
        version,
        unchanged: false,
        paths,
        truncated,
    })
}

/// The icon a repository ships, if any: it shows beside the project in the app.
pub async fn handle_icon(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: RepoIconParams = parse_params(params)?;
    let repo = ctx
        .store
        .get_repository(&params.workspace_id, &params.repo_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    let root = PathBuf::from(repo.path);
    let icon = tokio::task::spawn_blocking(move || git::find_repo_icon(&root))
        .await
        .map_err(|err| RpcError::internal_error(err.to_string()))?;
    to_value(&match icon {
        Some(icon) => RepoIconResult {
            mime: Some(icon.mime.to_owned()),
            content: Some(git::base64_encode(&icon.bytes)),
        },
        None => RepoIconResult {
            mime: None,
            content: None,
        },
    })
}

pub async fn handle_read(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FilesReadParams = parse_params(params)?;
    let target = resolve_target(
        ctx,
        &params.workspace_id,
        &params.repo_id,
        params.feature_id.as_deref(),
    )
    .await?;
    let relative = params.path;
    let content =
        tokio::task::spawn_blocking(move || git::read_worktree_file(&target.path, &relative))
            .await
            .map_err(|err| RpcError::internal_error(err.to_string()))?
            .map_err(|err| match err {
                FileReadError::NotFound => RpcError::not_found("file not found"),
                FileReadError::Outside => RpcError::invalid_params("path is outside the worktree"),
                FileReadError::Sensitive => {
                    RpcError::invalid_params("file may hold secrets and is not shown")
                }
                FileReadError::Io(err) => {
                    RpcError::internal_error(ctx.secrets.redact(&err.to_string()))
                }
            })?;
    // Text from disk can hold anything the user keeps there: it goes through the
    // redactor like the output of any other process.
    let shown = match content.kind {
        FileContentKind::Text | FileContentKind::Markdown => ctx.secrets.redact(&content.content),
        _ => content.content,
    };
    to_value(&FilesReadResult {
        path: content.path,
        kind: match content.kind {
            FileContentKind::Text => FileContentKindInfo::Text,
            FileContentKind::Markdown => FileContentKindInfo::Markdown,
            FileContentKind::Image => FileContentKindInfo::Image,
            FileContentKind::Pdf => FileContentKindInfo::Pdf,
            FileContentKind::Unsupported => FileContentKindInfo::Unsupported,
        },
        size: u32::try_from(content.size).unwrap_or(u32::MAX),
        content: shown,
        mime: content.mime,
    })
}

async fn resolve_target(
    ctx: &RpcContext,
    workspace_id: &str,
    repo_id: &str,
    feature_id: Option<&str>,
) -> Result<ViewTarget, RpcError> {
    let Some(feature_id) = feature_id else {
        let repo = ctx
            .store
            .get_repository(workspace_id, repo_id)
            .await
            .map_err(|err| map_store_error(err, &ctx.secrets))?;
        return Ok(ViewTarget {
            path: PathBuf::from(repo.path),
            base_sha: None,
        });
    };
    let feature = ctx
        .store
        .get_feature(feature_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    if feature.workspace_id != workspace_id {
        return Err(RpcError::not_found(
            "feature does not belong to the workspace",
        ));
    }
    let worktree = ctx
        .store
        .get_feature_worktree(feature_id, repo_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?
        .ok_or_else(|| RpcError::not_found("feature worktree is not registered"))?;
    if worktree.state != WorktreeState::Active {
        return Err(RpcError::invalid_state("feature worktree is not available"));
    }
    Ok(ViewTarget {
        path: PathBuf::from(worktree.path),
        base_sha: Some(worktree.base_sha),
    })
}

/// When the latest step that started began. Steps do not commit, so "the last
/// step" is the files edited since then.
async fn last_step_start(
    ctx: &RpcContext,
    feature_id: &str,
) -> Result<Option<SystemTime>, RpcError> {
    let steps = ctx
        .store
        .list_feature_steps(feature_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    Ok(steps
        .iter()
        .filter_map(|step| step.started_at.as_deref())
        .filter_map(parse_timestamp)
        .max())
}

/// Reads the `YYYY-MM-DDTHH:MM:SS.mmmZ` form the store writes.
fn parse_timestamp(text: &str) -> Option<SystemTime> {
    let (date, rest) = text.split_once('T')?;
    let rest = rest.strip_suffix('Z')?;
    let mut date = date.split('-');
    let year: i32 = date.next()?.parse().ok()?;
    let month: u8 = date.next()?.parse().ok()?;
    let day: u8 = date.next()?.parse().ok()?;
    let (clock, millis) = rest.split_once('.').unwrap_or((rest, "0"));
    let mut clock = clock.split(':');
    let hour: u8 = clock.next()?.parse().ok()?;
    let minute: u8 = clock.next()?.parse().ok()?;
    let second: u8 = clock.next()?.parse().ok()?;
    let millis: u16 = millis.get(..3.min(millis.len()))?.parse().ok()?;
    let month = time::Month::try_from(month).ok()?;
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    let clock = time::Time::from_hms_milli(hour, minute, second, millis).ok()?;
    let nanos = time::PrimitiveDateTime::new(date, clock)
        .assume_utc()
        .unix_timestamp_nanos();
    let nanos = u64::try_from(nanos).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(nanos))
}

fn epoch_ms(time: SystemTime) -> u128 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default()
}

fn source_name(source: DiffSource) -> &'static str {
    match source {
        DiffSource::Feature => "feature",
        DiffSource::LastStep => "last_step",
        DiffSource::Uncommitted => "uncommitted",
    }
}

fn diff_file_info(file: RepoDiffFile, ctx: &RpcContext) -> DiffFileInfo {
    use git::FileChangeStatus as Status;
    DiffFileInfo {
        path: file.path,
        status: match file.status {
            Status::Added => DiffFileStatus::Added,
            Status::Modified => DiffFileStatus::Modified,
            Status::Deleted => DiffFileStatus::Deleted,
            Status::Renamed => DiffFileStatus::Renamed,
            Status::Untracked => DiffFileStatus::Untracked,
        },
        additions: u32::try_from(file.additions).unwrap_or(u32::MAX),
        deletions: u32::try_from(file.deletions).unwrap_or(u32::MAX),
        binary: file.binary,
        truncated: file.truncated,
        original: ctx.secrets.redact(&file.original),
        modified: ctx.secrets.redact(&file.modified),
    }
}

fn map_git_error(err: &git::GitError, ctx: &RpcContext) -> RpcError {
    RpcError::internal_error(ctx.secrets.redact(&err.to_string()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn store_timestamps_parse_to_the_same_instant() {
        let parsed = parse_timestamp("2026-12-09T10:30:15.250Z");
        let expected = SystemTime::UNIX_EPOCH + Duration::from_millis(1_796_812_215_250);
        assert_eq!(parsed, Some(expected));
        assert_eq!(parse_timestamp("not a time"), None);
    }
}
