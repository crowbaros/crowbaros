use std::io::Read;

use ruzstd::decoding::{FrameDecoder, StreamingDecoder};

pub(super) const SUFFIX: &str = ".zst";
const WINDOW_LIMIT: u64 = 128 << 20;

pub(crate) fn decoder<R: Read>(from: R) -> Result<StreamingDecoder<R, FrameDecoder>, String> {
    StreamingDecoder::new_with_max_window_size(from, WINDOW_LIMIT)
        .map_err(|e| format!("it is not compressed with zstd in a way read here: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

    #[test]
    fn a_frame_that_asks_for_too_large_a_window_is_refused_before_it_is_decoded() {
        let one_tebibyte = [&MAGIC[..], &[0x00, 0xF0]].concat();
        let content_of_256_mib = [&MAGIC[..], &[0xA0], &(256u32 << 20).to_le_bytes()].concat();
        for frame in [one_tebibyte, content_of_256_mib] {
            let error = decoder(&frame[..]).err().unwrap();
            assert!(error.contains("window_size is too big"), "{error}");
        }
    }

    #[test]
    fn a_block_that_decodes_to_more_than_zstd_allows_is_refused_and_not_held_in_memory() {
        let sequences = 31u8;
        let literals = [(sequences << 3) | 1, b'x'];
        let one_literal_then_the_longest_match = [0x54, 1, 0, 52];
        let mut block = [&literals[..], &[sequences], &one_literal_then_the_longest_match].concat();
        block.extend(std::iter::repeat_n(0xFF, usize::from(sequences) * 2));
        block.push(1);
        let header = ((block.len() as u32) << 3) | (2 << 1) | 1;
        let window_of_8_mib = 0x68;
        let frame = [&MAGIC[..], &[0x00, window_of_8_mib], &header.to_le_bytes()[..3], &block].concat();
        assert!(frame.len() < 100);
        let mut decoded = Vec::new();
        let error = decoder(&frame[..]).unwrap().read_to_end(&mut decoded).unwrap_err();
        assert!(decoded.is_empty(), "{} bytes came out: {error}", decoded.len());
    }
}
