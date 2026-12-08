//! Spanish wording of statuses and task kinds, and the simple table layout.

use protocol::{FeatureStatus, HumanTaskKind};

pub fn status_label(status: FeatureStatus) -> &'static str {
    match status {
        FeatureStatus::Running => "en curso",
        FeatureStatus::WaitingForUser => "esperando respuesta",
        FeatureStatus::Paused => "pausada",
        FeatureStatus::Blocked => "bloqueada",
        FeatureStatus::Interrupted => "interrumpida",
        FeatureStatus::Completed => "completada",
        FeatureStatus::Failed => "fallida",
        FeatureStatus::Cancelled => "cancelada",
    }
}

pub fn task_kind_label(kind: HumanTaskKind) -> &'static str {
    match kind {
        HumanTaskKind::Question => "pregunta",
        HumanTaskKind::Approval => "aprobación",
        HumanTaskKind::Permission => "permiso",
        HumanTaskKind::MissingSetup => "configuración faltante",
        HumanTaskKind::ManualVerification => "verificación manual",
        HumanTaskKind::DeliveryApproval => "aprobación de entrega",
        HumanTaskKind::TechnicalBlock => "bloqueo técnico",
    }
}

/// Left-aligned columns separated by two spaces; the last one is not padded.
pub fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in rows {
        let last = row.len().saturating_sub(1);
        let line: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                if index == last {
                    cell.clone()
                } else {
                    let pad = widths[index].saturating_sub(cell.chars().count());
                    format!("{cell}{}", " ".repeat(pad))
                }
            })
            .collect();
        out.push_str(line.join("  ").trim_end());
        out.push('\n');
    }
    out
}

pub fn duration_text(ms: i64) -> String {
    let seconds = (ms.max(0) / 1000).unsigned_abs();
    let (hours, minutes, seconds) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds} s"),
        (0, _) => format!("{minutes} min {seconds} s"),
        _ => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_aligns_columns() {
        let rows = vec![
            vec!["ID".to_owned(), "ESTADO".to_owned(), "TÍTULO".to_owned()],
            vec![
                "FEAT-001".to_owned(),
                "en curso".to_owned(),
                "Login".to_owned(),
            ],
        ];
        assert_eq!(
            table(&rows),
            "ID        ESTADO    TÍTULO\nFEAT-001  en curso  Login\n"
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration_text(45_000), "45 s");
        assert_eq!(duration_text(125_000), "2 min 5 s");
        assert_eq!(duration_text(3_900_000), "1 h 5 min");
    }
}
