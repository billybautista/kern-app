//! What a session knows about its repositories before it reads any code: the
//! rules each repository's team wrote (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`,
//! `.agents/rules/`), its commands and its top level.
//!
//! Kern builds this itself so every provider starts with the same context, and
//! with every repository of the project, not only the one it starts in. It is
//! cheap on purpose: no source file is read; the agent explores when it needs to.
//! A rule file over its budget is named with its path instead of copied.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// One rule file can take this much; a bigger one is only named.
pub const MAX_RULE_FILE_BYTES: u64 = 24 * 1024;
/// All the rules of a session together, across repositories.
pub const MAX_RULES_CHARS: usize = 64_000;

/// Rule files read in every directory from the working directory to the root.
const RULE_FILE_NAMES: &[&str] = &["AGENTS.md", "CLAUDE.md", "GEMINI.md"];
/// Rule folders read at the root of the repository only.
const RULE_DIRS: &[&str] = &[".agents/rules", ".claude/rules"];
/// Directories that hold no rules a team wrote, and are too big to walk.
const SKIPPED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".turbo",
    ".cache",
    "vendor",
    "__pycache__",
    "venv",
    ".venv",
    "coverage",
];
/// How deep the search for rule files in subfolders goes.
const NESTED_DEPTH: usize = 3;
const MAX_NESTED: usize = 20;
const MAX_TOP_LEVEL: usize = 60;

/// A repository as a session sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoBrief {
    pub name: String,
    /// Where the session works on it: the checkout or the worktree.
    pub dir: PathBuf,
    /// The detected stack, as the user sees it (`rust`, `node`, ...).
    pub stack: String,
    /// The detected commands, as `(purpose, command)`.
    pub commands: Vec<(String, String)>,
    /// What the session may do there, such as "starts here" or "read only".
    pub access: Option<String>,
}

/// The section of the instructions for these repositories. Empty without any.
/// The caller redacts it with the rest of the instructions.
pub async fn repo_context(repos: &[RepoBrief]) -> String {
    if repos.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "\n\n# Repositories of this session\n\nWhat Kern read before you started: the rules each repository's team wrote, its commands and its top level. Read the code yourself when the request needs it. Where a repository's rules contradict the instructions above, the instructions above win.",
    );
    let mut budget = MAX_RULES_CHARS;
    for repo in repos {
        render_repo(&mut text, repo, &mut budget).await;
    }
    text
}

async fn render_repo(text: &mut String, repo: &RepoBrief, budget: &mut usize) {
    let root = repository_root(&repo.dir).await;
    let mut header = format!("\n\n## {} ({}", repo.name, repo.stack);
    if let Some(access) = repo.access.as_deref().filter(|access| !access.is_empty()) {
        let _ = write!(header, ", {access}");
    }
    let _ = write!(header, "): {}", repo.dir.display());
    text.push_str(&header);

    if !repo.commands.is_empty() {
        let commands: Vec<String> = repo
            .commands
            .iter()
            .map(|(purpose, command)| format!("{purpose} `{command}`"))
            .collect();
        let _ = write!(text, "\nCommands: {}.", commands.join("; "));
    }
    let top = top_level(&root).await;
    if !top.is_empty() {
        let _ = write!(text, "\nTop level: {top}");
    }

    let rules = rule_files(&repo.dir, &root).await;
    let included: BTreeSet<PathBuf> = rules.iter().map(|rule| rule.path.clone()).collect();
    let nested = nested_rule_files(&repo.dir, &included).await;
    if !nested.is_empty() {
        let names: Vec<String> = nested.iter().map(|path| relative(path, &root)).collect();
        let _ = write!(
            text,
            "\nRules in subfolders, read the one of a folder before you change it: {}",
            names.join(", ")
        );
    }
    for rule in rules {
        let name = relative(&rule.path, &root);
        match rule.body {
            Some(body) if body.chars().count() <= *budget => {
                *budget -= body.chars().count();
                let _ = write!(text, "\n\n### {name}\n\n{body}");
            }
            _ => {
                let _ = write!(
                    text,
                    "\n\n### {name}\n\nToo long to include ({} KB): read {} before you work in this repository.",
                    rule.bytes.div_ceil(1024),
                    rule.path.display()
                );
            }
        }
    }
}

