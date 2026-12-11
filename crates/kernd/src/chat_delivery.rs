//! What the agent of a chat changed in the checkout goes to a pull request.
//!
//! Kern commits only the files the agent touched during the turn, on a branch
//! of the chat, without moving the user's branch, index or working tree. Every
//! turn that changes files adds a commit to that branch and keeps one PR open.

use std::path::{Path, PathBuf};

use git::{CheckoutSnapshot, Delivery, GitCli, GitConfig, WorktreeInfo};
use ulid::Ulid;

use crate::secrets::SecretRegistry;

/// Files bigger than this are not scanned for secrets.
const MAX_SCANNED_BYTES: u64 = 1024 * 1024;
const MAX_BODY_CHARS: usize = 4000;

/// A repository of the chat as it was when the turn started.
pub(crate) struct RepoBefore {
    pub name: String,
    pub path: PathBuf,
    pub snapshot: CheckoutSnapshot,
}

/// What the chat needs to deliver a turn.
pub(crate) struct TurnDelivery<'a> {
    pub git_config: &'a GitConfig,
    pub secrets: &'a SecretRegistry,
    pub data_dir: &'a Path,
    pub chat_id: &'a str,
    pub title: &'a str,
    /// The last reply of the agent: it becomes the description of the PR.
    pub summary: &'a str,
}

pub(crate) async fn capture(
    git_config: &GitConfig,
    repos: &[(String, PathBuf)],
) -> Vec<RepoBefore> {
    let cli = GitCli::new(git_config.clone());
    let mut before = Vec::new();
    for (name, path) in repos {
        if let Ok(snapshot) = CheckoutSnapshot::capture(&cli, path).await {
            before.push(RepoBefore {
                name: name.clone(),
                path: path.clone(),
                snapshot,
            });
        }
    }
    before
}

/// Commits, pushes and opens the PR of each repository the turn changed.
/// Returns one line per repository for the chat, in Spanish (they are shown
/// as they are).
pub(crate) async fn deliver(turn: &TurnDelivery<'_>, before: Vec<RepoBefore>) -> Vec<String> {
    let mut notes = Vec::new();
    for repo in before {
        match deliver_repo(turn, &repo).await {
            Ok(Some(note)) => notes.push(note),
            Ok(None) => {}
            Err(err) => notes.push(format!(
                "No pude abrir el PR de {}: {}",
                repo.name,
                turn.secrets.redact(&err)
            )),
        }
    }
    notes
}

