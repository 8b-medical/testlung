//! A local HTTP and WebSocket API for a test lung, built on the [`testlung`] crate.
//!
//! [`Engine`] runs the lung: it opens a [`Connection`] (serial port, RFC 2217 server, or
//! RFC 2217 through an SSH tunnel), zeros, converts, and filters each frame, and
//! publishes status and samples. [`serve`] puts it on HTTP, with the web app if
//! [`Access`] names one. It answers only known host names, and only web pages of its own
//! or an allowed origin. There is no sign-in, so beyond loopback the engine must be fixed to
//! one connection.
//!
//! Not a medical device. For bench testing only.

#![warn(missing_docs)]

mod access;
mod api;
mod clock;
pub mod connection;
pub mod engine;
pub mod settings;

use std::net::IpAddr;

use anyhow::{Result, bail};
use axum::serve::ListenerExt;
use tokio::net::TcpListener;

pub use access::Access;
pub use api::router;
pub use connection::Connection;
pub use engine::{Engine, Event, SampleMessage, State, Status};
pub use settings::{Settings, Store};

/// The API's usual port.
pub const DEFAULT_PORT: u16 = 7217;

/// Origins of the desktop app's web view, on each platform.
pub const APP_ORIGINS: &[&str] = &["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"];

/// Serve the API on `listener` until `shutdown` resolves.
///
/// Fails if `listener` isn't on loopback and the engine would let callers choose the
/// connection, which could reach any port or host this machine can.
pub async fn serve(
    listener: TcpListener,
    engine: Engine,
    access: &Access,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    check_exposure(listener.local_addr()?.ip(), &engine, access)?;
    let app = router(engine, access);
    // Send each sample at once instead of holding it until the last one is acknowledged.
    let listener = listener.tap_io(|stream| {
        if let Err(e) = stream.set_nodelay(true) {
            eprintln!("testlung: samples may arrive in bursts: {e}");
        }
    });
    axum::serve(listener, app).with_graceful_shutdown(shutdown).await?;
    Ok(())
}

/// Refuse to serve on `ip` unless the settings are safe there.
fn check_exposure(ip: IpAddr, engine: &Engine, access: &Access) -> Result<()> {
    access.validate()?;
    if !ip.is_loopback() && !engine.status().connection_fixed {
        bail!("listening on {ip} needs a fixed connection; without one, use 127.0.0.1");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beyond_loopback_needs_a_fixed_connection() {
        let engine = Engine::new(Store::memory()).unwrap();
        let check = |ip: &str| check_exposure(ip.parse().unwrap(), &engine, &Access::default());
        assert!(check("127.0.0.1").is_ok());
        assert!(check("0.0.0.0").is_err());
        assert!(check("::").is_err());
        engine.fix_connection(Connection::Rfc2217 { address: "127.0.0.1:2217".into() });
        assert!(check("0.0.0.0").is_ok());
    }
}
