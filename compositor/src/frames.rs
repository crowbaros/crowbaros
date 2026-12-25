//! The framing of Fulcrum's own channels: each message is a
//! frame, a length in four bytes with the most significant first, and then
//! that many bytes of JSON.
//!
//! The first frame each way states the channel's protocol version and
//! nothing else, `{"version":1}`. The peer sends its first, and Fulcrum
//! answers with its own. A peer whose first frame is anything else is
//! closed.
//!
//! Nothing here reads or writes a socket, and nothing here can panic on
//! what a peer sends.

use crate::json::{Value, parse_object};

/// The bytes of a frame's length.
const LENGTH: usize = 4;

/// One message as a frame.
pub(crate) fn frame(message: &str) -> Vec<u8> {
    let mut frame = Vec::with_capacity(LENGTH + message.len());
    frame.extend_from_slice(&length(message.as_bytes()));
    frame.extend_from_slice(message.as_bytes());
    frame
}

pub(crate) fn length(message: &[u8]) -> [u8; LENGTH] {
    // Channel limits close connections long before any message nears 4 GiB, so clamping is safe.
    u32::try_from(message.len()).unwrap_or(u32::MAX).to_be_bytes()
}

/// The message that states a version.
pub(crate) fn version(version: u32) -> String {
    format!("{{\"version\":{version}}}")
}

/// The version a message states, if stating one is all it does.
pub(crate) fn stated_version(message: &[u8]) -> Option<i64> {
    let object = parse_object(std::str::from_utf8(message).ok()?).ok()?;
    match (object.len(), object.get("version")) {
        (1, Some(Value::Number(version))) => Some(*version),
        _ => None,
    }
}

/// A frame whose length says it is longer than the channel takes.
pub(crate) struct TooLong(pub usize);

/// What a peer has sent that no frame has been taken from yet.
#[derive(Default)]
pub(crate) struct Unread(Vec<u8>);

impl Unread {
    pub(crate) fn extend(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// The next whole frame's message, or none while it is still arriving.
    /// A frame longer than `max` is refused as soon as its length is read,
    /// before any of the message is.
    pub(crate) fn take(&mut self, max: usize) -> Result<Option<Vec<u8>>, TooLong> {
        let Some(length) = self.0.first_chunk::<LENGTH>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*length) as usize;
        if length > max {
            return Err(TooLong(length));
        }
        if self.0.len() < LENGTH + length {
            return Ok(None);
        }
        let message = self.0[LENGTH..LENGTH + length].to_vec();
        self.0.drain(..LENGTH + length);
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! fixture {
        ($frame:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/frames/",
                $frame,
                ".hex"
            ))
        };
    }

    const MESSAGE: &str = r#"{"reply":"error","message":"no op \"café\""}"#;
    const MAX: usize = 64;

    fn bytes(hex: &str) -> Vec<u8> {
        hex.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    fn next(unread: &mut Unread) -> Option<Vec<u8>> {
        match unread.take(MAX) {
            Ok(message) => message,
            Err(TooLong(length)) => panic!("a frame of {length} bytes was refused"),
        }
    }

    #[test]
    fn the_frame_that_states_the_version_is_the_contracts_bytes() {
        let written = bytes(fixture!("version"));

        assert_eq!(frame(&version(1)), written);

        let mut unread = Unread::default();
        unread.extend(&written);
        let message = next(&mut unread).unwrap();
        assert_eq!(stated_version(&message), Some(1));
        assert_eq!(unread.len(), 0);
    }

    #[test]
    fn a_message_is_framed_as_the_contracts_bytes_and_read_back_from_them() {
        let written = bytes(fixture!("message"));

        assert_eq!(frame(MESSAGE), written);

        let mut unread = Unread::default();
        let (last, rest) = written.split_last().unwrap();
        for byte in rest {
            unread.extend(&[*byte]);
            assert_eq!(next(&mut unread), None);
        }
        unread.extend(&[*last]);
        let message = next(&mut unread).unwrap();
        assert_eq!(message, MESSAGE.as_bytes());
        assert_eq!(stated_version(&message), None);
        assert_eq!(unread.len(), 0);
    }

    #[test]
    fn a_channel_opens_with_the_version_and_goes_on_with_messages() {
        let mut unread = Unread::default();
        unread.extend(&bytes(fixture!("version")));
        unread.extend(&bytes(fixture!("message")));

        assert_eq!(next(&mut unread).as_deref().and_then(stated_version), Some(1));
        assert_eq!(next(&mut unread).as_deref(), Some(MESSAGE.as_bytes()));
        assert_eq!(next(&mut unread), None);
    }

    #[test]
    fn the_contract_holds_the_frames_the_tests_read_and_no_other() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/frames");
        let mut held: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        held.sort();
        assert_eq!(held, ["README.md", "message.hex", "version.hex"]);
    }
}
