// SPDX-License-Identifier: MIT
//! 4-byte big-endian length-prefixed JSON framing, version-1 handshakes,
//! incremental decoding, and monotonic deadline stream I/O.

mod codec;
mod stream;

#[cfg(test)]
mod tests;

pub use codec::{
    DEFAULT_MAX_FRAME, FrameDecoder, FrameError, FrameTooLong, LARGE_MAX_FRAME, PART_MARK, VERSION_1, encode_frame,
    read_frame, read_frame_bytes, state_version, states_version, try_encode_frame, try_encode_frame_parts,
    version_frame, write_frame, write_private_frame,
};
pub use stream::FramedStream;
