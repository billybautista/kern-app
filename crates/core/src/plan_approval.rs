//! Whether a chat message approves the plan that is waiting. Kern decides this
//! from the user's own words, never from what an agent says they meant.

/// Words that approve on their own.
const STRONG: &[&str] = &[
    "dale",
    "aprobado",
    "aprobada",
    "aprobar",
    "apruebo",
    "aprueba",
    "empeza",
    "empezar",
    "empecemos",
    "arranca",
    "arrancar",
    "arranquemos",
    "adelante",
    "confirmo",
    "confirmado",
    "confirmada",
    "approve",
    "approved",
    "lgtm",
    "start",
];

/// Words that may go next to a strong one without changing what it means.
const FILLER: &[&str] = &[
    "ok", "okay", "si", "listo", "lista", "de", "una", "ya", "el", "la", "plan", "todo", "bien",
    "perfecto", "va", "vamos", "por", "favor", "y", "yes", "go", "it", "the", "plan", "now",
    "gracias",
];

const MAX_WORDS: usize = 5;

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// A short message made only of approval words, with at least one strong one.
/// Anything that asks for a change ("dale pero sacá la última") is not approval.
pub fn is_plan_approval(text: &str) -> bool {
    let words = words(text);
    !words.is_empty()
        && words.len() <= MAX_WORDS
        && words
            .iter()
            .all(|word| STRONG.contains(&word.as_str()) || FILLER.contains(&word.as_str()))
        && words.iter().any(|word| STRONG.contains(&word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_approvals_count() {
        for text in [
            "dale",
            "Dale!",
            "aprobado",
            "empezá",
            "Empezá ya",
            "ok, dale",
            "sí, aprobado",
            "approve",
            "Aprobado, empezá",
            "dale, arrancá",
        ] {
            assert!(is_plan_approval(text), "{text}");
        }
    }

    #[test]
    fn a_change_is_not_an_approval() {
        for text in [
            "dale pero quitá la task de filtros",
            "no, no empieces todavía",
            "empezá por la API",
            "ok",
            "sí",
            "listo",
            "",
            "   ",
            "usá un modelo más fuerte en el Developer",
        ] {
            assert!(!is_plan_approval(text), "{text}");
        }
    }

    #[test]
    fn a_long_message_is_never_an_approval() {
        assert!(!is_plan_approval("dale dale dale dale dale dale"));
    }
}
