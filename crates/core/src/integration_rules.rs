//! What Kern checks and fixes before the work of a task joins the rest of its
//! session: files outside its zone, and migrations that took the same number.

use crate::backlog::Zone;
use crate::waves::path_within;

/// The changed files of `repo` that no zone of the task covers.
pub fn files_outside_zone<'a>(zones: &[Zone], repo: &str, changed: &'a [String]) -> Vec<&'a str> {
    changed
        .iter()
        .filter(|file| {
            !zones.iter().any(|zone| {
                zone.repo == repo
                    && (zone.paths.is_empty()
                        || zone.paths.iter().any(|path| path_within(file, path)))
            })
        })
        .map(String::as_str)
        .collect()
}

/// The new names for the `incoming` migrations whose number is already taken by
/// `existing`. Names are `<number><separator><rest>` and keep their width.
pub fn renumber_migrations(existing: &[String], incoming: &[String]) -> Vec<(String, String)> {
    let mut taken: Vec<u64> = existing
        .iter()
        .filter_map(|name| split_number(name).map(|(number, _)| number))
        .collect();
    let mut incoming: Vec<&String> = incoming.iter().collect();
    incoming.sort_by_key(|name| split_number(name).map(|(number, _)| number));
    let mut renames = Vec::new();
    for name in incoming {
        let Some((number, rest)) = split_number(name) else {
            continue;
        };
        if !taken.contains(&number) {
            taken.push(number);
            continue;
        }
        let next = taken.iter().max().map_or(number, |highest| highest + 1);
        let width = name.len() - rest.len();
        renames.push((name.clone(), format!("{next:0width$}{rest}")));
        taken.push(next);
    }
    renames
}

/// What makes a change worth stopping for even inside a confirmed backlog.
const RISKS: [(&str, &[&str]); 3] = [
    (
        "esquema de datos",
        &[
            "migration",
            "migración",
            "schema.prisma",
            ".sql",
            "alter table",
            "drop table",
        ],
    ),
    (
        "permisos",
        &[
            "auth/",
            "auth.",
            "auth_",
            "authentic",
            "authoriz",
            "autentica",
            "oauth",
            "permission",
            "permiso",
            "sandbox",
            "credential",
            "secret",
        ],
    ),
    ("pagos", &["payment", "billing", "stripe", "pago", "cobro"]),
];

/// The kind of risk of a plan, from the words it uses.
pub fn risk_in_text(text: &str) -> Option<&'static str> {
    risk_cause_in_text(text).map(|(risk, _)| risk)
}

/// The kind of risk of a plan and the word that gave it away, so the user
/// can see why Kern asks. A word only counts at the start of a word of the
/// text: `author` or `oauthor` are not `auth`.
pub fn risk_cause_in_text(text: &str) -> Option<(&'static str, &'static str)> {
    let text = text.to_lowercase();
    RISKS.iter().find_map(|(risk, words)| {
        words
            .iter()
            .find(|word| starts_a_word(&text, word))
            .map(|word| (*risk, *word))
    })
}

fn starts_a_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        // Words that start with a symbol (`.sql`) already mark their boundary.
        !word.starts_with(|c: char| c.is_alphanumeric())
            || !text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
    })
}

/// The kind of risk of a change, from the files it touches.
pub fn risk_in_paths(paths: &[String]) -> Option<&'static str> {
    paths.iter().find_map(|path| risk_in_text(path))
}

fn split_number(name: &str) -> Option<(u64, &str)> {
    let digits = name.find(|c: char| !c.is_ascii_digit())?;
    Some((name[..digits].parse().ok()?, &name[digits..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn schema_permission_and_payment_changes_are_risks() {
        for path in [
            "db/migrations/0002_x.sql",
            "src/auth/session.rs",
            "web/billing.ts",
        ] {
            assert!(risk_in_paths(&names(&[path])).is_some(), "{path}");
        }
        assert!(risk_in_paths(&names(&["src/reports/csv.rs"])).is_none());
    }

    #[test]
    fn a_risk_names_the_word_and_ignores_it_inside_other_words() {
        assert_eq!(
            risk_cause_in_text("Add the Dexie migration to version 4"),
            Some(("esquema de datos", "migration"))
        );
        assert_eq!(
            risk_cause_in_text("Reuse server/auth/session.ts"),
            Some(("permisos", "auth/"))
        );
        // The organizer is the author of the event; nothing about access.
        assert_eq!(
            risk_in_text("The author of the event is its organizer"),
            None
        );
        assert_eq!(risk_in_text("a co-authored note"), None);
    }

    #[test]
    fn only_files_of_the_zone_are_inside() {
        let zones = [Zone {
            repo: "app".to_owned(),
            paths: names(&["src/reports", "docs/*.md"]),
        }];
        let changed = names(&[
            "src/reports/csv.rs",
            "src/reports_old.rs",
            "docs/a.md",
            "Cargo.toml",
        ]);
        assert_eq!(
            files_outside_zone(&zones, "app", &changed),
            ["src/reports_old.rs", "Cargo.toml"]
        );
        assert_eq!(files_outside_zone(&zones, "web", &changed).len(), 4);
    }

    #[test]
    fn a_migration_with_a_taken_number_gets_the_next_free_one() {
        let existing = names(&["0001_a.sql", "0002_b.sql"]);
        let incoming = names(&["0002_c.sql", "0003_d.sql"]);
        assert_eq!(
            renumber_migrations(&existing, &incoming),
            [
                ("0002_c.sql".to_owned(), "0003_c.sql".to_owned()),
                ("0003_d.sql".to_owned(), "0004_d.sql".to_owned()),
            ]
        );
        assert!(renumber_migrations(&existing, &names(&["0003_d.sql"])).is_empty());
    }
}
