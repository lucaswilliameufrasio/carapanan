//! The conversations and cards, for browsers the operator paired.
//!
//! Whoever controls this page can make an agent run commands. So it listens only where the
//! operator said, answers only to known host names, and every browser has its own revocable token.

#![cfg(unix)]

mod access;
mod api;
mod evidence;
mod hub;
mod page;
mod shown;
mod tracker;

pub use access::{Access, pairing_link};

use carapana_coordinator::{CoordinatorError, Home};
use hub::Hub;
use std::{net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Options {
    pub listen: SocketAddr,
    /// Other addresses that reach this server, such as `https://host.tailnet.ts.net`.
    pub origins: Vec<String>,
    /// The built web application.
    pub assets: PathBuf,
}

/// The server without a socket, so tests can call it.
pub fn router(home: Home, options: &Options) -> Result<axum::Router, CoordinatorError> {
    let access = Access::new(options.listen, &options.origins)?;
    Ok(api::router(
        Hub::new(home, api::now_ms().unsigned_abs())?,
        access,
        options.assets.clone(),
    ))
}

/// Serve until the process is asked to stop.
pub fn serve(home: Home, options: &Options) -> Result<(), CoordinatorError> {
    let app = router(home, options)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(options.listen).await?;
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let server = axum::serve(listener, app);
        // Open event streams never end by themselves, so stopping does not wait for them.
        tokio::select! {
            result = server => result?,
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
        Ok::<_, std::io::Error>(())
    })?;
    runtime.shutdown_timeout(std::time::Duration::from_secs(3));
    Ok(())
}