async fn deliver_repo(
    turn: &TurnDelivery<'_>,
    repo: &RepoBefore,
) -> Result<Option<String>, String> {
    let cli = GitCli::new(turn.git_config.clone());
    let after = CheckoutSnapshot::capture(&cli, &repo.path)
        .await
        .map_err(|err| err.to_string())?;
    let mut paths: Vec<String> = CheckoutSnapshot::diff(&repo.snapshot, &after)
        .into_iter()
        .filter(|path| path != "HEAD" && path != "HEAD (branch)")
        .collect();
    // If the agent committed by itself, those files count too.
    if let (Some(from), Some(to)) = (&repo.snapshot.head_sha, &after.head_sha)
        && from != to
    {
        let range = format!("{from}..{to}");
        if let Ok(out) = cli.run(&repo.path, ["diff", "--name-only", &range]).await {
            paths.extend(out.stdout_lossy().lines().map(str::to_owned));
        }
    }
    paths.sort();
    paths.dedup();
    let (sensitive, mut paths): (Vec<String>, Vec<String>) = paths
        .into_iter()
        .partition(|path| git::is_sensitive_file_path(path));
    if paths.is_empty() {
        return Ok(None);
    }
    for path in &paths {
        if has_secret(turn.secrets, &repo.path.join(path)).await {
            return Err(format!("{path} tiene un valor secreto; no subí nada"));
        }
    }
    let (Some(base_sha), Some(base_branch)) = (&repo.snapshot.head_sha, &repo.snapshot.head_ref)
    else {
        return Err("el repositorio no está en una branch".to_owned());
    };
    let branch = branch_name(turn.title, turn.chat_id);
    if &branch == base_branch {
        return Err("el repositorio ya está en la branch del chat".to_owned());
    }
    let tmp = turn.data_dir.join("tmp");
    tokio::fs::create_dir_all(&tmp)
        .await
        .map_err(|err| err.to_string())?;
    let index = tmp.join(format!("chat-index-{}", Ulid::generate()));
    let title = commit_title(turn.title);
    paths.sort();
    let commit =
        git::commit_paths_to_branch(&cli, &repo.path, &branch, base_sha, &paths, &title, &index)
            .await
            .map_err(|err| err.to_string())?;
    let Some(commit) = commit else {
        return Ok(None);
    };
    let has_origin = cli
        .run_raw(&repo.path, ["remote", "get-url", "origin"])
        .await
        .is_ok_and(|out| out.success);
    if !has_origin {
        return Ok(Some(format!(
            "Guardé los cambios de {} en la branch {branch}: el repositorio no tiene remote para abrir un PR.",
            repo.name
        )));
    }
    let delivery = Delivery::new(cli);
    let info = WorktreeInfo {
        repo_path: repo.path.clone(),
        path: repo.path.clone(),
        branch: branch.clone(),
        base_branch: base_branch.clone(),
        base_sha: base_sha.clone(),
        manifest_fingerprint: String::new(),
        installed: true,
    };
    delivery
        .push_commit_ff_only(&info, &branch, &commit)
        .await
        .map_err(|err| err.to_string())?;
    let body = pr_body(turn.secrets, turn.summary, &sensitive);
    let pr = delivery
        .ensure_pr(&repo.name, &repo.path, &branch, base_branch, &title, &body)
        .await
        .map_err(|err| err.to_string())?;
    Ok(Some(format!("PR de {}: {}", repo.name, pr.url)))
}

pub(crate) async fn has_secret(secrets: &SecretRegistry, path: &Path) -> bool {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_SCANNED_BYTES {
        return false;
    }
    let Ok(bytes) = tokio::fs::read(path).await else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    secrets.redact(&text) != text
}

fn pr_body(secrets: &SecretRegistry, summary: &str, sensitive: &[String]) -> String {
    let mut body: String = secrets
        .redact(summary.trim())
        .chars()
        .take(MAX_BODY_CHARS)
        .collect();
    if !sensitive.is_empty() {
        body.push_str("\n\nNot included (secret files): ");
        body.push_str(&sensitive.join(", "));
    }
    body
}

fn commit_title(title: &str) -> String {
    let line = title.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        "Changes from the chat".to_owned()
    } else {
        line.chars().take(72).collect()
    }
}

/// One branch per chat, readable and unique: `kern/<title>-<end of the id>`.
pub(crate) fn branch_name(title: &str, chat_id: &str) -> String {
    let mut slug = String::new();
    for ch in title.chars().flat_map(char::to_lowercase) {
        let ch = match ch {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            other => other,
        };
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    let id: String = chat_id
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>()
        .to_ascii_lowercase();
    if slug.is_empty() {
        format!("kern/chat-{id}")
    } else {
        format!("kern/{slug}-{id}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_reads_like_the_chat_and_is_safe_for_git() {
        assert_eq!(
            branch_name(
                "Quiero crear una sección de paradas!",
                "01M9EP5XDDNBSM062ENCCJEGK1"
            ),
            "kern/quiero-crear-una-seccion-de-paradas-cjegk1"
        );
        assert_eq!(branch_name("  ¿?  ", "01ABCDEF"), "kern/chat-abcdef");
        let long = branch_name(&"a b ".repeat(60), "01ABCDEF");
        assert!(long.len() <= "kern/".len() + 41 + 7, "{long}");
        assert!(!long.contains("--"));
    }

    #[test]
    fn the_title_of_the_commit_is_one_short_line() {
        assert_eq!(commit_title(""), "Changes from the chat");
        assert_eq!(commit_title("Paradas\nmás texto"), "Paradas");
        assert_eq!(commit_title(&"x".repeat(100)).len(), 72);
    }
}
