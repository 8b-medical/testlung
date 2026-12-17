//! Stream frames (lung → host).
//!
//! About 100 frames per second, 12 bytes each:
//!
//! ```text
//! db  h0 l0  h1 l1  h2 l2  h3 l3  h4 l4  ck
//! ```
//!
//! Value *n* is `hn * 128 + ln` (two 7-bit halves). `ck` is the sum of the ten data bytes,
//! modulo 256; the `0xdb` sync byte isn't included.

/// First byte of every frame.
pub const SYNC: u8 = 0xDB;

/// Bytes per frame, including the sync byte and checksum.
pub const FRAME_LEN: usize = 12;

/// Values per frame.
pub const VALUES: usize = 5;

/// Largest value a frame can carry (14 bits). The lung's A/D is 12-bit, so real values
/// stay at or below 4095.
pub const VALUE_MAX: u16 = 0x3FFF;

/// One frame: five raw A/D counts.
///
/// On a 3600i Single Lung: `raw[0]` is proximal (airway) pressure, `raw[1]` lung
/// pressure, `raw[2]` a third differential pressure sensor, `raw[3]` the high-pressure
/// port, and `raw[4]` the 0–10 V user input. See [`crate::units`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    /// Raw counts, in frame order.
    pub raw: [u16; VALUES],
}

/// Why bytes from the lung didn't decode as a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// Bytes before the next sync byte were dropped.
    #[error("skipped {skipped} byte(s) looking for a frame start")]
    Unsynced {
        /// How many bytes were dropped.
        skipped: usize,
    },
    /// The frame doesn't start with [`SYNC`].
    #[error("frame starts with {found:#04x}, not 0xdb")]
    NoSync {
        /// The byte found instead.
        found: u8,
    },
    /// A data byte has its top bit set, so this isn't a frame boundary.
    #[error("data byte {index} is {value:#04x}; data bytes are 7-bit")]
    DataByte {
        /// Position in the frame (1–10).
        index: usize,
        /// The byte.
        value: u8,
    },
    /// The checksum doesn't match.
    #[error("checksum {found:#04x}, expected {expected:#04x}")]
    Checksum {
        /// Sum of the data bytes, modulo 256.
        expected: u8,
        /// Checksum byte in the frame.
        found: u8,
    },
}

impl Frame {
    /// Decode one frame.
    pub fn decode(bytes: &[u8; FRAME_LEN]) -> Result<Self, FrameError> {
        if bytes[0] != SYNC {
            return Err(FrameError::NoSync { found: bytes[0] });
        }
        let data = &bytes[1..=2 * VALUES];
        if let Some(i) = data.iter().position(|&b| b >= 0x80) {
            return Err(FrameError::DataByte { index: i + 1, value: data[i] });
        }
        let expected = checksum(data);
        let found = bytes[FRAME_LEN - 1];
        if expected != found {
            return Err(FrameError::Checksum { expected, found });
        }
        let mut raw = [0; VALUES];
        for (n, v) in raw.iter_mut().enumerate() {
            *v = u16::from(data[2 * n]) << 7 | u16::from(data[2 * n + 1]);
        }
        Ok(Self { raw })
    }

    /// Encode as the lung would send it. Useful for simulators and tests.
    ///
    /// # Panics
    ///
    /// If a value is over [`VALUE_MAX`].
    pub fn encode(&self) -> [u8; FRAME_LEN] {
        let mut bytes = [0; FRAME_LEN];
        bytes[0] = SYNC;
        for (n, &v) in self.raw.iter().enumerate() {
            assert!(v <= VALUE_MAX, "value {v} doesn't fit in a frame");
            bytes[1 + 2 * n] = (v >> 7) as u8;
            bytes[2 + 2 * n] = (v & 0x7F) as u8;
        }
        bytes[FRAME_LEN - 1] = checksum(&bytes[1..=2 * VALUES]);
        bytes
    }
}

fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |sum, &b| sum.wrapping_add(b))
}

/// Splits a byte stream into frames, resyncing after noise or a bad frame.
///
/// Feed bytes with [`push`](Self::push), then call [`next`](Self::next) until it returns
/// `None`. Errors are reported, never skipped silently: dropped bytes come back as
/// [`FrameError::Unsynced`], and a bad frame as its error, after which the decoder looks
/// for the next sync byte after the bad frame's start.
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    /// An empty decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add bytes received from the lung.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next frame or error, or `None` if more bytes are needed.
    #[allow(clippy::should_implement_trait)] // Not an Iterator: `None` means "push more".
    pub fn next(&mut self) -> Option<Result<Frame, FrameError>> {
        if self.buf.is_empty() {
            return None;
        }
        if self.buf[0] != SYNC {
            let skipped = self.buf.iter().position(|&b| b == SYNC).unwrap_or(self.buf.len());
            self.buf.drain(..skipped);
            return Some(Err(FrameError::Unsynced { skipped }));
        }
        let bytes: &[u8; FRAME_LEN] = self.buf.get(..FRAME_LEN)?.try_into().expect("slice is FRAME_LEN long");
        let result = Frame::decode(bytes);
        let used = if result.is_ok() { FRAME_LEN } else { 1 };
        self.buf.drain(..used);
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured from a 3600i at rest.
    const AT_REST: [u8; FRAME_LEN] = [0xdb, 0x04, 0x6d, 0x04, 0x5c, 0x04, 0x5c, 0x00, 0x44, 0x00, 0x45, 0xba];

    #[test]
    fn decodes_a_captured_frame() {
        assert_eq!(Frame::decode(&AT_REST), Ok(Frame { raw: [621, 604, 604, 68, 69] }));
    }

    #[test]
    fn encode_round_trips() {
        let frame = Frame { raw: [0, 1, 127, 128, 4095] };
        assert_eq!(Frame::decode(&frame.encode()), Ok(frame));
        assert_eq!(Frame { raw: [621, 604, 604, 68, 69] }.encode(), AT_REST);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut bytes = AT_REST;
        bytes[11] ^= 1;
        assert_eq!(Frame::decode(&bytes), Err(FrameError::Checksum { expected: 0xba, found: 0xbb }));
    }

    #[test]
    fn decoder_resyncs_and_reports_everything() {
        let good = Frame { raw: [1000, 2000, 3000, 40, 50] };
        let mut corrupt = good.encode();
        corrupt[11] = corrupt[11].wrapping_add(1);

        let mut stream = vec![0x12, 0x34];
        stream.extend_from_slice(&corrupt);
        stream.extend_from_slice(&good.encode());
        stream.extend_from_slice(&good.encode()[..5]);

        let mut decoder = Decoder::new();
        // Byte at a time, as a slow port would deliver it.
        let mut out = Vec::new();
        for b in stream {
            decoder.push(&[b]);
            while let Some(r) = decoder.next() {
                out.push(r);
            }
        }
        assert_eq!(out[0], Err(FrameError::Unsynced { skipped: 1 }));
        assert_eq!(out[1], Err(FrameError::Unsynced { skipped: 1 }));
        assert!(matches!(out[2], Err(FrameError::Checksum { .. })));
        // The rest of the corrupt frame is dropped as unsynced bytes, then the good frame.
        assert_eq!(out.last(), Some(&Ok(good)));
        let skipped: usize = out[3..]
            .iter()
            .map(|r| match r {
                Err(FrameError::Unsynced { skipped }) => *skipped,
                _ => 0,
            })
            .sum();
        assert_eq!(skipped, FRAME_LEN - 1);
        // The partial frame waits for more bytes.
        assert_eq!(decoder.next(), None);
    }
}
