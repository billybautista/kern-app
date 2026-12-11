//! What the machine lacks for the tasks of a plan to run, checked while the
//! plan waits to be confirmed: the providers its agents run on, `git`, `gh`
//! and the tools its repositories install with. The user hears about it
//! before the tasks exist, not when one of them is halfway through.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use agents::AuthState;
use git::{GhAuth, GhCli};
use protocol::{EnvironmentIssue, EnvironmentIssueKind};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

/// How long a `gh` that answered "logged in" is believed without asking again.
const GH_LOGGED_IN_TTL_MS: i64 = 5 * 60 * 1000;

/// The last `gh` that answered "logged in": its binary and when.
static GH_LOGGED_IN: Mutex<Option<(PathBuf, i64)>> = Mutex::new(None);

/// One agent of the plan and the providers of its chain, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentProviders {
    pub name: String,
    pub providers: Vec<String>,
}

/// Whether a provider can run a turn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readiness {
    Ready,
    Missing,
    LoggedOut,
    /// Installed, but it cannot tell whether it is logged in: it may work.
    Unknown,
}

impl Readiness {
    fn usable(self) -> bool {
        matches!(self, Self::Ready | Self::Unknown)
    }
}

/// A tool one repository needs, and whether it is on `PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoTool {
    pub repo: String,
    pub tool: String,
    pub found: bool,
}

/// Everything the check looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    pub agents: Vec<AgentProviders>,
    pub providers: BTreeMap<String, Readiness>,
    pub git_found: bool,
    pub gh: GhAuth,
    pub tools: Vec<RepoTool>,
}

/// What is missing, the problems that stop something first and the ones a
/// backup model covers last.
pub(crate) fn assess(facts: &Facts) -> Vec<EnvironmentIssue> {
    let mut uncovered = Vec::new();
    let mut covered = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for provider in facts.agents.iter().flat_map(|agent| agent.providers.iter()) {
        if seen.contains(&provider.as_str()) {
            continue;
        }
        seen.push(provider);
        let readiness = readiness_of(facts, provider);
        let kind = match readiness {
            Readiness::Missing => EnvironmentIssueKind::ProviderMissing,
            Readiness::LoggedOut => EnvironmentIssueKind::ProviderLoggedOut,
            Readiness::Ready | Readiness::Unknown => continue,
        };
        let users: Vec<&AgentProviders> = facts
            .agents
            .iter()
            .filter(|agent| agent.providers.contains(provider))
            .collect();
        let is_covered = users.iter().all(|agent| {
            agent
                .providers
                .iter()
                .any(|other| other != provider && readiness_of(facts, other).usable())
        });
        let issue = EnvironmentIssue {
            kind,
            subject: Some(provider.clone()),
            agents: users.iter().map(|agent| agent.name.clone()).collect(),
            repos: Vec::new(),
            covered: is_covered,
        };
        if is_covered {
            covered.push(issue);
        } else {
            uncovered.push(issue);
        }
    }
    let mut issues = uncovered;
    if !facts.git_found {
        issues.push(bare(EnvironmentIssueKind::GitMissing));
    }
    match facts.gh {
        GhAuth::Missing => issues.push(bare(EnvironmentIssueKind::GhMissing)),
        GhAuth::LoggedOut => issues.push(bare(EnvironmentIssueKind::GhLoggedOut)),
        GhAuth::LoggedIn | GhAuth::Unknown => {}
    }
    let mut missing: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for tool in facts.tools.iter().filter(|tool| !tool.found) {
        let repos = missing.entry(tool.tool.as_str()).or_default();
        if !repos.contains(&tool.repo) {
            repos.push(tool.repo.clone());
        }
    }
    issues.extend(missing.into_iter().map(|(tool, repos)| EnvironmentIssue {
        kind: EnvironmentIssueKind::ToolMissing,
        subject: Some(tool.to_owned()),
        agents: Vec::new(),
        repos,
        covered: false,
    }));
    issues.extend(covered);
    issues
}

fn readiness_of(facts: &Facts, provider: &str) -> Readiness {
    // A provider kernd does not know is as good as not installed.
    facts
        .providers
        .get(provider)
        .copied()
        .unwrap_or(Readiness::Missing)
}

fn bare(kind: EnvironmentIssueKind) -> EnvironmentIssue {
    EnvironmentIssue {
        kind,
        subject: None,
        agents: Vec::new(),
        repos: Vec::new(),
        covered: false,
    }
}

/// The commands a repository installs its dependencies with: its package
/// manager and the program its install command runs.
pub(crate) fn required_tools(repo: &store::Repository) -> Vec<String> {
    let mut tools: Vec<String> = Vec::new();
    if let Some(manager) = repo.package_manager {
        tools.push(manager.as_str().to_owned());
    }
    if let Some(program) = repo.commands.install.as_deref().and_then(command_program)
        && !tools.contains(&program)
    {
        tools.push(program);
    }
    tools
}

