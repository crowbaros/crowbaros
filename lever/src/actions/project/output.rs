use std::io::{self, Read};
use std::os::fd::AsRawFd;

const OUTPUT_LIMIT: usize = 32 * 1024;
const START_LIMIT: usize = 8 * 1024;
const MARKER_ROOM: usize = 64;
const END_LIMIT: usize = OUTPUT_LIMIT - START_LIMIT - MARKER_ROOM;
const START_KEPT: usize = START_LIMIT + char::MAX_LEN_UTF8;
const HELD: usize = OUTPUT_LIMIT + OUTPUT_LIMIT / 2;
const DRAIN_READS: usize = 16;

#[derive(Default)]
pub(super) struct Output {
    bytes: Vec<u8>,
    dropped: u64,
    closed: bool,
}

impl Output {
    pub(super) fn read(&mut self, pipe: &mut impl Read) -> io::Result<()> {
        let mut buf = [0; 8192];
        for _ in 0..8 {
            match pipe.read(&mut buf) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(n) => self.keep(&buf[..n]),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    pub(super) fn drain(&mut self, pipe: &mut impl Read) -> io::Result<()> {
        (0..DRAIN_READS).try_for_each(|_| self.read(pipe))
    }

    fn keep(&mut self, read: &[u8]) {
        if self.bytes.len() + read.len() > HELD {
            let middle = START_KEPT..self.bytes.len() - END_LIMIT - char::MAX_LEN_UTF8;
            self.dropped += middle.len() as u64;
            self.bytes.drain(middle);
        }
        self.bytes.extend_from_slice(read);
    }

    pub(super) fn poll(&self, pipe: &impl AsRawFd) -> libc::pollfd {
        libc::pollfd {
            fd: if self.closed { -1 } else { pipe.as_raw_fd() },
            events: libc::POLLIN,
            revents: 0,
        }
    }

    pub(super) fn snapshot(&self) -> (String, u64) {
        if self.dropped == 0 {
            let text = String::from_utf8_lossy(&self.bytes);
            if text.len() <= OUTPUT_LIMIT {
                return (text.into_owned(), 0);
            }
        }
        let (first, mut text) = fitting(characters(&self.bytes[..START_KEPT]), START_LIMIT);
        let rest = if self.dropped == 0 {
            &self.bytes[first..]
        } else {
            whole_characters(&self.bytes[START_KEPT..])
        };
        let (last, end) = fitting(characters(rest).rev(), END_LIMIT);
        let left_out = self.dropped + (self.bytes.len() - first - last) as u64;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.extend(["[", &amount(left_out), " left out here]\n"]);
        text.extend(end.chars().rev());
        (text, left_out)
    }
}

fn characters(bytes: &[u8]) -> impl DoubleEndedIterator<Item = (usize, char)> {
    bytes.utf8_chunks().collect::<Vec<_>>().into_iter().flat_map(|chunk| {
        let broken = (!chunk.invalid().is_empty()).then_some((chunk.invalid().len(), char::REPLACEMENT_CHARACTER));
        chunk.valid().chars().map(|ch| (ch.len_utf8(), ch)).chain(broken)
    })
}

fn fitting(characters: impl Iterator<Item = (usize, char)>, limit: usize) -> (usize, String) {
    let mut text = String::new();
    let mut taken = 0;
    for (bytes, ch) in characters {
        if text.len() + ch.len_utf8() > limit {
            break;
        }
        taken += bytes;
        text.push(ch);
    }
    (taken, text)
}

fn whole_characters(bytes: &[u8]) -> &[u8] {
    let split = bytes.iter().take(char::MAX_LEN_UTF8 - 1);
    &bytes[split.take_while(|byte| **byte & 0xc0 == 0x80).count()..]
}

fn amount(bytes: u64) -> String {
    let digits = bytes.to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let noun = if bytes == 1 { "byte" } else { "bytes" };
    format!("{grouped} {noun}")
}

#[cfg(test)]
mod tests;
