//! The backlog of a session: what each task touches and what it waits for, and
//! the rules a backlog has to meet before anything runs from it.

use std::collections::HashMap;

use thiserror::Error;

/// The part of a repository a task changes. No paths means all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub repo: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkState {
    Pending,
    Done,
    /// Blocked, failed or cancelled: what depends on it cannot start.
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacklogEntry {
    pub key: String,
    pub depends_on: Vec<String>,
    pub zones: Vec<Zone>,
    /// Relative size, for the critical path.
    pub weight: u32,
    pub state: WorkState,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BacklogError {
    #[error("una task del backlog no tiene identificador")]
    EmptyKey,
    #[error("el identificador '{0}' está repetido")]
    DuplicateKey(String),
    #[error("la task '{task}' depende de '{dependency}', que no existe")]
    UnknownDependency { task: String, dependency: String },
    #[error("las dependencias forman un círculo: {}", .0.join(" → "))]
    Cycle(Vec<String>),
    #[error("la task '{0}' no dice qué repos y rutas toca")]
    EmptyZone(String),
}

/// Checks the backlog and returns the position of each key.
pub fn validate_backlog(entries: &[BacklogEntry]) -> Result<HashMap<&str, usize>, BacklogError> {
    let mut index = HashMap::new();
    for (position, entry) in entries.iter().enumerate() {
        if entry.key.trim().is_empty() {
            return Err(BacklogError::EmptyKey);
        }
        if index.insert(entry.key.as_str(), position).is_some() {
            return Err(BacklogError::DuplicateKey(entry.key.clone()));
        }
        if entry.zones.is_empty() || entry.zones.iter().any(|zone| zone.repo.trim().is_empty()) {
            return Err(BacklogError::EmptyZone(entry.key.clone()));
        }
    }
    for entry in entries {
        if let Some(missing) = entry
            .depends_on
            .iter()
            .find(|key| !index.contains_key(key.as_str()))
        {
            return Err(BacklogError::UnknownDependency {
                task: entry.key.clone(),
                dependency: missing.clone(),
            });
        }
    }
    let mut seen = vec![false; entries.len()];
    for start in 0..entries.len() {
        visit(entries, &index, start, &mut Vec::new(), &mut seen)?;
    }
    Ok(index)
}

fn visit(
    entries: &[BacklogEntry],
    index: &HashMap<&str, usize>,
    current: usize,
    path: &mut Vec<usize>,
    seen: &mut [bool],
) -> Result<(), BacklogError> {
    if let Some(from) = path.iter().position(|&step| step == current) {
        let mut cycle: Vec<String> = path[from..]
            .iter()
            .map(|&step| entries[step].key.clone())
            .collect();
        cycle.push(entries[current].key.clone());
        return Err(BacklogError::Cycle(cycle));
    }
    if seen[current] {
        return Ok(());
    }
    path.push(current);
    for dependency in &entries[current].depends_on {
        if let Some(&next) = index.get(dependency.as_str()) {
            visit(entries, index, next, path, seen)?;
        }
    }
    path.pop();
    seen[current] = true;
    Ok(())
}
