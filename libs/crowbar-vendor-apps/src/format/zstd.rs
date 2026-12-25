use std::io::{self, BufRead, Read};

use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

pub(super) const SUFFIX: &str = ".zst";
const WINDOW_LIMIT: u64 = 128 << 20;
const SKIPPED_LIMIT: u64 = 16 << 20;
const SKIPPABLE_HEADER: u64 = 8;

pub(crate) struct Frames<R> {
    source: R,
    frame: FrameDecoder,
    skipped: u64,
}

pub(crate) fn decoder<R: BufRead>(source: R) -> Result<Frames<R>, String> {
    let mut frame = FrameDecoder::new();
    frame.set_max_window_size(WINDOW_LIMIT);
    let mut frames = Frames {
        source,
        frame,
        skipped: 0,
    };
    match frames.start_next() {
        Ok(true) => Ok(frames),
        Ok(false) => Err(not_read("it holds no data").to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn not_read(why: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("it is not compressed with zstd in a way read here: {why}"))
}

impl<R: BufRead> Frames<R> {
    fn start_next(&mut self) -> io::Result<bool> {
        while !self.source.fill_buf()?.is_empty() {
            let length = match self.frame.reset(&mut self.source) {
                Ok(()) => return Ok(true),
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame { length, .. })) => {
                    u64::from(length)
                }
                Err(e) => return Err(not_read(e)),
            };
            self.skipped += SKIPPABLE_HEADER + length;
            if self.skipped > SKIPPED_LIMIT {
                return Err(not_read(format!(
                    "its skippable frames take more than {SKIPPED_LIMIT} bytes"
                )));
            }
            if io::copy(&mut self.source.by_ref().take(length), &mut io::sink())? < length {
                return Err(not_read("it ends partway through a skippable frame"));
            }
        }
        Ok(false)
    }
}

impl<R: BufRead> Read for Frames<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.frame.can_collect() == 0 {
            if !self.frame.is_finished() {
                self.frame
                    .decode_blocks(&mut self.source, BlockDecodingStrategy::UptoBlocks(1))
                    .map_err(io::Error::other)?;
            } else if !self.start_next()? {
                return Ok(0);
            }
        }
        self.frame.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    const MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

    fn frame(content: &[u8]) -> Vec<u8> {
        compress_to_vec(content, CompressionLevel::Fastest)
    }

    fn skippable(kind: u8, length: u32) -> Vec<u8> {
        let head = [&[0x50 | kind, 0x2A, 0x4D, 0x18], &length.to_le_bytes()[..]].concat();
        [head, vec![0xA5; length as usize]].concat()
    }

    fn decoded(bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut content = Vec::new();
        decoder(bytes)?.read_to_end(&mut content).map_err(|e| e.to_string())?;
        Ok(content)
    }

    #[test]
    fn every_frame_is_read_and_a_skippable_one_is_passed_over_wherever_it_is() {
        let (one, two) = (frame(b"one, "), frame(b"two"));
        let (note, empty) = (skippable(0, 9), frame(b""));
        for parts in [
            vec![&one, &two],
            vec![&note, &one, &two],
            vec![&one, &note, &two],
            vec![&one, &two, &note],
            vec![&note, &note, &empty, &one, &empty, &two, &empty],
        ] {
            let bytes: Vec<u8> = parts.into_iter().flatten().copied().collect();
            assert_eq!(decoded(&bytes).unwrap(), b"one, two");
        }
    }

    #[test]
    fn what_follows_a_frame_is_a_whole_frame_in_the_same_bounds_or_is_refused() {
        let one = frame(b"one");
        let after = |rest: &[u8]| decoded(&[&one[..], rest].concat()).unwrap_err();
        let window_of_1_tebibyte = [&MAGIC[..], &[0x00, 0xF0]].concat();
        let error = after(&window_of_1_tebibyte);
        assert!(error.contains("window_size is too big"), "{error}");
        for rest in [frame(&[7; 5000]), skippable(3, 40)] {
            for cut in 1..rest.len() {
                after(&rest[..cut]);
            }
        }
        for rubbish in [&b"\0"[..], b"\n", b"\0\0\0\0\0\0\0\0", b"rubbish", &[0x1F, 0x8B, 8, 0]] {
            after(rubbish);
        }
        assert!(decoded(&skippable(0, 9)).is_err(), "no content at all");
        let long = skippable(0, 17 << 20);
        for bytes in [long.clone(), [one.clone(), long].concat()] {
            let error = decoded(&bytes).unwrap_err();
            assert!(error.contains("skippable"), "{error}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn a_payload_reads_the_same_however_it_is_split_into_frames(
            payload in prop::collection::vec(prop_oneof![Just(0u8), any::<u8>()], 0..20_000),
            cuts in prop::collection::vec((any::<prop::sample::Index>(), prop::option::of((0u8..16, 0u32..50))), 0..6),
            step in 1usize..5000,
        ) {
            let mut cuts: Vec<_> = cuts.iter().map(|(at, note)| (at.index(payload.len() + 1), note)).collect();
            cuts.sort_by_key(|(at, _)| *at);
            let (mut bytes, mut from) = (Vec::new(), 0);
            for (at, note) in cuts {
                bytes.extend(frame(&payload[from..at]));
                bytes.extend(note.map_or_default(|(kind, length)| skippable(kind, length)));
                from = at;
            }
            bytes.extend(frame(&payload[from..]));
            let mut reader = decoder(&bytes[..]).unwrap();
            let (mut content, mut buffer) = (Vec::new(), vec![0; step]);
            loop {
                let n = reader.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                content.extend_from_slice(&buffer[..n]);
            }
            prop_assert_eq!(content, payload);
            prop_assert_eq!(reader.read(&mut buffer).unwrap(), 0);
        }
    }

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
