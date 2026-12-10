//! Cloning a repository and moving between the branches of a checkout.

use std::path::{Path, PathBuf};

use crate::error::GitError;
use crate::git_cli::GitCli;
use crate::worktree_disk::has_uncommitted_changes;

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Parse(message.into())
}

/// The URL `git clone` gets. Accepts `owner/repo` (GitHub), `https://`,
/// `ssh://` and `git@host:path`. Anything that could be read as an option or
/// reach a local path or another transport is refused.
pub fn clone_url(input: &str) -> Result<String, GitError> {
    let input = input.trim();
    if input.is_empty() || input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid("la URL del repositorio no es válida"));
    }
    if input.starts_with('-') {
        return Err(invalid("la URL del repositorio no es válida"));
    }
    let is_slug = {
        let mut parts = input.split('/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(owner), Some(repo), None) => {
                let ok = |part: &str| {
                    !part.is_empty()
                        && part != "."
                        && part != ".."
                        && part
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                };
                ok(owner) && ok(repo)
            }
            _ => false,
        }
    };
    if is_slug {
        let repo = input.trim_end_matches(".git");
        return Ok(format!("https://github.com/{repo}.git"));
    }
    let lower = input.to_ascii_lowercase();
    let scp_like = !lower.contains("://")
        && input.contains('@')
        && input.contains(':')
        && !input.starts_with('/');
    if lower.starts_with("https://") || lower.starts_with("ssh://") || scp_like {
        return Ok(input.to_owned());
    }
    Err(invalid(
        "usá una URL https, ssh o el formato dueño/repo de GitHub",
    ))
}

/// The folder name a clone of `url` gets by default.
pub fn clone_folder_name(url: &str) -> String {
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("repo");
    let name = last.trim_end_matches(".git");
    if name.is_empty() || name == "." || name == ".." {
        "repo".to_owned()
    } else {
        name.to_owned()
    }
}

/// Clones `url` into `parent/name`. `parent` must exist and the target must not.
pub async fn clone_repository(
    cli: &GitCli,
    url: &str,
    parent: &Path,
    name: &str,
) -> Result<PathBuf, GitError> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || name.starts_with('-')
    {
        return Err(invalid("el nombre de la carpeta no es válido"));
    }
    if !parent.is_dir() {
        return Err(invalid("la carpeta de destino no existe"));
    }
    let target = parent.join(name);
    if target.exists() {
        return Err(invalid(
            "ya existe una carpeta con ese nombre en el destino",
        ));
    }
    cli.run(parent, ["clone", "--", url, name]).await?;
    Ok(target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchList {
    /// `None` on a detached HEAD.
    pub current: Option<String>,
    pub branches: Vec<String>,
    pub dirty: bool,
}

pub async fn list_branches(cli: &GitCli, repo: &Path) -> Result<BranchList, GitError> {
    let current = cli
        .run_raw(repo, ["symbolic-ref", "--short", "-q", "HEAD"])
        .await?;
    let current = current
        .success
        .then(|| current.stdout_lossy().trim().to_owned())
        .filter(|name| !name.is_empty());
    let listed = cli
        .run(repo, ["branch", "--format=%(refname:short)"])
        .await?;
    let branches = listed
        .stdout_lossy()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('('))
        .map(str::to_owned)
        .collect();
    let dirty = has_uncommitted_changes(cli, repo).await?;
    Ok(BranchList {
        current,
        branches,
        dirty,
    })
}

/// Moves the checkout to `branch`, creating it from HEAD when `create`. It
/// never discards work: with uncommitted changes it refuses.
pub async fn switch_branch(
    cli: &GitCli,
    repo: &Path,
    branch: &str,
    create: bool,
) -> Result<(), GitError> {
    let branch = branch.trim();
    if branch.is_empty() || branch.starts_with('-') {
        return Err(invalid("el nombre de la rama no es válido"));
    }
    let valid = cli
        .run_raw(repo, ["check-ref-format", "--branch", branch])
        .await?;
    if !valid.success {
        return Err(invalid("el nombre de la rama no es válido"));
    }
    if has_uncommitted_changes(cli, repo).await? {
        return Err(invalid(
            "el repositorio tiene cambios sin commitear; guardalos antes de cambiar de rama",
        ));
    }
    if create {
        cli.run(repo, ["switch", "-c", branch]).await?;
    } else {
        cli.run(repo, ["switch", branch]).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_forms_that_clone() {
        assert_eq!(
            clone_url("owner/repo").ok().as_deref(),
            Some("https://github.com/owner/repo.git")
        );
        assert_eq!(
            clone_url("https://github.com/a/b.git").ok().as_deref(),
            Some("https://github.com/a/b.git")
        );
        assert_eq!(
            clone_url("git@github.com:a/b.git").ok().as_deref(),
            Some("git@github.com:a/b.git")
        );
        assert!(clone_url("ssh://git@host/a/b").is_ok());
    }

    #[test]
    fn refuses_options_local_paths_and_other_transports() {
        for bad in [
            "",
            "--upload-pack=touch /tmp/x",
            "-oProxyCommand=x",
            "/etc/passwd",
            "../repo",
            "file:///tmp/repo",
            "ext::sh -c id",
            "http://insecure/a/b",
            "owner/repo/extra",
            "a b/c",
        ] {
            assert!(clone_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_the_folder_after_the_repository() {
        assert_eq!(
            clone_folder_name("https://github.com/a/proyecto.git"),
            "proyecto"
        );
        assert_eq!(clone_folder_name("git@github.com:a/b.git"), "b");
        assert_eq!(clone_folder_name("https://h/a/b/"), "b");
    }
}
