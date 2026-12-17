use std::io::{self, Read, Write};
use std::thread;

use crate::command::{START_1, START_2, START_GAP, STOP};
use crate::frame::{Decoder, Frame, FrameError};

/// A link to a lung over any byte transport.
///
/// Use [`open`] for a serial port, or [`Lung::new`] with anything that is
/// `Read + Write` (a TCP stream to a serial server, a simulator, a test buffer). A read
/// that times out is returned as an error: a running lung sends a frame every 10 ms, so
/// a gap means the stream stopped.
#[derive(Debug)]
pub struct Lung<T> {
    port: T,
    decoder: Decoder,
}

impl<T: Read + Write> Lung<T> {
    /// Wrap a transport that is already set to 19200 8N1.
    pub fn new(port: T) -> Self {
        Self { port, decoder: Decoder::new() }
    }

    /// Start streaming: [`START_1`], a [`START_GAP`] pause, then [`START_2`].
    pub fn start(&mut self) -> io::Result<()> {
        self.port.write_all(&START_1)?;
        self.port.flush()?;
        thread::sleep(START_GAP);
        self.port.write_all(&START_2)?;
        self.port.flush()
    }

    /// Stop streaming.
    pub fn stop(&mut self) -> io::Result<()> {
        self.port.write_all(&STOP)?;
        self.port.flush()
    }

    /// Block until the next frame, or the next decode error. I/O errors, timeouts, and
    /// the end of the stream are the outer `Err`.
    pub fn next_frame(&mut self) -> io::Result<Result<Frame, FrameError>> {
        let mut buf = [0u8; 256];
        loop {
            if let Some(result) = self.decoder.next() {
                return Ok(result);
            }
            let n = self.port.read(&mut buf)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the lung's stream ended"));
            }
            self.decoder.push(&buf[..n]);
        }
    }

    /// The transport.
    pub fn get_ref(&self) -> &T {
        &self.port
    }

    /// The transport, mutably. Bytes read from it directly bypass the decoder.
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.port
    }

    /// Give back the transport.
    pub fn into_inner(self) -> T {
        self.port
    }
}

/// Open a lung on a serial port (`COM3`, `/dev/ttyUSB0`) at 19200 8N1. Reads time out
/// after half a second.
#[cfg(feature = "serial")]
pub fn open(path: &str) -> serialport::Result<Lung<Box<dyn serialport::SerialPort>>> {
    use serialport::{DataBits, FlowControl, Parity, StopBits};
    let port = serialport::new(path, crate::command::BAUD)
        .data_bits(DataBits::Eight)
        .parity(Parity::None)
        .stop_bits(StopBits::One)
        .flow_control(FlowControl::None)
        .timeout(std::time::Duration::from_millis(500))
        .open()?;
    port.clear(serialport::ClearBuffer::All)?;
    Ok(Lung::new(port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Reads from a canned stream, records writes.
    struct Fake {
        rx: Cursor<Vec<u8>>,
        tx: Vec<u8>,
    }

    impl Read for Fake {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            // Deliver at most 5 bytes per read, like a slow port.
            let n = buf.len().min(5);
            self.rx.read(&mut buf[..n])
        }
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.tx.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn sends_commands_and_reads_frames() {
        let frames = [Frame { raw: [1, 2, 3, 4, 5] }, Frame { raw: [4095, 0, 100, 200, 300] }];
        let rx: Vec<u8> = frames.iter().flat_map(Frame::encode).collect();
        let mut lung = Lung::new(Fake { rx: Cursor::new(rx), tx: Vec::new() });
        lung.start().unwrap();
        assert_eq!(lung.next_frame().unwrap(), Ok(frames[0]));
        assert_eq!(lung.next_frame().unwrap(), Ok(frames[1]));
        assert_eq!(lung.next_frame().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        lung.stop().unwrap();
        assert_eq!(lung.get_ref().tx, [0xdb, 0x02, 0xdb, 0x00, 0xdb, 0x01]);
    }
}
