//! A stored repository as an agent session sees it (`agents::RepoBrief`): where
//! it works on it, its stack and its detected commands.

use std::path::PathBuf;

use agents::RepoBrief;
use store::Repository;

/// `dir` is where the session works on the repository: its checkout or its
/// worktree.
pub fn repo_brief(repo: &Repository, dir: PathBuf, access: Option<&str>) -> RepoBrief {
    let commands = &repo.commands;
    let named = [
        ("install", &commands.install),
        ("typecheck", &commands.typecheck),
        ("lint", &commands.lint),
        ("test", &commands.test),
        ("build", &commands.build),
        ("start", &commands.start),
    ];
    RepoBrief {
        name: repo.name.clone(),
        dir,
        stack: repo.stack.to_string(),
        commands: named
            .into_iter()
            .filter_map(|(purpose, command)| {
                command
                    .as_deref()
                    .filter(|command| !command.trim().is_empty())
                    .map(|command| (purpose.to_owned(), command.to_owned()))
            })
            .collect(),
        access: access.map(str::to_owned),
    }
}
