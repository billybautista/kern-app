//! JSON Schema and semantic validation for Setter briefs.

use agents::{extract_and_validate, validate_json_schema};
use protocol::Brief;
use serde_json::{Value, json};

/// Returns the JSON Schema enforced on Setter structured output.
pub fn brief_json_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "affectedRepos",
            "summary",
            "useCases",
            "acceptanceCriteria",
            "questions"
        ],
        "properties": {
            "affectedRepos": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["repo", "reason", "changes"],
                    "properties": {
                        "repo": { "type": "string", "minLength": 1 },
                        "reason": { "type": "string", "minLength": 1 },
                        "changes": {
                            "type": "array",
                            "minItems": 1,
                            "items": { "type": "string", "minLength": 1 }
                        }
                    }
                }
            },
            "summary": { "type": "string", "minLength": 1 },
            "useCases": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "description", "edgeCase"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "description": { "type": "string", "minLength": 1 },
                        "edgeCase": { "type": "boolean" }
                    }
                }
            },
            "acceptanceCriteria": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "statement", "verification"],
                    "properties": {
                        "id": { "type": "string", "pattern": "^AC-[0-9]+$" },
                        "statement": { "type": "string", "minLength": 1 },
                        "verification": {
                            "type": "string",
                            "enum": ["unit", "integration", "e2e", "playwright", "maestro", "manual"]
                        }
                    }
                }
            },
            "questions": {
                "type": "array",
                "maxItems": 2,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "question", "why"],
                    "properties": {
                        "id": { "type": "string", "minLength": 1 },
                        "question": { "type": "string", "minLength": 1 },
                        "why": { "type": "string", "minLength": 1 },
                        "options": {
                            "type": "array",
                            "items": { "type": "string", "minLength": 1 }
                        }
                    }
                }
            },
            "suggestedTemplate": {
                "type": ["string", "null"]
            }
        }
    })
}

/// Validates a Setter output (`structured_output` or raw assistant text) against
/// both [`brief_json_schema`] and semantic rules (correlative `AC-1..AC-n` IDs
/// and existing workspace repositories).
pub fn validate_brief_output(
    structured_output: Option<&Value>,
    final_text: &str,
    workspace_repo_names: &[String],
) -> Result<Brief, Vec<String>> {
    let schema = brief_json_schema();
    let value = match structured_output {
        Some(v) => {
            validate_json_schema(&schema, v)?;
            v.clone()
        }
        None => extract_and_validate(final_text, &schema)?,
    };

    let brief: Brief = serde_json::from_value(value)
        .map_err(|err| vec![format!("failed to decode brief JSON: {err}")])?;

    let mut semantic_errors = Vec::new();

    // Correlative acceptance criteria starting at AC-1.
    for (idx, ac) in brief.acceptance_criteria.iter().enumerate() {
        let expected = format!("AC-{}", idx + 1);
        if ac.id != expected {
            semantic_errors.push(format!(
                "$.acceptanceCriteria[{idx}].id: expected '{expected}', got '{}'",
                ac.id
            ));
        }
    }

    if brief.questions.len() > 2 {
        semantic_errors.push(format!(
            "$.questions: maximum 2 questions allowed, got {}",
            brief.questions.len()
        ));
    }

    if !workspace_repo_names.is_empty() {
        for (idx, affected) in brief.affected_repos.iter().enumerate() {
            if !workspace_repo_names.iter().any(|r| r == &affected.repo) {
                semantic_errors.push(format!(
                    "$.affectedRepos[{idx}].repo: repository '{}' does not exist in workspace",
                    affected.repo
                ));
            }
        }
    }

    if semantic_errors.is_empty() {
        Ok(brief)
    } else {
        Err(semantic_errors)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn brief_schema_validates_complete_and_rejects_incomplete_or_non_correlative_ac() {
        let valid = json!({
            "affectedRepos": [{"repo": "api", "reason": "needs route", "changes": ["add endpoint"]}],
            "summary": "Adds health endpoint.",
            "useCases": [{"title": "Check", "description": "Returns ok", "edgeCase": false}],
            "acceptanceCriteria": [
                {"id": "AC-1", "statement": "Returns 200", "verification": "integration"},
                {"id": "AC-2", "statement": "Logs cleanly", "verification": "unit"}
            ],
            "questions": []
        });
        assert!(validate_brief_output(Some(&valid), "", &["api".to_owned()]).is_ok());

        // Non-correlative AC (AC-2 instead of AC-1).
        let mut bad_ac = valid.clone();
        bad_ac["acceptanceCriteria"][0]["id"] = json!("AC-2");
        assert!(validate_brief_output(Some(&bad_ac), "", &["api".to_owned()]).is_err());

        // More than 2 questions rejected.
        let mut too_many_q = valid.clone();
        too_many_q["questions"] = json!([
            {"id": "q1", "question": "A?", "why": "a"},
            {"id": "q2", "question": "B?", "why": "b"},
            {"id": "q3", "question": "C?", "why": "c"}
        ]);
        assert!(validate_brief_output(Some(&too_many_q), "", &["api".to_owned()]).is_err());

        // Unknown workspace repo rejected.
        assert!(validate_brief_output(Some(&valid), "", &["web".to_owned()]).is_err());
    }
}
