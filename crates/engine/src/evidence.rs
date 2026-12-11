//! Reading the stored technical plan of a feature.

use serde_json::Value;

use crate::plan_schema::{TechnicalPlan, validate_plan_output};

/// The plan stored as JSON, or `None` when it no longer validates.
pub fn plan_from_json(raw: &str) -> Option<TechnicalPlan> {
    let value: Value = serde_json::from_str(raw).ok()?;
    validate_plan_output(&value).ok()
}
