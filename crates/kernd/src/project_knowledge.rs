//! What a session reads from its project (context, memories, shared notes) and
//! the memories an agent proposes in its reply.

use store::{MemoryStatus, Store};

/// The instruction every provider gets to propose a memory the same way.
pub const MEMORY_INSTRUCTIONS: &str = include_str!("../../../prompts/memory.md");

/// Keeps the prompt small however much the project wrote.
const NOTES_BUDGET: usize = 6_000;

const MARKER_START: &str = "[[kern:remember:";
const MARKER_END: &str = "]]";
const MAX_PER_REPLY: usize = 2;

/// Text for the instructions of a session. Empty when the project has nothing.
pub async fn knowledge_prompt(store: &Store, project_id: &str) -> String {
    let context = store.project_context(project_id).await.unwrap_or_default();
    let memories = store
        .list_project_memories(project_id)
        .await
        .unwrap_or_default();
    let notes = store
        .list_project_notes(project_id)
        .await
        .unwrap_or_default();
    let mut text = String::new();
    if !context.is_empty() {
        text.push_str(&format!("\n\nContext of the project:\n{context}"));
    }
    let accepted: Vec<_> = memories
        .iter()
        .filter(|memory| memory.status == MemoryStatus::Accepted)
        .collect();
    if !accepted.is_empty() {
        text.push_str("\n\nWhat the project remembers:");
        for memory in accepted {
            text.push_str(&format!("\n- {}", memory.text));
        }
    }
    let mut left = NOTES_BUDGET;
    for note in notes.iter().filter(|note| note.shared) {
        if left == 0 {
            break;
        }
        let body: String = note.body.chars().take(left).collect();
        left -= body.chars().count();
        text.push_str(&format!("\n\nNote \"{}\":\n{body}", note.title));
    }
    text
}

/// The memories a reply proposes: lines that are exactly a marker, at most two.
pub fn memory_proposals(reply: &str) -> Vec<String> {
    reply
        .lines()
        .filter_map(|line| {
            let inner = line
                .trim()
                .strip_prefix(MARKER_START)?
                .strip_suffix(MARKER_END)?
                .trim();
            (!inner.is_empty()).then(|| inner.to_owned())
        })
        .take(MAX_PER_REPLY)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_marker_alone_on_a_line() {
        assert_eq!(
            memory_proposals("Listo.\n[[kern:remember: Usa pnpm, no npm]]\n"),
            vec!["Usa pnpm, no npm".to_owned()]
        );
    }

    #[test]
    fn ignores_embedded_empty_and_extra_markers() {
        assert!(memory_proposals("mirá [[kern:remember: algo]] acá").is_empty());
        assert!(memory_proposals("[[kern:remember:   ]]").is_empty());
        let three = "[[kern:remember: a]]\n[[kern:remember: b]]\n[[kern:remember: c]]";
        assert_eq!(memory_proposals(three).len(), 2);
    }
}
