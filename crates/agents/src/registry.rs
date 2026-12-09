//! TTL-cached registry of [`AgentProvider`]s for passive status queries and
//! change detection.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::future::join_all;
use kern_core::{Clock, format_rfc3339_ms};
use tokio::sync::Mutex;

use crate::antigravity::AntigravityProvider;
use crate::claude::ClaudeProvider;
use crate::codex::CodexProvider;
use crate::contract::{
    AgentProvider, AuthState, ProviderCapabilities, ProviderModel, ProviderStatus,
    ProviderStatusNote,
};
use crate::cursor::CursorProvider;

/// Default TTL for cached provider status snapshots.
pub const DEFAULT_PROVIDER_CACHE_TTL: Duration = Duration::from_secs(60);

/// Wall-clock implementation of [`kern_core::Clock`] backed by [`SystemTime`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        i64::try_from(elapsed.as_millis()).unwrap_or(0)
    }
}

/// Snapshot of a single registered provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEntry {
    pub id: String,
    pub name: String,
    pub status: ProviderStatus,
    pub capabilities: ProviderCapabilities,
    pub models: Vec<ProviderModel>,
    pub checked_at: String,
}

/// Result of [`ProviderRegistry::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderListSnapshot {
    pub providers: Vec<ProviderEntry>,
    pub cached: bool,
    pub checked_at: String,
    pub expires_at: String,
}

/// Result of [`ProviderRegistry::refresh`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRefreshSnapshot {
    pub providers: Vec<ProviderEntry>,
    pub changed: bool,
    pub checked_at: String,
    pub expires_at: String,
}

struct CachedSnapshot {
    entries: Vec<ProviderEntry>,
    checked_at: String,
    expires_at: String,
    expires_at_ms: i64,
}

struct ProviderRegistryInner {
    providers: Vec<Arc<dyn AgentProvider>>,
    clock: Arc<dyn Clock>,
    ttl: Duration,
    cache: Mutex<Option<CachedSnapshot>>,
}

/// Thread-safe registry holding configured [`AgentProvider`] instances and
/// caching their passive status checks up to `ttl`.
#[derive(Clone)]
pub struct ProviderRegistry {
    inner: Arc<ProviderRegistryInner>,
}

impl fmt::Debug for ProviderRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<&str> = self.inner.providers.iter().map(|p| p.id()).collect();
        f.debug_struct("ProviderRegistry")
            .field("providers", &ids)
            .field("ttl", &self.inner.ttl)
            .finish()
    }
}

impl ProviderRegistry {
    /// Creates a registry using [`SystemClock`] and [`DEFAULT_PROVIDER_CACHE_TTL`].
    pub fn new(providers: Vec<Arc<dyn AgentProvider>>) -> Self {
        Self::with_clock_and_ttl(providers, Arc::new(SystemClock), DEFAULT_PROVIDER_CACHE_TTL)
    }

    /// Creates a registry pre-populated with Kern's built-in CLI providers
    /// (`claude`, `codex`, `cursor`, `antigravity`).
    pub fn default_providers() -> Self {
        Self::new(vec![
            Arc::new(ClaudeProvider::new()),
            Arc::new(CodexProvider::new()),
            Arc::new(CursorProvider::new()),
            Arc::new(AntigravityProvider::new()),
        ])
    }

