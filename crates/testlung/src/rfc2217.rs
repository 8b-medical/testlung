//! A lung on a remote serial port served over RFC 2217 (Telnet COM-PORT-OPTION), such as
//! `ser2net` with a `telnet(rfc2217)` accepter.
//!
//! [`connect`] negotiates the option, sets 19200 8N1 with no flow control, and waits for
//! the server to confirm the baud rate before returning, so the start command never goes
//! out at the port's old rate.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::command::BAUD;
use crate::lung::Lung;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const OPT_BINARY: u8 = 0;
const OPT_SGA: u8 = 3;
const OPT_COM_PORT: u8 = 44;

const SET_BAUDRATE: u8 = 1;
const SET_DATASIZE: u8 = 2;
const SET_PARITY: u8 = 3;
const SET_STOPSIZE: u8 = 4;
const SET_CONTROL: u8 = 5;
/// The server answers a command with the same number plus this.
const SERVER_OFFSET: u8 = 100;

const PARITY_NONE: u8 = 1;
const STOP_ONE: u8 = 1;
const FLOW_NONE: u8 = 1;

/// How long to wait for the TCP connection and for the server to confirm the settings.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Read timeout once connected. A running lung sends a frame every 10 ms.
pub const READ_TIMEOUT: Duration = Duration::from_millis(500);

/// Connect to an RFC 2217 server (for example `127.0.0.1:2217`) and set it up for a lung.
pub fn connect(addr: impl ToSocketAddrs) -> io::Result<Lung<Rfc2217Port>> {
    Rfc2217Port::connect(addr).map(Lung::new)
}

/// A serial port reached over RFC 2217. Reads return the serial data only; Telnet
/// negotiation is answered internally.
#[derive(Debug)]
pub struct Rfc2217Port {
    stream: TcpStream,
    codec: Codec,
    /// Serial data decoded but not yet returned.
    pending: Vec<u8>,
    pending_at: usize,
}

impl Rfc2217Port {
    /// Connect, negotiate COM-PORT-OPTION, and set 19200 8N1 with no flow control.
    pub fn connect(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let stream = connect_any(addr)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        let mut port = Self { stream, codec: Codec::default(), pending: Vec::new(), pending_at: 0 };

        let mut hello = port.codec.hello();
        hello.extend(sub(SET_BAUDRATE, &BAUD.to_be_bytes()));
        hello.extend(sub(SET_DATASIZE, &[8]));
        hello.extend(sub(SET_PARITY, &[PARITY_NONE]));
        hello.extend(sub(SET_STOPSIZE, &[STOP_ONE]));
        hello.extend(sub(SET_CONTROL, &[FLOW_NONE]));
        port.stream.write_all(&hello)?;

        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let mut buf = [0u8; 512];
        loop {
            if let Some(baud) = port.codec.acked_baud {
                if baud != BAUD {
                    return Err(io::Error::other(format!("the serial server set {baud} baud instead of {BAUD}")));
                }
                break;
            }
            if port.codec.com_port == Some(false) {
                return Err(io::Error::other("the server refused RFC 2217 COM-PORT-OPTION"));
            }
            if Instant::now() > deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the server didn't confirm the baud rate (is it an RFC 2217 server?)",
                ));
            }
            match port.stream.read(&mut buf) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server closed the connection")),
                // Data before the baud change is at the old rate: drop it.
                Ok(n) => port.feed(&buf[..n], false)?,
                Err(e) if is_timeout(&e) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(port)
    }

    /// The TCP connection.
    pub fn get_ref(&self) -> &TcpStream {
        &self.stream
    }

    fn feed(&mut self, input: &[u8], keep_data: bool) -> io::Result<()> {
        let reply = self.codec.feed(input, keep_data.then_some(&mut self.pending));
        if !reply.is_empty() {
            self.stream.write_all(&reply)?;
        }
        Ok(())
    }
}

impl Read for Rfc2217Port {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut raw = [0u8; 512];
        while self.pending_at == self.pending.len() {
            self.pending.clear();
            self.pending_at = 0;
            let n = self.stream.read(&mut raw)?;
            if n == 0 {
                return Ok(0);
            }
            self.feed(&raw[..n], true)?;
        }
        let n = buf.len().min(self.pending.len() - self.pending_at);
        buf[..n].copy_from_slice(&self.pending[self.pending_at..self.pending_at + n]);
        self.pending_at += n;
        Ok(n)
    }
}