struct RuleFile {
    path: PathBuf,
    bytes: u64,
    /// `None` when the file is over [`MAX_RULE_FILE_BYTES`].
    body: Option<String>,
}

/// The nearest directory at or above `dir` with a `.git` entry (a folder in a
/// checkout, a file in a worktree). `dir` itself when there is none.
async fn repository_root(dir: &Path) -> PathBuf {
    for candidate in dir.ancestors() {
        if tokio::fs::symlink_metadata(candidate.join(".git"))
            .await
            .is_ok()
        {
            return candidate.to_path_buf();
        }
    }
    dir.to_path_buf()
}

/// The rule files from the root down to `dir`, the general ones first. The
/// same file twice (a symlink, or a copy with the same text) is kept once.
async fn rule_files(dir: &Path, root: &Path) -> Vec<RuleFile> {
    let mut levels: Vec<&Path> = dir
        .ancestors()
        .take_while(|level| level.starts_with(root))
        .collect();
    levels.reverse();

    let mut candidates: Vec<PathBuf> = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        for name in RULE_FILE_NAMES {
            candidates.push(level.join(name));
        }
        if index == 0 {
            for rule_dir in RULE_DIRS {
                candidates.extend(markdown_files(&level.join(rule_dir)).await);
            }
        }
    }

    let mut seen_paths = BTreeSet::new();
    let mut seen_bodies = BTreeSet::new();
    let mut rules = Vec::new();
    for path in candidates {
        let Some(rule) = read_rule(&path).await else {
            continue;
        };
        let canonical = tokio::fs::canonicalize(&path)
            .await
            .unwrap_or_else(|_| path.clone());
        if !seen_paths.insert(canonical) {
            continue;
        }
        if let Some(body) = &rule.body
            && !seen_bodies.insert(body.clone())
        {
            continue;
        }
        rules.push(rule);
    }
    rules
}

async fn read_rule(path: &Path) -> Option<RuleFile> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = meta.len();
    if bytes > MAX_RULE_FILE_BYTES {
        return Some(RuleFile {
            path: path.to_path_buf(),
            bytes,
            body: None,
        });
    }
    let body = tokio::fs::read_to_string(path).await.ok()?;
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    Some(RuleFile {
        path: path.to_path_buf(),
        bytes,
        body: Some(body.to_owned()),
    })
}

/// The `.md` files of a folder, by name.
async fn markdown_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return Vec::new();
    };
    let mut files = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// Rule files in the folders below `dir`, not already included, so the agent
/// knows where to look. Only their paths: they are read when needed.
async fn nested_rule_files(dir: &Path, included: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), 0usize)];
    while let Some((folder, depth)) = pending.pop() {
        let Ok(mut entries) = tokio::fs::read_dir(&folder).await else {
            continue;
        };
        let mut children = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let Ok(kind) = entry.file_type().await else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_dir() {
                if depth < NESTED_DEPTH && !skipped_dir(&name) {
                    children.push(entry.path());
                }
            } else if depth > 0
                && RULE_FILE_NAMES.contains(&name.as_str())
                && !included.contains(&entry.path())
            {
                found.push(entry.path());
            }
        }
        children.sort();
        for child in children.into_iter().rev() {
            pending.push((child, depth + 1));
        }
    }
    found.sort();
    found.truncate(MAX_NESTED);
    found
}

/// The entries at the root, folders first with a trailing `/`.
async fn top_level(root: &Path) -> String {
    let Ok(mut entries) = tokio::fs::read_dir(root).await else {
        return String::new();
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Secret files are never read; naming them only invites trying.
        if name == ".DS_Store" || name.starts_with(".env") {
            continue;
        }
        match entry.file_type().await {
            Ok(kind) if kind.is_dir() => {
                if !skipped_dir(&name) {
                    folders.push(format!("{name}/"));
                }
            }
            Ok(_) => files.push(name),
            Err(_) => {}
        }
    }
    folders.sort();
    files.sort();
    let mut names: Vec<String> = folders.into_iter().chain(files).collect();
    let hidden = names.len().saturating_sub(MAX_TOP_LEVEL);
    names.truncate(MAX_TOP_LEVEL);
    let mut text = names.join(" ");
    if hidden > 0 {
        let _ = write!(text, " (and {hidden} more)");
    }
    text
}

