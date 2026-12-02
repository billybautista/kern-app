//! Kern daemon library: config, WebSocket server and JSON-RPC handling.
//! The `kernd` binary is a thin wrapper around [`run`].

pub mod auth;
pub mod cli;
pub mod config;
pub mod error;
pub mod logging;
pub mod rpc;
pub mod server;
pub mod shutdown;
pub mod workspace_detect;

use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::watch;

pub use config::Config;
pub use error::KerndError;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long sockets get to close after a shutdown signal before we give up.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Serialize)]
struct Ready {
    ready: bool,
    port: u16,
    version: &'static str,
}

/// Open the SQLite store, bind on loopback, announce `ready` on stdout and serve until SIGTERM/SIGINT.
pub async fn run(config: Config) -> Result<(), KerndError> {
    std::fs::create_dir_all(&config.data_dir)?;
    let store = store::Store::open(&config.db_path()).await?;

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
    announce_ready(port)?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    // Absolute but not canonicalized, so it matches the `--data-dir` given
    // (on macOS `/var` is a symlink to `/private/var`).
    let data_dir = std::path::absolute(&config.data_dir)?;
    let logs_dir = std::path::absolute(config.logs_dir())?;
    let state = server::AppState {
        token: Arc::new(config.token),
        shutdown_rx,
        rpc: Arc::new(rpc::RpcContext {
            info: rpc::ServerInfo { data_dir, logs_dir },
            store: store.clone(),
        }),
    };

    let (signal_tx, signal_rx) = tokio::sync::oneshot::channel::<()>();
    let shutdown = async move {
        let _ = signal_rx.await;
    };
    let mut serving = tokio::spawn(server::serve(listener, state, shutdown));

    tokio::select! {
        () = signals.wait() => {}
        served = &mut serving => {
            store.close().await;
            return served.map_err(|err| std::io::Error::other(err.to_string()))?;
        }
    }

    // Close open sockets first, then stop accepting.
    let _ = shutdown_tx.send(true);
    let _ = signal_tx.send(());
    let serve_result = match tokio::time::timeout(SHUTDOWN_GRACE, serving).await {
        Ok(joined) => joined.map_err(|err| std::io::Error::other(err.to_string()))?,
        Err(_) => {
            tracing::warn!("shutdown grace period expired, exiting");
            Ok(())
        }
    };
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
