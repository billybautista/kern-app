//! Ports of the services of each feature, so that two features of one machine
//! never listen on the same one.
//!
//! A service keeps the port its plan or workspace declares while nobody else
//! holds it and the system has it free. Otherwise it gets one from a private
//! range, and the start command is rewritten to listen there. A lease lasts
//! while the feature runs: the same service always gets the same port, so the
//! ports asked from the work queue match the ones the services start on.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex, MutexGuard};

/// Ports handed out when the declared one is taken. Below the system's
/// ephemeral range, so outgoing connections do not collide with them.
const RANGE_START: u16 = 20_000;
const RANGE_END: u16 = 29_999;

#[derive(Default)]
struct Leases {
    /// Per feature: service id to the port it got.
    by_feature: BTreeMap<String, BTreeMap<String, u16>>,
}

impl Leases {
    fn held(&self) -> BTreeSet<u16> {
        self.by_feature
            .values()
            .flat_map(|services| services.values().copied())
            .collect()
    }
}

#[derive(Clone, Default)]
pub struct PortLeases {
    state: Arc<Mutex<Leases>>,
}

impl std::fmt::Debug for PortLeases {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PortLeases")
    }
}

fn is_free(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

impl PortLeases {
    fn lock(&self) -> MutexGuard<'_, Leases> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The port the service of `feature_id` listens on. `declared` when it can,
    /// another one when a feature holds it or the system uses it.
    pub(crate) fn lease(&self, feature_id: &str, service_id: &str, declared: u16) -> u16 {
        self.lease_with(feature_id, service_id, declared, is_free)
    }

    fn lease_with(
        &self,
        feature_id: &str,
        service_id: &str,
        declared: u16,
        free: impl Fn(u16) -> bool,
    ) -> u16 {
        let mut state = self.lock();
        if let Some(port) = state
            .by_feature
            .get(feature_id)
            .and_then(|services| services.get(service_id))
        {
            return *port;
        }
        let held = state.held();
        let port = std::iter::once(declared)
            .chain(RANGE_START..=RANGE_END)
            .find(|port| !held.contains(port) && free(*port))
            // A full range is not a reason to fail here: the services check
            // their ports before they start and say what is wrong.
            .unwrap_or(declared);
        state
            .by_feature
            .entry(feature_id.to_owned())
            .or_default()
            .insert(service_id.to_owned(), port);
        port
    }

    /// The feature stopped: its ports are free for the others.
    pub(crate) fn release(&self, feature_id: &str) {
        self.lock().by_feature.remove(feature_id);
    }
}

/// Moves `command` from the `declared` port to `assigned`: `{port}` placeholders
/// and the usual ways to name a port (`--port 3000`, `--port=3000`, `-p 3000`,
/// `PORT=3000`). A command that hides the port anywhere else stays as it is,
/// and the health check of the service says it did not answer.
pub(crate) fn move_command_port(command: &str, declared: u16, assigned: u16) -> String {
    let command = command.replace("{port}", &assigned.to_string());
    if declared == assigned {
        return command;
    }
    let declared = declared.to_string();
    let assigned = assigned.to_string();
    let mut moved = command;
    for prefix in ["--port=", "--port ", "-p ", "-p=", "PORT="] {
        moved = replace_flag_value(&moved, prefix, &declared, &assigned);
    }
    moved
}

/// Replaces `<prefix><declared>` with `<prefix><assigned>` where the prefix
/// starts a word and the number ends one.
fn replace_flag_value(text: &str, prefix: &str, declared: &str, assigned: &str) -> String {
    let needle = format!("{prefix}{declared}");
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, _) in text.match_indices(&needle) {
        let end = start + needle.len();
        let starts_word = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&' | '('));
        let ends_number = text[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_digit());
        if starts_word && ends_number {
            out.push_str(&text[last..start]);
            out.push_str(prefix);
            out.push_str(assigned);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_declared_port_goes_to_the_first_feature_and_another_to_the_second() {
        let leases = PortLeases::default();
        let free = |_| true;
        assert_eq!(leases.lease_with("a", "web", 3000, free), 3000);
        assert_eq!(leases.lease_with("b", "web", 3000, free), RANGE_START);
        assert_eq!(leases.lease_with("c", "web", 3000, free), RANGE_START + 1);
    }

    #[test]
    fn a_service_keeps_its_port_until_the_feature_releases_it() {
        let leases = PortLeases::default();
        let free = |_| true;
        leases.lease_with("a", "web", 3000, free);
        assert_eq!(leases.lease_with("b", "web", 3000, free), RANGE_START);
        assert_eq!(leases.lease_with("b", "web", 3000, free), RANGE_START);
        leases.release("a");
        assert_eq!(leases.lease_with("c", "web", 3000, free), 3000);
    }

    #[test]
    fn a_port_the_system_uses_is_not_handed_out() {
        let leases = PortLeases::default();
        let busy = |port: u16| port != 3000 && port != RANGE_START;
        assert_eq!(leases.lease_with("a", "web", 3000, busy), RANGE_START + 1);
    }

    #[test]
    fn the_command_moves_to_the_assigned_port() {
        let moved = |command: &str| move_command_port(command, 3000, 20000);
        assert_eq!(moved("pnpm dev --port 3000"), "pnpm dev --port 20000");
        assert_eq!(moved("vite --port=3000 --host"), "vite --port=20000 --host");
        assert_eq!(moved("http-server -p 3000"), "http-server -p 20000");
        assert_eq!(
            moved("PORT=3000 node server.js"),
            "PORT=20000 node server.js"
        );
        assert_eq!(moved("serve -l {port}"), "serve -l 20000");
        assert_eq!(moved("next dev --port 30001"), "next dev --port 30001");
        assert_eq!(moved("run --report 3000"), "run --report 3000");
    }
}
