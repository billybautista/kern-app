//! Kern daemon library: config, WebSocket server, JSON-RPC handling, heartbeat,
//! startup recovery and in-memory secret redaction.
//! The `kernd` binary is a thin wrapper around [`run_with_runtime`].

pub mod activity;
pub mod auth;
pub mod chat;
pub(crate) mod chat_delivery;
pub mod chat_intake;
pub(crate) mod chat_repo_state;
pub mod chat_rpc;
mod chat_session_state;
pub mod cli;
pub mod config;
pub mod coordinator_notices;
pub mod debug_agent;
pub mod diagnostics_rpc;
pub mod energy;
pub mod error;
pub mod events;
pub mod feature_rpc;
pub mod idle;
pub mod instance;
pub mod logging;
pub mod login_path;
pub mod project_knowledge;
pub mod project_knowledge_rpc;
pub mod project_rpc;
pub mod repo_git_rpc;
pub mod repo_view_rpc;
pub mod rpc;
pub mod secrets;
pub mod server;
pub mod settings_rpc;
pub mod shutdown;
pub mod team_rpc;
pub mod terminal;
pub mod terminal_rpc;
pub mod workflow_rpc;
pub mod workspace_detect;
pub mod worktrees_rpc;

use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub use config::Config;
pub use error::KerndError;
pub use events::EventBus;
pub use secrets::SecretRegistry;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Interval between active-clock heartbeats persisted to SQLite.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

/// Directory of the data dir where launched process groups are recorded.
pub const PROCESS_LEDGER_DIR: &str = "process-groups";

/// How long sockets get to close after a shutdown signal before we give up.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Serialize)]
struct Ready {
    ready: bool,
    port: u16,
    version: &'static str,
}

fn now_epoch_ms() -> i64 {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    i64::try_from(nanos.div_euclid(1_000_000)).unwrap_or(0)
}

/// Recovers any orphaned open `active` intervals left behind by a prior crash
/// or abrupt shutdown, closing each at its last heartbeat and opening `interrupted`.
pub async fn recover_on_startup(
    store: &store::Store,
) -> Result<Vec<store::OrphanRecoveryRecord>, KerndError> {
    let recovered = store
        .recover_orphaned_active_intervals(now_epoch_ms())
        .await?;
    if !recovered.is_empty() {
        tracing::info!(
            count = recovered.len(),
            "recovered orphaned active intervals on startup"
        );
    }
    Ok(recovered)
}

/// Spawns the periodic heartbeat task that touches `last_heartbeat_at` on all
/// open `active` intervals every `interval`, stopping cleanly when `shutdown_rx` fires.
pub fn spawn_heartbeat_task(
    store: store::Store,
    interval: Duration,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        // Consume the immediate first tick so heartbeats fire every `interval`.
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if let Err(err) = store.touch_active_heartbeats(now_epoch_ms()).await {
                        tracing::warn!(error = %err, "failed to update active heartbeats");
                    }
                }
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    })
}

const WORKTREE_SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(30 * 60);

fn spawn_worktree_sweeps(engine: engine::EngineHandle, store: store::Store) {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(WORKTREE_SWEEP_EVERY);
        loop {
            ticks.tick().await;
            let workspaces = match store.list_workspaces().await {
                Ok(workspaces) => workspaces,
                Err(err) => {
                    tracing::warn!(error = %err, "could not list workspaces to sweep");
                    continue;
                }
            };
            for workspace in workspaces {
                if let Err(err) = engine.cleanup_worktrees(&workspace.id).await {
                    tracing::warn!(error = %err, "worktree sweep failed");
                }
            }
        }
    });
}

const PULL_REQUEST_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// A task delivered on its own is done when the user merges its pull request.
fn spawn_pull_request_checks(engine: engine::EngineHandle) {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(PULL_REQUEST_CHECK_EVERY);
        loop {
            ticks.tick().await;
            if let Err(err) = engine.check_pull_requests().await {
                tracing::warn!(error = %err, "pull request check failed");
            }
        }
    });
}

/// Open the SQLite store, recover orphaned intervals, bind on loopback, announce
/// `ready` on stdout and serve until SIGTERM/SIGINT.
pub async fn run(config: Config) -> Result<(), KerndError> {
    run_with_runtime(config, SecretRegistry::new(), EventBus::new()).await
}