/// Words that start a command line without being the tool it needs.
const NOT_A_TOOL: [&str; 9] = [
    "cd", "env", "export", "sudo", "sh", "bash", "zsh", "exec", "true",
];

/// The program a shell command line runs, after its `NAME=value` prefixes.
/// `None` for a path to a script or a line that starts with a shell word.
pub(crate) fn command_program(command: &str) -> Option<String> {
    let program = command
        .split_whitespace()
        .find(|word| !is_assignment(word))?;
    let plain = program
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (plain && !NOT_A_TOOL.contains(&program)).then(|| program.to_owned())
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// Checks the machine for the plan of `thread_id`.
pub(crate) async fn check(
    shared: &EngineShared,
    thread_id: &str,
    refresh: bool,
) -> Result<Vec<EnvironmentIssue>, EngineError> {
    let backlog = crate::thread_backlog::get(shared, thread_id).await?.backlog;
    let agents: Vec<AgentProviders> = backlog
        .map(|backlog| {
            backlog
                .team
                .iter()
                .map(|agent| {
                    let mut providers: Vec<String> = Vec::new();
                    for model in &agent.model_chain {
                        if !providers.contains(&model.provider_id) {
                            providers.push(model.provider_id.clone());
                        }
                    }
                    AgentProviders {
                        name: agent.name.clone(),
                        providers,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let snapshot = if refresh {
        let fresh = shared.providers.refresh().await;
        fresh.providers
    } else {
        shared.providers.list().await.providers
    };
    let providers = snapshot
        .into_iter()
        .map(|entry| {
            let readiness = if !entry.status.installed {
                Readiness::Missing
            } else {
                match entry.status.authenticated {
                    AuthState::Authenticated => Readiness::Ready,
                    AuthState::Unauthenticated => Readiness::LoggedOut,
                    AuthState::Unknown => Readiness::Unknown,
                }
            };
            (entry.id, readiness)
        })
        .collect();
    let path = search_path(&shared.data_dir);
    let git_found = agents::resolve_binary_path_in(&shared.git_config.git_bin, &path).is_some();
    let gh = gh_auth(shared, &path, refresh).await;
    let mut tools = Vec::new();
    for repo in crate::repo_readiness::plan_repositories(shared, thread_id).await? {
        for tool in required_tools(&repo) {
            let found = agents::resolve_binary_path_in(Path::new(&tool), &path).is_some();
            tools.push(RepoTool {
                repo: repo.name.clone(),
                tool,
                found,
            });
        }
    }
    Ok(assess(&Facts {
        agents,
        providers,
        git_found,
        gh,
        tools,
    }))
}

/// The `PATH` setup commands run with: Kern's own tools first.
fn search_path(data_dir: &Path) -> OsString {
    crate::setup_flow::tools_env(data_dir)
        .remove("PATH")
        .map(OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default()
}

async fn gh_auth(shared: &EngineShared, path: &OsString, refresh: bool) -> GhAuth {
    let Some(binary) = agents::resolve_binary_path_in(&shared.git_config.gh_bin, path) else {
        return GhAuth::Missing;
    };
    let now = shared.clock.now_ms();
    if !refresh && recently_logged_in(&binary, now) {
        return GhAuth::LoggedIn;
    }
    let config = shared.git_config.clone().with_gh_bin(binary.clone());
    let auth = GhCli::new(config).auth_status().await;
    if let Ok(mut last) = GH_LOGGED_IN.lock() {
        *last = (auth == GhAuth::LoggedIn).then_some((binary, now));
    }
    auth
}

fn recently_logged_in(binary: &Path, now: i64) -> bool {
    GH_LOGGED_IN.lock().is_ok_and(|last| {
        last.as_ref().is_some_and(|(seen, at)| {
            seen == binary && now.saturating_sub(*at) < GH_LOGGED_IN_TTL_MS
        })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn agent(name: &str, providers: &[&str]) -> AgentProviders {
        AgentProviders {
            name: name.to_owned(),
            providers: providers.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    fn facts(agents: Vec<AgentProviders>, providers: &[(&str, Readiness)]) -> Facts {
        Facts {
            agents,
            providers: providers
                .iter()
                .map(|(id, readiness)| ((*id).to_owned(), *readiness))
                .collect(),
            git_found: true,
            gh: GhAuth::LoggedIn,
            tools: Vec::new(),
        }
    }

    #[test]
    fn a_ready_machine_has_no_issues() {
        let facts = facts(
            vec![agent("Dev", &["claude"]), agent("Tech Lead", &["claude"])],
            &[("claude", Readiness::Ready)],
        );
        assert!(assess(&facts).is_empty());
    }

    #[test]
    fn a_logged_out_provider_without_backup_names_every_agent_on_it() {
        let facts = facts(
            vec![agent("Dev", &["claude"]), agent("Tech Lead", &["claude"])],
            &[("claude", Readiness::LoggedOut)],
        );
        let issues = assess(&facts);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, EnvironmentIssueKind::ProviderLoggedOut);
        assert_eq!(issues[0].subject.as_deref(), Some("claude"));
        assert_eq!(issues[0].agents, vec!["Dev", "Tech Lead"]);
        assert!(!issues[0].covered);
    }

    #[test]
    fn a_provider_kernd_does_not_know_counts_as_missing() {
        let facts = facts(vec![agent("Dev", &["gemini"])], &[]);
        let issues = assess(&facts);
        assert_eq!(issues[0].kind, EnvironmentIssueKind::ProviderMissing);
    }

    #[test]
    fn a_backup_that_may_work_covers_a_missing_primary_and_goes_last() {
        let facts = Facts {
            git_found: false,
            ..facts(
                vec![agent("Dev", &["codex", "claude"])],
                &[
                    ("codex", Readiness::Missing),
                    ("claude", Readiness::Unknown),
                ],
            )
        };
        let issues = assess(&facts);
        let kinds: Vec<_> = issues.iter().map(|issue| issue.kind).collect();
        assert_eq!(
            kinds,
            vec![
                EnvironmentIssueKind::GitMissing,
                EnvironmentIssueKind::ProviderMissing
            ]
        );
        assert!(issues[1].covered);
    }

    #[test]
    fn a_backup_covers_only_when_every_agent_on_the_provider_has_one() {
        let facts = facts(
            vec![
                agent("Dev", &["codex", "claude"]),
                agent("Reviewer", &["codex"]),
            ],
            &[
                ("codex", Readiness::LoggedOut),
                ("claude", Readiness::Ready),
            ],
        );
        let issues = assess(&facts);
        assert_eq!(issues.len(), 1);
        assert!(!issues[0].covered);
        assert_eq!(issues[0].agents, vec!["Dev", "Reviewer"]);
    }

    #[test]
    fn gh_missing_or_logged_out_is_an_issue_and_unknown_is_not() {
        for (gh, kind) in [
            (GhAuth::Missing, Some(EnvironmentIssueKind::GhMissing)),
            (GhAuth::LoggedOut, Some(EnvironmentIssueKind::GhLoggedOut)),
            (GhAuth::Unknown, None),
            (GhAuth::LoggedIn, None),
        ] {
            let facts = Facts {
                gh,
                ..facts(Vec::new(), &[])
            };
            assert_eq!(assess(&facts).first().map(|issue| issue.kind), kind);
        }
    }

    #[test]
    fn missing_tools_are_grouped_with_their_repositories() {
        let tool = |repo: &str, tool: &str, found: bool| RepoTool {
            repo: repo.to_owned(),
            tool: tool.to_owned(),
            found,
        };
        let facts = Facts {
            tools: vec![
                tool("web", "pnpm", false),
                tool("api", "cargo", true),
                tool("docs", "pnpm", false),
                tool("web", "pnpm", false),
            ],
            ..facts(Vec::new(), &[])
        };
        let issues = assess(&facts);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, EnvironmentIssueKind::ToolMissing);
        assert_eq!(issues[0].subject.as_deref(), Some("pnpm"));
        assert_eq!(issues[0].repos, vec!["web", "docs"]);
    }

    #[test]
    fn command_program_skips_assignments_and_refuses_scripts_and_shell_words() {
        assert_eq!(command_program("pnpm install").as_deref(), Some("pnpm"));
        assert_eq!(
            command_program("CI=true NODE_ENV=test pnpm install --frozen-lockfile").as_deref(),
            Some("pnpm")
        );
        assert_eq!(command_program("./scripts/install.sh"), None);
        assert_eq!(command_program("cd web && pnpm i"), None);
        assert_eq!(command_program("   "), None);
        assert_eq!(command_program("uv sync").as_deref(), Some("uv"));
    }

    #[test]
    fn required_tools_are_the_manager_and_the_install_program_once() {
        let mut repo = store::Repository {
            id: "r1".to_owned(),
            workspace_id: "w1".to_owned(),
            name: "web".to_owned(),
            path: "/tmp/web".to_owned(),
            stack: store::RepoStack::Node,
            package_manager: Some(store::PackageManager::Pnpm),
            commands: store::RepoCommands {
                install: Some("pnpm install".to_owned()),
                ..store::RepoCommands::default()
            },
            port: None,
            env_files: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert_eq!(required_tools(&repo), vec!["pnpm"]);
        repo.commands.install = Some("make deps".to_owned());
        assert_eq!(required_tools(&repo), vec!["pnpm", "make"]);
        repo.package_manager = None;
        repo.commands.install = None;
        assert!(required_tools(&repo).is_empty());
    }
}
