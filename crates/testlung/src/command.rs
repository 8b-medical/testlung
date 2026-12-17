//! Link settings and host → lung commands.

use std::time::Duration;

/// Baud rate. The link is 8 data bits, no parity, 1 stop bit, no flow control.
pub const BAUD: u32 = 19_200;

/// First half of the start command.
pub const START_1: [u8; 2] = [0xDB, 0x02];

/// Second half of the start command, sent [`START_GAP`] after [`START_1`]. Streaming
/// begins after this.
pub const START_2: [u8; 2] = [0xDB, 0x00];

/// Time between [`START_1`] and [`START_2`].
pub const START_GAP: Duration = Duration::from_millis(100);

/// Stop streaming. One frame already in flight may still arrive.
pub const STOP: [u8; 2] = [0xDB, 0x01];