/// Same as [`run`], reusing a shared [`SecretRegistry`] and [`EventBus`] wired
/// into logging before startup.
pub async fn run_with_runtime(
    config: Config,
    secrets: SecretRegistry,
    events: EventBus,
) -> Result<(), KerndError> {
    std::fs::create_dir_all(&config.data_dir)?;
    secrets.register_secret(config.token.as_str());

    let store = store::Store::open(&config.db_path()).await?;

    // Every process group the supervisor launches is recorded, so a later `kernd`
    // can stop the ones this one leaves alive if it is killed.
    let process_ledger = match agents::ProcessLedger::open(config.data_dir.join(PROCESS_LEDGER_DIR))
    {
        Ok(ledger) => {
            ledger.clone().install_global();
            Some(ledger)
        }
        Err(err) => {
            tracing::warn!(error = %err, "process ledger unavailable; orphaned agents will not be stopped");
            None
        }
    };

    // Load `.env` files from registered workspaces strictly into memory.
    let loaded_env_files = secrets.load_workspace_env_files(&store).await?;
    if loaded_env_files > 0 {
        tracing::debug!(
            loaded_env_files,
            "loaded workspace env files into in-memory redactor"
        );
    }

    // Recover any orphaned open `active` intervals before accepting traffic.
    recover_on_startup(&store).await?;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))
        .await
        .map_err(|source| KerndError::Bind {
            port: config.port,
            source,
        })?;
    let port = listener.local_addr()?.port();
    tracing::info!(
        port,
        data_dir = %config.data_dir.display(),
        version = VERSION,
        "kernd listening"
    );
    let signals = shutdown::ShutdownSignals::install()?;
    let _endpoint = instance::EndpointGuard::publish(
        &config.data_dir,
        &protocol::EndpointFile {
            port,
            token: config.token.as_str().to_owned(),
            pid: std::process::id(),
            version: VERSION.to_owned(),
        },
    )?;
    announce_ready(port)?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let heartbeat_handle =
        spawn_heartbeat_task(store.clone(), HEARTBEAT_INTERVAL, shutdown_rx.clone());

    // Absolute but not canonicalized, so it matches the `--data-dir` given
    // (on macOS `/var` is a symlink to `/private/var`).
    let data_dir = std::path::absolute(&config.data_dir)?;
    let logs_dir = std::path::absolute(config.logs_dir())?;
    let git_config = git::GitConfig::new(&config.worktrees_dir)
        .with_gh_bin(&config.gh_path)
        .with_redactor(secrets.redactor());
    let rpc = Arc::new(rpc::RpcContext::with_process_ledger(
        rpc::ServerInfo { data_dir, logs_dir },
        store.clone(),
        events,
        secrets,
        agents::ProviderRegistry::default_providers(),
        git_config,
        process_ledger,
    ));

    // Recover any chats left in `running` and resume non-terminal features from checkpoints.
    let recovered_chats = rpc.chats.recover_on_startup().await?;
    if !recovered_chats.is_empty() {
        tracing::info!(
            count = recovered_chats.len(),
            "recovered running chats back to idle on startup"
        );
    }
    // A pull request is merged outside Kern, so finished worktrees are looked at again.
    spawn_worktree_sweeps(rpc.engine.clone(), rpc.store.clone());
    spawn_pull_request_checks(rpc.engine.clone());
    if let Err(err) = rpc.engine.load_saved_queue_limits().await {
        tracing::warn!(error = %err, "could not read the saved queue limits");
    }
    match rpc.engine.resume_all_on_startup().await {
        Ok(resumed) if !resumed.is_empty() => {
            tracing::info!(
                count = resumed.len(),
                "resumed active features from checkpoints on startup"
            );
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "failed to resume features on startup");
        }
    }
    // After the resume, so a task that was running is not started again.
    rpc.engine.start_scheduler();

    let rpc_for_shutdown = Arc::clone(&rpc);
    let idle_timeout = config.idle_timeout;
    let idle = {
        let rpc = Arc::clone(&rpc);
        async move {
            match idle_timeout {
                Some(timeout) => idle::wait_until_idle(rpc, timeout).await,
                None => std::future::pending::<()>().await,
            }
        }
    };
    let state = server::AppState {
        token: Arc::new(config.token),
        shutdown_rx,
        rpc,
    };

    let (signal_tx, signal_rx) = tokio::sync::oneshot::channel::<()>();
    let shutdown = async move {
        let _ = signal_rx.await;
    };
    let mut serving = tokio::spawn(server::serve(listener, state, shutdown));

    tokio::select! {
        () = signals.wait() => {}
        () = idle => {
            tracing::info!("no clients and no running work: exiting");
        }
        served = &mut serving => {
            let _ = shutdown_tx.send(true);
            let _ = heartbeat_handle.await;
            rpc_for_shutdown.shutdown_children().await;
            store.close().await;
            return served.map_err(|err| std::io::Error::other(err.to_string()))?;
        }
    }

    // Close open sockets and stop heartbeat first, then stop accepting.
    let _ = shutdown_tx.send(true);
    let _ = signal_tx.send(());
    let serve_result = match tokio::time::timeout(SHUTDOWN_GRACE, serving).await {
        Ok(joined) => joined.map_err(|err| std::io::Error::other(err.to_string()))?,
        Err(_) => {
            tracing::warn!("shutdown grace period expired, exiting");
            Ok(())
        }
    };
    let _ = tokio::time::timeout(SHUTDOWN_GRACE, heartbeat_handle).await;
    rpc_for_shutdown.shutdown_children().await;
    store.close().await;
    serve_result
}

fn announce_ready(port: u16) -> Result<(), KerndError> {
    let line = serde_json::to_string(&Ready {
        ready: true,
        port,
        version: VERSION,
    })
    .map_err(|err| std::io::Error::other(err.to_string()))?;
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{line}")?;
    stdout.flush()?;
    Ok(())
}
