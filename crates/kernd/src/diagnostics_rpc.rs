//! `diagnostics.get` and `diagnostics.export`.
//!
//! The report reuses what `providers.list` last learned and never runs a new
//! check. The export is one text file inside `<data dir>/diagnostics`; every
//! byte of it goes through the redactor at export time, after reloading the
//! `.env` files of the registered workspaces. Nothing leaves the machine.

use std::fmt::Write as _;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use protocol::{
    DiagnosticsExportResult, DiagnosticsFeatureCount, DiagnosticsParams, DiagnosticsProvider,
    DiagnosticsReport, FeatureStatus, PROTOCOL_VERSION, RpcError,
};
use serde_json::Value;

use crate::VERSION;
use crate::logging::LOG_FILE_PREFIX;
use crate::rpc::{RpcContext, map_store_error, parse_params, provider_info_from_entry, to_value};

/// Folder of the data dir that holds the exports.
pub const DIAGNOSTICS_DIR: &str = "diagnostics";
const EXPORT_PREFIX: &str = "kern-diagnostics-";
const EXPORT_SUFFIX: &str = ".txt";
/// How many exports are kept; older ones are removed on each export.
const KEPT_EXPORTS: usize = 10;
/// Bytes of the log files copied in total and from each file.
const LOG_BUDGET_BYTES: u64 = 3 * 1024 * 1024;
const LOG_FILE_BYTES: u64 = 1024 * 1024;
const REPO_PLACEHOLDER: &str = "<repo-path>";

fn read_params(params: Option<Value>) -> Result<DiagnosticsParams, RpcError> {
    Ok(parse_params::<Option<DiagnosticsParams>>(params)?.unwrap_or_default())
}

pub async fn handle_get(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params = read_params(params)?;
    to_value(&build_report(ctx, params.app_version).await?)
}

pub async fn handle_export(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params = read_params(params)?;
    let report = build_report(ctx, params.app_version).await?;
    // Values added to a `.env` since startup must be hidden too.
    if let Err(err) = ctx.secrets.load_workspace_env_files(&ctx.store).await {
        tracing::warn!(error = %err, "could not reload workspace env files for the export");
    }
    let repo_paths = registered_repo_paths(ctx).await;
    let logs_dir = ctx.info.logs_dir.clone();
    let tails = tokio::task::spawn_blocking(move || read_log_tails(&logs_dir))
        .await
        .map_err(|err| RpcError::internal_error(err.to_string()))?;

    let mut text = render_report(&report);
    for (name, content) in tails {
        let _ = write!(text, "\n===== log {name} =====\n{content}");
    }
    let text = ctx.secrets.redact(&hide_repo_paths(&text, &repo_paths));

    let dir = ctx.info.data_dir.join(DIAGNOSTICS_DIR);
    let written = tokio::task::spawn_blocking(move || write_export(&dir, &text))
        .await
        .map_err(|err| RpcError::internal_error(err.to_string()))?
        .map_err(|err| RpcError::internal_error(format!("could not write the export: {err}")))?;
    to_value(&DiagnosticsExportResult {
        path: written.0.to_string_lossy().into_owned(),
        bytes: written.1,
    })
}

