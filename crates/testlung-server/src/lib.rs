//! A local HTTP and WebSocket API for a test lung, built on the [`testlung`] crate.
//!
//! [`Engine`] runs the lung: it opens a [`Connection`] (serial port, RFC 2217 server, or
//! RFC 2217 through an SSH tunnel), zeros, converts, and filters each frame, and
//! publishes status and samples. [`serve`] puts it on HTTP. The server only listens on
//! loopback and only answers requests addressed to a loopback host name, so web pages
//! can't reach it unless their origin is allowed.
//!
//! Not a medical device. For bench testing only.

#![warn(missing_docs)]

mod api;
pub mod connection;
pub mod engine;
pub mod settings;

use anyhow::{Result, bail};
use tokio::net::TcpListener;

pub use api::router;
pub use connection::Connection;
pub use engine::{Engine, Event, SampleMessage, State, Status};
pub use settings::{Settings, Store};

/// The API's usual port.
pub const DEFAULT_PORT: u16 = 7217;

/// Origins of the desktop app's web view, on each platform.
pub const APP_ORIGINS: &[&str] = &["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"];

/// Serve the API on `listener` until `shutdown` resolves. `origins` are the browser
/// origins allowed to call it.
pub async fn serve(
    listener: TcpListener,
    engine: Engine,
    origins: &[String],
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        bail!("the API only listens on loopback (127.0.0.1 or ::1), not {}", addr.ip());
    }
    let app = router(engine, addr.port(), origins);
    axum::serve(listener, app).with_graceful_shutdown(shutdown).await?;
    Ok(())
}