fn skipped_dir(name: &str) -> bool {
    SKIPPED_DIRS.contains(&name)
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn brief(dir: &Path) -> RepoBrief {
        RepoBrief {
            name: "app".to_owned(),
            dir: dir.to_path_buf(),
            stack: "node".to_owned(),
            commands: vec![("install".to_owned(), "pnpm install".to_owned())],
            access: Some("starts here".to_owned()),
        }
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[tokio::test]
    async fn reads_the_rules_from_the_root_down_to_the_working_dir() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join("AGENTS.md"), "root rules");
        write(&root.join("apps/web/AGENTS.md"), "web rules");
        write(&root.join(".agents/rules/style.md"), "style rules");

        let text = repo_context(&[brief(&root.join("apps/web"))]).await;

        let root_at = text.find("root rules").unwrap();
        let style_at = text.find("style rules").unwrap();
        let web_at = text.find("web rules").unwrap();
        assert!(root_at < style_at && style_at < web_at, "{text}");
        assert!(text.contains("Commands: install `pnpm install`."));
    }

    #[tokio::test]
    async fn a_worktree_with_a_git_file_is_a_root() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().join("worktree");
        write(&root.join(".git"), "gitdir: /elsewhere");
        write(&root.join("AGENTS.md"), "worktree rules");
        // Above the worktree: never read.
        write(&repo.path().join("AGENTS.md"), "outside rules");

        let text = repo_context(&[brief(&root)]).await;

        assert!(text.contains("worktree rules"));
        assert!(!text.contains("outside rules"));
    }

    #[tokio::test]
    async fn a_big_rule_file_is_named_not_copied() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        let big = "x".repeat(usize::try_from(MAX_RULE_FILE_BYTES).unwrap() + 1);
        write(&root.join("CLAUDE.md"), &big);

        let text = repo_context(&[brief(root)]).await;

        assert!(!text.contains(&big));
        assert!(text.contains("Too long to include"));
        assert!(text.contains(&root.join("CLAUDE.md").display().to_string()));
    }

    #[tokio::test]
    async fn the_total_budget_turns_the_rest_into_paths() {
        let repos = [(); 3].map(|()| tempfile::tempdir().unwrap());
        // Each fits its own cap; the three together pass the session's budget.
        let length = MAX_RULES_CHARS / 3 + 1;
        assert!(length as u64 <= MAX_RULE_FILE_BYTES);
        let bodies = ['x', 'y', 'z'].map(|letter| letter.to_string().repeat(length));
        for (repo, body) in repos.iter().zip(&bodies) {
            std::fs::create_dir(repo.path().join(".git")).unwrap();
            write(&repo.path().join("AGENTS.md"), body);
        }

        let briefs: Vec<RepoBrief> = repos.iter().map(|repo| brief(repo.path())).collect();
        let text = repo_context(&briefs).await;

        assert!(text.contains(&bodies[0]));
        assert!(text.contains(&bodies[1]));
        assert!(!text.contains(&bodies[2]));
        assert_eq!(text.matches("Too long to include").count(), 1);
    }

    #[tokio::test]
    async fn the_same_rules_twice_are_kept_once() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join("AGENTS.md"), "shared rules");
        write(&root.join("CLAUDE.md"), "shared rules");

        let text = repo_context(&[brief(root)]).await;

        assert_eq!(text.matches("shared rules").count(), 1);
    }

    #[tokio::test]
    async fn nested_rules_are_pointers_and_heavy_folders_are_skipped() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join("crates/core/AGENTS.md"), "core rules");
        write(&root.join("node_modules/pkg/AGENTS.md"), "package rules");
        write(&root.join(".env"), "SECRET=1");
        write(&root.join("package.json"), "{}");

        let text = repo_context(&[brief(root)]).await;

        assert!(text.contains("crates/core/AGENTS.md"));
        assert!(!text.contains("core rules"));
        assert!(!text.contains("package rules"));
        assert!(!text.contains("node_modules"));
        assert!(!text.contains(".env"));
        assert!(text.contains("Top level: crates/ package.json"));
    }
}