pub async fn build_report(
    ctx: &RpcContext,
    app_version: Option<String>,
) -> Result<DiagnosticsReport, RpcError> {
    let known = ctx.providers.last_known().await;
    let providers_checked_at = known.as_ref().map(|snapshot| snapshot.checked_at.clone());
    let providers = known
        .map(|snapshot| snapshot.providers)
        .unwrap_or_default()
        .into_iter()
        .map(provider_info_from_entry)
        .map(|info| DiagnosticsProvider {
            id: info.id,
            name: info.name,
            installed: info.installed,
            version: info.version,
            authenticated: info.authenticated,
            status_note: info.status_note,
        })
        .collect();
    let counts = ctx
        .store
        .count_features_by_status()
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    let feature_counts = counts
        .into_iter()
        .filter_map(|(status, count)| {
            let status = serde_json::from_value::<FeatureStatus>(Value::String(status)).ok()?;
            Some(DiagnosticsFeatureCount { status, count })
        })
        .collect();
    Ok(DiagnosticsReport {
        app_version,
        kernd_version: VERSION.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        schema_version: u32::try_from(store::SUPPORTED_SCHEMA_VERSION).unwrap_or(0),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        data_dir: path_text(&ctx.info.data_dir),
        logs_dir: path_text(&ctx.info.logs_dir),
        worktrees_dir: path_text(&ctx.git_config.worktrees_root),
        providers,
        providers_checked_at,
        feature_counts,
    })
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn status_name(status: FeatureStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn render_report(report: &DiagnosticsReport) -> String {
    let mut out = String::from("Kern diagnostics\n================\n");
    let app = report.app_version.as_deref().unwrap_or("unknown");
    let _ = writeln!(out, "app version:      {app}");
    let _ = writeln!(out, "kernd version:    {}", report.kernd_version);
    let _ = writeln!(out, "protocol version: {}", report.protocol_version);
    let _ = writeln!(out, "schema version:   {}", report.schema_version);
    let _ = writeln!(out, "system:           {} {}", report.os, report.arch);
    let _ = writeln!(out, "data dir:         {}", report.data_dir);
    let _ = writeln!(out, "logs dir:         {}", report.logs_dir);
    let _ = writeln!(out, "worktrees dir:    {}", report.worktrees_dir);
    out.push_str("\nProviders");
    if let Some(at) = &report.providers_checked_at {
        let _ = write!(out, " (checked {at})");
    }
    out.push('\n');
    if report.providers.is_empty() {
        out.push_str("  none checked yet\n");
    }
    for provider in &report.providers {
        let auth = serde_json::to_value(provider.authenticated)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "  {}: installed={} version={} auth={auth}{}",
            provider.id,
            provider.installed,
            provider.version.as_deref().unwrap_or("-"),
            provider
                .status_note
                .and_then(|note| serde_json::to_value(note).ok())
                .and_then(|value| value.as_str().map(|text| format!(" note={text}")))
                .unwrap_or_default()
        );
    }
    out.push_str("\nFeatures by state\n");
    if report.feature_counts.is_empty() {
        out.push_str("  none\n");
    }
    for entry in &report.feature_counts {
        let _ = writeln!(out, "  {}: {}", status_name(entry.status), entry.count);
    }
    out
}

async fn registered_repo_paths(ctx: &RpcContext) -> Vec<String> {
    let mut paths = Vec::new();
    let Ok(workspaces) = ctx.store.list_workspaces().await else {
        return paths;
    };
    for summary in workspaces {
        if let Some(root) = summary.root_path {
            paths.push(root);
        }
        if let Ok(detail) = ctx.store.get_workspace(&summary.id).await {
            paths.extend(detail.repositories.into_iter().map(|repo| repo.path));
        }
    }
    paths
}

/// Replaces the registered repository paths, longest first so a nested path
/// does not leave its parent half-visible.
fn hide_repo_paths(text: &str, repo_paths: &[String]) -> String {
    let mut paths: Vec<&String> = repo_paths.iter().filter(|path| path.len() > 1).collect();
    paths.sort_by_key(|path| std::cmp::Reverse(path.len()));
    let mut out = text.to_owned();
    for path in paths {
        out = out.replace(path.as_str(), REPO_PLACEHOLDER);
    }
    out
}

/// The end of the newest log files, oldest first, within the byte budget.
fn read_log_tails(logs_dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(LOG_FILE_PREFIX))
        })
        .collect();
    files.sort();
    files.reverse();

    let mut remaining = LOG_BUDGET_BYTES;
    let mut tails = Vec::new();
    for path in files {
        if remaining == 0 {
            break;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(content) = read_tail(&path, remaining.min(LOG_FILE_BYTES)) else {
            continue;
        };
        remaining = remaining.saturating_sub(content.len() as u64);
        tails.push((name.to_owned(), content));
    }
    tails.reverse();
    tails
}

/// The last `max` bytes of a file, starting at a line boundary.
fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if start == 0 {
        return Ok(text);
    }
    Ok(match text.split_once('\n') {
        Some((_, rest)) => rest.to_owned(),
        None => String::new(),
    })
}

/// Creates the file private from the start. Returns its path and size.
fn write_export(dir: &Path, text: &str) -> std::io::Result<(PathBuf, u64)> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let stamp = export_stamp();
    for attempt in 0..100u32 {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let path = dir.join(format!("{EXPORT_PREFIX}{stamp}{suffix}{EXPORT_SUFFIX}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(text.as_bytes())?;
                file.sync_all()?;
                prune_exports(dir);
                return Ok((path, text.len() as u64));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::other("no free export file name"))
}

fn export_stamp() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

fn prune_exports(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut exports: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(EXPORT_PREFIX) && name.ends_with(EXPORT_SUFFIX)
                })
        })
        .collect();
    exports.sort();
    let excess = exports.len().saturating_sub(KEPT_EXPORTS);
    for path in exports.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn export_is_private_and_old_exports_are_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(DIAGNOSTICS_DIR);
        let mut last = None;
        for _ in 0..(KEPT_EXPORTS + 3) {
            last = Some(write_export(&target, "text").unwrap());
        }
        let (path, bytes) = last.unwrap();
        assert_eq!(bytes, 4);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), KEPT_EXPORTS);
    }

    #[test]
    fn tail_starts_on_a_line_boundary_and_respects_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernd.log.2026-01-01");
        std::fs::write(&path, "first line\nsecond line\nthird line\n").unwrap();
        assert_eq!(
            read_tail(&path, 1000).unwrap(),
            "first line\nsecond line\nthird line\n"
        );
        assert_eq!(read_tail(&path, 15).unwrap(), "third line\n");
    }

    #[test]
    fn repo_paths_are_hidden_longest_first() {
        let paths = vec!["/work/app".to_owned(), "/work/app/packages/web".to_owned()];
        let out = hide_repo_paths("at /work/app/packages/web and /work/app/x", &paths);
        assert_eq!(out, "at <repo-path> and <repo-path>/x");
    }
}
