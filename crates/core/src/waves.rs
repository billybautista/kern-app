//! Which tasks of a backlog can run at the same time, and which chain of them
//! decides how long the whole thing takes.

use crate::backlog::{BacklogEntry, BacklogError, WorkState, Zone, validate_backlog};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WavePlan {
    /// What is left, in the order it can run. The tasks of a wave run together.
    pub waves: Vec<Vec<String>>,
    /// The heaviest chain of pending tasks.
    pub critical_path: Vec<String>,
    /// Blocked tasks and everything that waits for them.
    pub held: Vec<String>,
}

pub fn plan_waves(entries: &[BacklogEntry]) -> Result<WavePlan, BacklogError> {
    let index = validate_backlog(entries)?;
    let dependencies: Vec<Vec<usize>> = entries
        .iter()
        .map(|entry| {
            entry
                .depends_on
                .iter()
                .filter_map(|key| index.get(key.as_str()).copied())
                .collect()
        })
        .collect();

    let mut held = vec![false; entries.len()];
    loop {
        let mut changed = false;
        for position in 0..entries.len() {
            let blocked = entries[position].state == WorkState::Blocked
                || (entries[position].state == WorkState::Pending
                    && dependencies[position].iter().any(|&other| held[other]));
            if blocked && !held[position] {
                held[position] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut finished: Vec<bool> = entries
        .iter()
        .map(|entry| entry.state == WorkState::Done)
        .collect();
    let mut order = Vec::new();
    let mut waves = Vec::new();
    loop {
        let mut wave: Vec<usize> = Vec::new();
        for position in 0..entries.len() {
            let ready = !finished[position]
                && !held[position]
                && dependencies[position].iter().all(|&other| finished[other]);
            if ready
                && !wave
                    .iter()
                    .any(|&other| overlap(&entries[position].zones, &entries[other].zones))
            {
                wave.push(position);
            }
        }
        if wave.is_empty() {
            break;
        }
        for &position in &wave {
            finished[position] = true;
        }
        order.extend_from_slice(&wave);
        waves.push(
            wave.iter()
                .map(|&position| entries[position].key.clone())
                .collect(),
        );
    }

    // `order` is topological, so every dependency is measured before its dependents.
    let mut length = vec![0u64; entries.len()];
    let mut previous: Vec<Option<usize>> = vec![None; entries.len()];
    for &position in &order {
        let mut best: Option<usize> = None;
        for &other in &dependencies[position] {
            if length[other] > best.map_or(0, |chosen| length[chosen]) {
                best = Some(other);
            }
        }
        previous[position] = best;
        length[position] =
            u64::from(entries[position].weight.max(1)) + best.map_or(0, |other| length[other]);
    }
    let mut end: Option<usize> = None;
    for &position in &order {
        if length[position] > end.map_or(0, |chosen| length[chosen]) {
            end = Some(position);
        }
    }
    let mut critical_path = Vec::new();
    while let Some(position) = end {
        critical_path.push(entries[position].key.clone());
        end = previous[position];
    }
    critical_path.reverse();

    Ok(WavePlan {
        waves,
        critical_path,
        held: entries
            .iter()
            .enumerate()
            .filter(|(position, _)| held[*position])
            .map(|(_, entry)| entry.key.clone())
            .collect(),
    })
}

pub(crate) fn overlap(left: &[Zone], right: &[Zone]) -> bool {
    left.iter().any(|a| {
        right.iter().any(|b| {
            a.repo == b.repo
                && (a.paths.is_empty()
                    || b.paths.is_empty()
                    || a.paths.iter().any(|x| {
                        let x = segments(x);
                        b.paths.iter().any(|y| {
                            let y = segments(y);
                            x.iter().zip(&y).all(|(m, n)| m == n)
                        })
                    }))
        })
    })
}

/// Whether `file` is `zone` or is inside it.
pub(crate) fn path_within(file: &str, zone: &str) -> bool {
    let file = segments(file);
    let zone = segments(zone);
    zone.len() <= file.len() && zone.iter().zip(&file).all(|(a, b)| a == b)
}

/// A path as folders, cut at the first wildcard: when in doubt two zones overlap.
fn segments(path: &str) -> Vec<&str> {
    path.trim()
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .take_while(|part| !part.contains('*'))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn task(key: &str, depends_on: &[&str], paths: &[&str]) -> BacklogEntry {
        BacklogEntry {
            key: key.to_owned(),
            depends_on: depends_on.iter().map(|k| (*k).to_owned()).collect(),
            zones: vec![Zone {
                repo: "app".to_owned(),
                paths: paths.iter().map(|p| (*p).to_owned()).collect(),
            }],
            weight: 1,
            state: WorkState::Pending,
        }
    }

    #[test]
    fn waves_follow_dependencies_and_the_critical_path_is_the_heaviest_chain() {
        let mut api = task("api", &[], &["api/"]);
        api.weight = 3;
        let entries = [
            task("web", &[], &["web"]),
            api,
            task("docs", &["web"], &["docs"]),
            task("e2e", &["api", "docs"], &["e2e"]),
        ];
        let plan = plan_waves(&entries).unwrap();
        assert_eq!(plan.waves, [vec!["web", "api"], vec!["docs"], vec!["e2e"]]);
        assert_eq!(plan.critical_path, ["api", "e2e"]);
    }

    #[test]
    fn zones_that_overlap_never_share_a_wave() {
        for (one, other) in [
            (&["src/api"][..], &["src/api/users.rs"][..]),
            (&[][..], &["web"][..]),
            (&["src/**"][..], &["src/x"][..]),
        ] {
            let plan = plan_waves(&[task("a", &[], one), task("b", &[], other)]).unwrap();
            assert_eq!(plan.waves.len(), 2, "{one:?} {other:?}");
        }
        let apart = plan_waves(&[task("a", &[], &["src/api"]), task("b", &[], &["src/apix"])]);
        assert_eq!(apart.unwrap().waves.len(), 1);
    }

    #[test]
    fn done_tasks_free_their_dependents_and_blocked_ones_hold_them() {
        let mut done = task("a", &[], &["a"]);
        done.state = WorkState::Done;
        let mut blocked = task("b", &[], &["b"]);
        blocked.state = WorkState::Blocked;
        let entries = [
            done,
            blocked,
            task("c", &["a"], &["c"]),
            task("d", &["b"], &["d"]),
            task("e", &["d"], &["e"]),
        ];
        let plan = plan_waves(&entries).unwrap();
        assert_eq!(plan.waves, [vec!["c"]]);
        assert_eq!(plan.held, ["b", "d", "e"]);
    }

    #[test]
    fn a_broken_graph_says_what_is_wrong() {
        let cycle = plan_waves(&[task("a", &["b"], &[]), task("b", &["a"], &[])]);
        assert_eq!(
            cycle,
            Err(BacklogError::Cycle(
                ["a", "b", "a"].map(str::to_owned).to_vec()
            ))
        );
        let missing = plan_waves(&[task("a", &["x"], &[])]).unwrap_err();
        assert!(missing.to_string().contains('x'));
        let twice = plan_waves(&[task("a", &[], &[]), task("a", &[], &[])]);
        assert_eq!(twice, Err(BacklogError::DuplicateKey("a".to_owned())));
        let mut nowhere = task("a", &[], &[]);
        nowhere.zones.clear();
        assert_eq!(
            plan_waves(&[nowhere]),
            Err(BacklogError::EmptyZone("a".to_owned()))
        );
    }
}