impl Write for Rfc2217Port {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut out = Vec::with_capacity(buf.len() + 2);
        escape(buf, &mut out);
        self.stream.write_all(&out)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn connect_any(addr: impl ToSocketAddrs) -> io::Result<TcpStream> {
    let mut last = None;
    for a in addr.to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the address resolved to nothing")))
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// Double every 0xFF.
fn escape(data: &[u8], out: &mut Vec<u8>) {
    for &b in data {
        out.push(b);
        if b == IAC {
            out.push(IAC);
        }
    }
}

fn sub(command: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![IAC, SB, OPT_COM_PORT, command];
    escape(value, &mut out);
    out.extend_from_slice(&[IAC, SE]);
    out
}

#[derive(Debug, Clone, Copy)]
enum State {
    Data,
    Iac,
    Negotiate(u8),
    Sub,
    SubIac,
}

/// Incremental Telnet decoder, client side. Keeps state across reads.
#[derive(Debug)]
struct Codec {
    state: State,
    sub: Vec<u8>,
    /// Options already answered, so replies don't loop. Some(true) = enabled.
    local: [Option<bool>; 256],
    remote: [Option<bool>; 256],
    /// Whether the server agreed to COM-PORT-OPTION.
    com_port: Option<bool>,
    /// The baud rate the server last confirmed.
    acked_baud: Option<u32>,
}

impl Default for Codec {
    fn default() -> Self {
        Self {
            state: State::Data,
            sub: Vec::new(),
            local: [None; 256],
            remote: [None; 256],
            com_port: None,
            acked_baud: None,
        }
    }
}

fn wanted(opt: u8) -> bool {
    matches!(opt, OPT_BINARY | OPT_SGA | OPT_COM_PORT)
}

impl Codec {
    /// The opening negotiation. Marks the options as requested so the server's agreement
    /// isn't answered again.
    fn hello(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        for opt in [OPT_BINARY, OPT_SGA, OPT_COM_PORT] {
            out.extend_from_slice(&[IAC, WILL, opt]);
            self.local[opt as usize] = Some(true);
        }
        for opt in [OPT_BINARY, OPT_SGA] {
            out.extend_from_slice(&[IAC, DO, opt]);
            self.remote[opt as usize] = Some(true);
        }
        out
    }

    /// Decode server bytes. Serial data goes to `data` (or is dropped); returns the bytes
    /// to send back.
    fn feed(&mut self, input: &[u8], mut data: Option<&mut Vec<u8>>) -> Vec<u8> {
        let mut reply = Vec::new();
        let mut push = |b: u8| {
            if let Some(d) = data.as_deref_mut() {
                d.push(b);
            }
        };
        for &b in input {
            self.state = match self.state {
                State::Data if b == IAC => State::Iac,
                State::Data => {
                    push(b);
                    State::Data
                }
                State::Iac => match b {
                    IAC => {
                        push(IAC);
                        State::Data
                    }
                    DO | DONT | WILL | WONT => State::Negotiate(b),
                    SB => {
                        self.sub.clear();
                        State::Sub
                    }
                    _ => State::Data,
                },
                State::Negotiate(verb) => {
                    self.negotiate(verb, b, &mut reply);
                    State::Data
                }
                State::Sub if b == IAC => State::SubIac,
                State::Sub => {
                    self.sub.push(b);
                    State::Sub
                }
                State::SubIac => match b {
                    SE => {
                        self.subnegotiation();
                        State::Data
                    }
                    IAC => {
                        self.sub.push(IAC);
                        State::Sub
                    }
                    _ => State::Data,
                },
            };
        }
        reply
    }

    fn negotiate(&mut self, verb: u8, opt: u8, reply: &mut Vec<u8>) {
        let i = opt as usize;
        let yes = wanted(opt);
        match verb {
            // The server answers our WILL COM-PORT-OPTION with DO or DONT.
            DO | DONT => {
                let on = verb == DO && yes;
                if self.local[i] != Some(on) {
                    self.local[i] = Some(on);
                    reply.extend_from_slice(&[IAC, if on { WILL } else { WONT }, opt]);
                }
                if opt == OPT_COM_PORT {
                    self.com_port = Some(on);
                }
            }
            WILL | WONT => {
                let on = verb == WILL && yes;
                if self.remote[i] != Some(on) {
                    self.remote[i] = Some(on);
                    reply.extend_from_slice(&[IAC, if on { DO } else { DONT }, opt]);
                }
            }
            _ => {}
        }
    }

    fn subnegotiation(&mut self) {
        if let [OPT_COM_PORT, command, value @ ..] = self.sub.as_slice()
            && *command == SET_BAUDRATE + SERVER_OFFSET
            && let Ok(be) = <[u8; 4]>::try_from(value)
        {
            self.acked_baud = Some(u32::from_be_bytes(be));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Frame;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn escapes_and_unescapes_iac() {
        let mut out = Vec::new();
        escape(&[0, IAC, 7], &mut out);
        assert_eq!(out, [0, IAC, IAC, 7]);
        let mut data = Vec::new();
        let reply = Codec::default().feed(&[1, IAC, IAC, 3], Some(&mut data));
        assert_eq!(data, [1, IAC, 3]);
        assert!(reply.is_empty());
    }

    #[test]
    fn baud_command_is_big_endian() {
        assert_eq!(sub(SET_BAUDRATE, &19200u32.to_be_bytes()), [IAC, SB, 44, 1, 0, 0, 0x4B, 0x00, IAC, SE]);
    }

    #[test]
    fn negotiation_replies_once_and_tracks_com_port() {
        let mut c = Codec::default();
        let _ = c.hello();
        assert!(c.feed(&[IAC, DO, OPT_COM_PORT, IAC, WILL, OPT_BINARY], None).is_empty());
        assert_eq!(c.com_port, Some(true));
        assert_eq!(c.feed(&[IAC, DO, 24, IAC, DO, 24], None), [IAC, WONT, 24]);
        assert_eq!(c.feed(&[IAC, WILL, OPT_COM_PORT], None), [IAC, DO, OPT_COM_PORT]);
        assert_eq!(c.feed(&[IAC, DONT, OPT_COM_PORT], None), [IAC, WONT, OPT_COM_PORT]);
        assert_eq!(c.com_port, Some(false));
    }

    #[test]
    fn baud_ack_split_across_reads() {
        let mut c = Codec::default();
        let _ = c.feed(&[IAC, SB, 44, 101, 0], None);
        assert_eq!(c.acked_baud, None);
        let _ = c.feed(&[0, 0x4B, 0, IAC, SE], None);
        assert_eq!(c.acked_baud, Some(19200));
    }

    /// A minimal RFC 2217 server: agrees, acks the baud rate after a delay, checks the
    /// start command arrives after the ack, then sends a frame whose checksum is 0xFF.
    #[test]
    fn connects_to_a_server_and_reads_frames() {
        // Checksum 0xFF: data bytes summing to 255.
        let frame = Frame { raw: [0x7F, 0x7F, 0x01, 0, 0] };
        let bytes = frame.encode();
        assert_eq!(bytes[11], IAC);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 256];
            let n = s.read(&mut buf).unwrap();
            assert!(buf[..n].windows(3).any(|w| w == [IAC, WILL, OPT_COM_PORT]));
            // Stale data at the old rate, then agreement and the ack.
            s.write_all(&[0x12, 0x34, IAC, DO, OPT_COM_PORT]).unwrap();
            thread::sleep(Duration::from_millis(50));
            s.write_all(&[IAC, SB, 44, 101, 0, 0, 0x4B, 0, IAC, SE]).unwrap();
            // Read until the whole start command shows up.
            let mut got = Vec::new();
            while !got.windows(4).any(|w| w == [0xDB, 0x02, 0xDB, 0x00]) {
                let n = s.read(&mut buf).unwrap();
                assert_ne!(n, 0);
                got.extend_from_slice(&buf[..n]);
            }
            let mut out = Vec::new();
            escape(&bytes, &mut out);
            s.write_all(&out).unwrap();
            // Hold the connection until the client hangs up.
            while s.read(&mut buf).unwrap_or(0) != 0 {}
        });

        let mut lung = connect(addr).unwrap();
        lung.start().unwrap();
        assert_eq!(lung.next_frame().unwrap(), Ok(frame));
        drop(lung);
        server.join().unwrap();
    }
}
