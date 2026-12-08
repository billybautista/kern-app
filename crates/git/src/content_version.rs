//! Identity of the code in a worktree, committed or not.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::GitError;
use crate::git_cli::GitCli;

/// Tree id of everything a commit of `worktree` would hold right now.
///
/// Committing does not change it and any edit does, including files git does not
/// track yet. Ignored files do not count. The index and the objects it needs are
/// temporary, so the repository of the user stays as it was.
pub async fn content_version(cli: &GitCli, worktree: &Path) -> Result<String, GitError> {
    let paths = cli
        .run(
            worktree,
            ["rev-parse", "--git-path", "index", "--git-path", "objects"],
        )
        .await?
        .stdout_lossy();
    let mut paths = paths.lines().map(|line| worktree.join(line.trim()));
    let (Some(index), Some(objects)) = (paths.next(), paths.next()) else {
        return Err(GitError::Parse(
            "git rev-parse --git-path returned no paths".to_owned(),
        ));
    };

    let scratch = tempfile::tempdir()?;
    let scratch_index = scratch.path().join("index");
    let scratch_objects = scratch.path().join("objects");
    std::fs::create_dir(&scratch_objects)?;
    // The copy keeps the file times git recorded, so only edited files are read again.
    // It also keeps its own time: git compares both to find an edit made in the same
    // instant as the last index write.
    if index.is_file() {
        std::fs::copy(&index, &scratch_index)?;
        std::fs::File::options()
            .write(true)
            .open(&scratch_index)?
            .set_modified(std::fs::metadata(&index)?.modified()?)?;
    }
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let env = BTreeMap::from([
        ("GIT_INDEX_FILE".to_owned(), text(&scratch_index)),
        ("GIT_OBJECT_DIRECTORY".to_owned(), text(&scratch_objects)),
        (
            "GIT_ALTERNATE_OBJECT_DIRECTORIES".to_owned(),
            text(&objects),
        ),
    ]);
    run_with(cli, worktree, &["add", "--all"], &env).await?;
    Ok(run_with(cli, worktree, &["write-tree"], &env)
        .await?
        .trim()
        .to_owned())
}

async fn run_with(
    cli: &GitCli,
    worktree: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
) -> Result<String, GitError> {
    let output = cli
        .run_raw_with_env(worktree, args.iter().copied(), env.clone())
        .await?;
    if output.success {
        return Ok(output.stdout_lossy());
    }
    Err(GitError::CommandFailed {
        args: args.join(" "),
        exit_code: output.exit_code,
        stderr: cli.config().redactor.redact(output.stderr_lossy().trim()),
    })
}