    /// Creates a registry with an explicit [`Clock`] and cache TTL (for deterministic tests).
    pub fn with_clock_and_ttl(
        providers: Vec<Arc<dyn AgentProvider>>,
        clock: Arc<dyn Clock>,
        ttl: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(ProviderRegistryInner {
                providers,
                clock,
                ttl,
                cache: Mutex::new(None),
            }),
        }
    }

    /// Looks up a registered provider by its stable identifier.
    pub fn get(&self, id: &str) -> Option<Arc<dyn AgentProvider>> {
        self.inner.providers.iter().find(|p| p.id() == id).cloned()
    }

    /// Returns the identifiers of all registered providers without probing their CLIs.
    pub fn provider_ids(&self) -> Vec<String> {
        self.inner
            .providers
            .iter()
            .map(|p| p.id().to_owned())
            .collect()
    }

    /// The last snapshot, however old, without running any check.
    pub async fn last_known(&self) -> Option<ProviderListSnapshot> {
        let guard = self.inner.cache.lock().await;
        guard.as_ref().map(|cached| ProviderListSnapshot {
            providers: cached.entries.clone(),
            cached: true,
            checked_at: cached.checked_at.clone(),
            expires_at: cached.expires_at.clone(),
        })
    }

    /// Returns cached provider states when within TTL, or runs passive checks
    /// across every registered provider and refreshes the cache.
    pub async fn list(&self) -> ProviderListSnapshot {
        let mut guard = self.inner.cache.lock().await;
        let now_ms = self.inner.clock.now_ms();
        if let Some(cached) = guard.as_ref()
            && now_ms < cached.expires_at_ms
        {
            return ProviderListSnapshot {
                providers: cached.entries.clone(),
                cached: true,
                checked_at: cached.checked_at.clone(),
                expires_at: cached.expires_at.clone(),
            };
        }

        let snapshot = self.probe_all().await;
        let result = ProviderListSnapshot {
            providers: snapshot.entries.clone(),
            cached: false,
            checked_at: snapshot.checked_at.clone(),
            expires_at: snapshot.expires_at.clone(),
        };
        *guard = Some(snapshot);
        result
    }

    /// Forces fresh passive checks across all providers and reports whether
    /// any externally visible provider state changed since the previous snapshot.
    pub async fn refresh(&self) -> ProviderRefreshSnapshot {
        let mut guard = self.inner.cache.lock().await;
        let fresh = self.probe_all().await;
        let changed = match guard.as_ref() {
            Some(prev) => !entries_equivalent(&prev.entries, &fresh.entries),
            None => false,
        };
        let result = ProviderRefreshSnapshot {
            providers: fresh.entries.clone(),
            changed,
            checked_at: fresh.checked_at.clone(),
            expires_at: fresh.expires_at.clone(),
        };
        *guard = Some(fresh);
        result
    }

    async fn probe_all(&self) -> CachedSnapshot {
        let checked_ms = self.inner.clock.now_ms();
        let checked_at = format_ms(checked_ms);
        let ttl_ms = i64::try_from(self.inner.ttl.as_millis()).unwrap_or(i64::MAX);
        let expires_at_ms = checked_ms.saturating_add(ttl_ms);
        let expires_at = format_ms(expires_at_ms);

        let futures = self.inner.providers.iter().map(|provider| {
            let provider = Arc::clone(provider);
            let checked_at = checked_at.clone();
            async move {
                let status = match provider.status().await {
                    Ok(status) => status,
                    Err(_) => ProviderStatus {
                        installed: false,
                        version: None,
                        authenticated: AuthState::Unknown,
                        binary_path: None,
                        status_note: Some(ProviderStatusNote::AuthCheckFailed),
                    },
                };
                if status.installed && status.authenticated != AuthState::Unauthenticated {
                    provider.refresh_models().await;
                }
                ProviderEntry {
                    id: provider.id().to_owned(),
                    name: provider.display_name().to_owned(),
                    status,
                    capabilities: provider.capabilities(),
                    models: provider.models(),
                    checked_at,
                }
            }
        });

        let entries = join_all(futures).await;

        CachedSnapshot {
            entries,
            checked_at,
            expires_at,
            expires_at_ms,
        }
    }
}

fn format_ms(epoch_ms: i64) -> String {
    format_rfc3339_ms(epoch_ms).unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_owned())
}

