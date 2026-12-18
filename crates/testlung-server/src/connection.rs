//! Where the lung is: a local serial port, an RFC 2217 server, or an RFC 2217 server
//! reached through an SSH tunnel.

use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use testlung::Lung;

/// The port `ser2net` and most RFC 2217 servers listen on.
pub const RFC2217_PORT: u16 = 2217;
/// How long to wait for `ssh` to authenticate and open the forward.
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(15);

/// How to reach the lung.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Connection {
    /// A serial port on this machine, such as `COM3` or `/dev/ttyUSB0`.
    Serial {
        /// Port name.
        port: String,
    },
    /// An RFC 2217 serial server, such as `ser2net`, at `host:port`.
    Rfc2217 {
        /// `host:port`.
        address: String,
    },
    /// An RFC 2217 server on another machine's loopback, reached with `ssh -L`. Uses
    /// your SSH keys and config; there is no password prompt.
    Ssh {
        /// `user@host`, or a host alias from your SSH config.
        destination: String,
        /// The server's port on that machine's loopback.
        #[serde(default = "default_remote_port")]
        remote_port: u16,
    },
}

fn default_remote_port() -> u16 {
    RFC2217_PORT
}

impl fmt::Display for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Connection::Serial { port } => write!(f, "{port}"),
            Connection::Rfc2217 { address } => write!(f, "rfc2217://{address}"),
            Connection::Ssh { destination, remote_port } => write!(f, "{destination} (ssh, port {remote_port})"),
        }
    }
}

/// Anything a lung can run over.
pub trait Transport: Read + Write + Send {}
impl<T: Read + Write + Send> Transport for T {}

/// An open link to a lung. Dropping it closes the port and any SSH tunnel.
pub struct Link {
    /// The lung.
    pub lung: Lung<Box<dyn Transport>>,
    // Declared after `lung` so the connection closes before the tunnel does.
    _tunnel: Option<Tunnel>,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Link").field("tunnel", &self._tunnel.is_some()).finish_non_exhaustive()
    }
}

/// Open a link. Blocks until the port is open (and for SSH, the tunnel is up).
pub fn open(connection: &Connection) -> Result<Link> {
    match connection {
        Connection::Serial { port } => {
            let lung = testlung::open(port).with_context(|| format!("opening {port}"))?;
            let transport: Box<dyn Transport> = Box::new(lung.into_inner());
            Ok(Link { lung: Lung::new(transport), _tunnel: None })
        }
        Connection::Rfc2217 { address } => {
            let port = testlung::rfc2217::Rfc2217Port::connect(address.as_str())
                .with_context(|| format!("connecting to rfc2217://{address}"))?;
            Ok(Link { lung: Lung::new(Box::new(port)), _tunnel: None })
        }
        Connection::Ssh { destination, remote_port } => {
            let (tunnel, local) = Tunnel::open(destination, *remote_port)?;
            let port = testlung::rfc2217::Rfc2217Port::connect(local)
                .with_context(|| format!("connecting to port {remote_port} on {destination} through the tunnel"))?;
            Ok(Link { lung: Lung::new(Box::new(port)), _tunnel: Some(tunnel) })
        }
    }
}

/// `ssh -N -L` to a remote loopback port. Killed on drop.
struct Tunnel {
    child: Child,
}

impl Tunnel {
    fn open(destination: &str, remote_port: u16) -> Result<(Self, SocketAddr)> {
        // An argument starting with `-` would be read as an ssh option.
        if destination.is_empty() || destination.starts_with('-') || destination.chars().any(char::is_whitespace) {
            bail!("`{destination}` isn't an SSH destination (expected user@host or a host alias)");
        }
        // Ask the OS for a free port, then hand it to ssh.
        let local = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let forward = format!("127.0.0.1:{}:127.0.0.1:{remote_port}", local.port());
        let mut command = Command::new("ssh");
        command
            .args(["-N", "-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes"])
            .args(["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"])
            .args(["-L", &forward, "--", destination])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().context("starting ssh (is OpenSSH installed?)")?;

        // Keep the last lines ssh printed, for the error if it gives up.
        let stderr = Arc::new(Mutex::new(Vec::<String>::new()));
        if let Some(pipe) = child.stderr.take() {
            let stderr = stderr.clone();
            thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    let mut lines = stderr.lock().expect("ssh stderr lock");
                    lines.push(line);
                    let excess = lines.len().saturating_sub(5);
                    lines.drain(..excess);
                }
            });
        }
        let mut tunnel = Tunnel { child };

        let deadline = Instant::now() + TUNNEL_TIMEOUT;
        loop {
            if let Some(status) = tunnel.child.try_wait()? {
                // Give the reader a moment to collect the last words.
                thread::sleep(Duration::from_millis(100));
                let said = stderr.lock().expect("ssh stderr lock").join(" / ");
                bail!("ssh to {destination} exited ({status}): {said}");
            }
            // The listener is up once ssh has authenticated.
            if TcpStream::connect_timeout(&local, Duration::from_millis(200)).is_ok() {
                return Ok((tunnel, local));
            }
            if Instant::now() > deadline {
                tunnel.kill();
                bail!("the ssh tunnel to {destination} didn't come up within {} s", TUNNEL_TIMEOUT.as_secs());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_json_shape() {
        let c: Connection = serde_json::from_str(r#"{"kind":"ssh","destination":"pi@bench"}"#).unwrap();
        assert_eq!(c, Connection::Ssh { destination: "pi@bench".into(), remote_port: 2217 });
        let c: Connection = serde_json::from_str(r#"{"kind":"serial","port":"COM3"}"#).unwrap();
        assert_eq!(c.to_string(), "COM3");
    }

    #[test]
    fn rejects_option_like_destinations() {
        for bad in ["", "-oProxyCommand=x", "a b"] {
            let err = Tunnel::open(bad, 2217).err().expect("should refuse").to_string();
            assert!(err.contains("isn't an SSH destination"), "{err}");
        }
    }
}
