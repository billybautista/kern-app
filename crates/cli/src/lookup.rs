//! Resolving what the user typed: workspaces by name or id, features by
//! readable (`FEAT-001`) or internal id.

use protocol::{FeatureSummary, WorkspaceSummary};

use crate::errors::CliError;
use crate::terminal_text::clean_line;

#[derive(Debug, Clone)]
pub struct FeatureRow {
    pub workspace_name: String,
    pub summary: FeatureSummary,
}

fn describe_workspace(workspace: &WorkspaceSummary) -> String {
    format!("{} ({})", clean_line(&workspace.name), workspace.id)
}

pub fn pick_workspace<'a>(
    workspaces: &'a [WorkspaceSummary],
    wanted: Option<&str>,
) -> Result<&'a WorkspaceSummary, CliError> {
    let options = || {
        workspaces
            .iter()
            .map(|workspace| format!("  - {}", describe_workspace(workspace)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let Some(wanted) = wanted else {
        return match workspaces {
            [] => Err(CliError::not_found(
                "No hay ningún workspace. Creá uno en la app.",
            )),
            [only] => Ok(only),
            _ => Err(CliError::not_found(format!(
                "Hay varios workspaces; elegí uno con --workspace:\n{}",
                options()
            ))),
        };
    };
    if let Some(found) = workspaces.iter().find(|workspace| workspace.id == wanted) {
        return Ok(found);
    }
    let by_name: Vec<&WorkspaceSummary> = workspaces
        .iter()
        .filter(|workspace| workspace.name.eq_ignore_ascii_case(wanted))
        .collect();
    match by_name.as_slice() {
        [only] => Ok(only),
        [] => Err(CliError::not_found(format!(
            "No existe el workspace «{}». Los que hay:\n{}",
            clean_line(wanted),
            options()
        ))),
        many => Err(CliError::not_found(format!(
            "Hay varios workspaces con el nombre «{}»; usá el id:\n{}",
            clean_line(wanted),
            many.iter()
                .map(|workspace| format!("  - {}", describe_workspace(workspace)))
                .collect::<Vec<_>>()
                .join("\n")
        ))),
    }
}

pub fn pick_feature<'a>(rows: &'a [FeatureRow], wanted: &str) -> Result<&'a FeatureRow, CliError> {
    if let Some(found) = rows.iter().find(|row| row.summary.id == wanted) {
        return Ok(found);
    }
    let matches: Vec<&FeatureRow> = rows
        .iter()
        .filter(|row| row.summary.readable_id.eq_ignore_ascii_case(wanted))
        .collect();
    match matches.as_slice() {
        [only] => Ok(only),
        [] => Err(CliError::not_found(format!(
            "No existe la feature «{}». Mirá las que hay con `kern feature list`.",
            clean_line(wanted)
        ))),
        many => Err(CliError::not_found(format!(
            "El id {} es ambiguo; usá el id interno de una de estas:\n{}",
            clean_line(wanted),
            many.iter()
                .map(|row| format!(
                    "  - {} en {}: {} (id interno {})",
                    row.summary.readable_id,
                    clean_line(&row.workspace_name),
                    clean_line(&row.summary.title),
                    row.summary.id
                ))
                .collect::<Vec<_>>()
                .join("\n")
        ))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use protocol::FeatureStatus;

    fn workspace(id: &str, name: &str) -> WorkspaceSummary {
        WorkspaceSummary {
            id: id.to_owned(),
            name: name.to_owned(),
            root_path: None,
            repository_count: 1,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn row(id: &str, readable: &str, workspace: &str) -> FeatureRow {
        FeatureRow {
            workspace_name: workspace.to_owned(),
            summary: FeatureSummary {
                id: id.to_owned(),
                workspace_id: "w".to_owned(),
                readable_id: readable.to_owned(),
                title: format!("title {id}"),
                status: FeatureStatus::Running,
                current_step: None,
                created_at: String::new(),
                updated_at: String::new(),
            },
        }
    }

    #[test]
    fn a_single_workspace_is_used_without_the_flag() {
        let workspaces = vec![workspace("w1", "App")];
        assert_eq!(pick_workspace(&workspaces, None).unwrap().id, "w1");
    }

    #[test]
    fn several_workspaces_without_the_flag_list_them() {
        let workspaces = vec![workspace("w1", "App"), workspace("w2", "Web")];
        let error = pick_workspace(&workspaces, None).unwrap_err().to_string();
        assert!(error.contains("App (w1)") && error.contains("Web (w2)"));
    }

    #[test]
    fn workspace_is_found_by_id_or_name_ignoring_case() {
        let workspaces = vec![workspace("w1", "App"), workspace("w2", "Web")];
        assert_eq!(pick_workspace(&workspaces, Some("w2")).unwrap().id, "w2");
        assert_eq!(pick_workspace(&workspaces, Some("app")).unwrap().id, "w1");
        assert!(pick_workspace(&workspaces, Some("nope")).is_err());
        assert!(pick_workspace(&[], None).is_err());
    }

    #[test]
    fn readable_and_internal_ids_resolve() {
        let rows = vec![
            row("id-1", "FEAT-001", "App"),
            row("id-2", "FEAT-002", "App"),
        ];
        assert_eq!(pick_feature(&rows, "feat-002").unwrap().summary.id, "id-2");
        assert_eq!(pick_feature(&rows, "id-1").unwrap().summary.id, "id-1");
        assert!(pick_feature(&rows, "FEAT-009").is_err());
    }

    #[test]
    fn an_ambiguous_readable_id_lists_every_option_and_an_internal_id_still_works() {
        let rows = vec![
            row("id-1", "FEAT-001", "App"),
            row("id-2", "FEAT-001", "Web"),
        ];
        let error = pick_feature(&rows, "FEAT-001").unwrap_err().to_string();
        assert!(error.contains("id-1") && error.contains("id-2"));
        assert!(error.contains("App") && error.contains("Web"));
        assert_eq!(pick_feature(&rows, "id-2").unwrap().summary.id, "id-2");
    }
}