fn entries_equivalent(a: &[ProviderEntry], b: &[ProviderEntry]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(left, right)| {
        left.id == right.id
            && left.name == right.name
            && left.status.installed == right.status.installed
            && left.status.version == right.status.version
            && left.status.authenticated == right.status.authenticated
            && left.status.status_note == right.status.status_note
            && left.capabilities == right.capabilities
            && left.models == right.models
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::FakeClock;

    use super::*;
    use crate::fake::FakeProvider;

    fn status_ok(version: &str) -> ProviderStatus {
        ProviderStatus {
            installed: true,
            version: Some(version.to_owned()),
            authenticated: AuthState::Authenticated,
            binary_path: None,
            status_note: None,
        }
    }

    fn status_not_installed() -> ProviderStatus {
        ProviderStatus {
            installed: false,
            version: None,
            authenticated: AuthState::Unknown,
            binary_path: None,
            status_note: Some(ProviderStatusNote::BinaryNotFound),
        }
    }

    fn status_unauthenticated(version: &str) -> ProviderStatus {
        ProviderStatus {
            installed: true,
            version: Some(version.to_owned()),
            authenticated: AuthState::Unauthenticated,
            binary_path: None,
            status_note: None,
        }
    }

    #[tokio::test]
    async fn registry_caches_until_ttl_expires_and_refresh_detects_state_changes() {
        let clock = Arc::new(FakeClock::new(1_796_229_480_000));
        let p_ready = Arc::new(
            FakeProvider::from_jsonl_str("")
                .with_id("claude")
                .with_display_name("Claude Code")
                .with_status(status_ok("1.2.3")),
        );
        let p_missing = Arc::new(
            FakeProvider::from_jsonl_str("")
                .with_id("codex")
                .with_display_name("Codex")
                .with_status(status_not_installed()),
        );
        let p_logged_out = Arc::new(
            FakeProvider::from_jsonl_str("")
                .with_id("cursor")
                .with_display_name("Cursor")
                .with_status(status_unauthenticated("0.99.0")),
        );

        let registry = ProviderRegistry::with_clock_and_ttl(
            vec![
                Arc::clone(&p_ready) as Arc<dyn AgentProvider>,
                Arc::clone(&p_missing) as Arc<dyn AgentProvider>,
                Arc::clone(&p_logged_out) as Arc<dyn AgentProvider>,
            ],
            clock.clone(),
            Duration::from_secs(60),
        );

        // Initial list probes all three providers once.
        let first = registry.list().await;
        assert!(!first.cached);
        assert_eq!(first.providers.len(), 3);
        assert_eq!(first.providers[0].id, "claude");
        assert!(first.providers[0].status.installed);
        assert_eq!(
            first.providers[0].status.authenticated,
            AuthState::Authenticated
        );
        assert_eq!(first.providers[1].id, "codex");
        assert!(!first.providers[1].status.installed);
        assert_eq!(
            first.providers[1].status.status_note,
            Some(ProviderStatusNote::BinaryNotFound)
        );
        assert_eq!(first.providers[2].id, "cursor");
        assert!(first.providers[2].status.installed);
        assert_eq!(
            first.providers[2].status.authenticated,
            AuthState::Unauthenticated
        );
        assert_eq!(p_ready.status_call_count(), 1);
        assert_eq!(p_missing.status_call_count(), 1);
        assert_eq!(p_logged_out.status_call_count(), 1);

        // Second list within TTL returns cached without invoking status().
        clock.advance_secs(30);
        let second = registry.list().await;
        assert!(second.cached);
        assert_eq!(second.checked_at, first.checked_at);
        assert_eq!(second.expires_at, first.expires_at);
        assert_eq!(p_ready.status_call_count(), 1);

        // Advancing past TTL triggers fresh probe and updates checked_at/expires_at.
        clock.advance_secs(31);
        let third = registry.list().await;
        assert!(!third.cached);
        assert_ne!(third.checked_at, first.checked_at);
        assert_ne!(third.expires_at, first.expires_at);
        assert_eq!(p_ready.status_call_count(), 2);

        // Refresh without changes returns changed=false.
        clock.advance_secs(5);
        let unchanged = registry.refresh().await;
        assert!(!unchanged.changed);
        assert_eq!(p_ready.status_call_count(), 3);

        // Mutate provider status from unauthenticated -> authenticated; refresh returns changed=true.
        p_logged_out.set_status(status_ok("0.99.0"));
        clock.advance_secs(5);
        let changed = registry.refresh().await;
        assert!(changed.changed);
        assert_eq!(
            changed.providers[2].status.authenticated,
            AuthState::Authenticated
        );
        assert_eq!(p_logged_out.status_call_count(), 4);

        // Refresh again without further change returns changed=false.
        let stable = registry.refresh().await;
        assert!(!stable.changed);
    }
}
