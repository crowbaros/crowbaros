use crowbar_protocol::lever::{ProjectScriptRun, ProjectScriptStatus};
use std::io::{self, Read};
use std::os::fd::AsRawFd;

const OUTPUT_LIMIT: usize = 32 * 1024;
const AGENT_LIMIT: usize = 24_000;
const AGENT_FAILURE_LIMIT: usize = 9_500;
const AGENT_COMMAND_LIMIT: usize = 1_000;
const START_LIMIT: usize = OUTPUT_LIMIT / 4;
const MARKER_ROOM: usize = 64;
const END_LIMIT: usize = OUTPUT_LIMIT - START_LIMIT - MARKER_ROOM;
const START_KEPT: usize = START_LIMIT + char::MAX_LEN_UTF8;
const HELD: usize = OUTPUT_LIMIT + OUTPUT_LIMIT / 2;
const DRAIN_READS: usize = 16;

#[derive(Clone, Default)]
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

    fn within(&self, limit: usize, size: Size) -> (String, u64) {
        if self.dropped == 0 {
            let text = String::from_utf8_lossy(&self.bytes);
            if sized(&text, size) <= limit {
                return (text.into_owned(), 0);
            }
        }
        let start_limit = limit / 4;
        let end_limit = (limit - start_limit).saturating_sub(MARKER_ROOM);
        let start = &self.bytes[..START_KEPT.min(self.bytes.len())];
        let (first, mut text) = fitting(characters(start), start_limit, size);
        let rest = if self.dropped == 0 {
            &self.bytes[first..]
        } else {
            whole_characters(&self.bytes[START_KEPT..])
        };
        let (last, end) = fitting(characters(rest).rev(), end_limit, size);
        let left_out = self.dropped + (self.bytes.len() - first - last) as u64;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.extend(["[", &amount(left_out), " left out here]\n"]);
        text.extend(end.chars().rev());
        (text, left_out)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Printed {
    pub(super) stdout: Output,
    pub(super) stderr: Output,
}

impl Printed {
    pub(super) fn show(&self, run: &mut ProjectScriptRun) {
        self.show_within(run, [OUTPUT_LIMIT; 2], char::len_utf8);
    }

    pub(crate) fn for_agent(&self, mut run: ProjectScriptRun) -> ProjectScriptRun {
        let command = Output {
            bytes: run.command.into_bytes(),
            ..Output::default()
        };
        (run.command, _) = command.within(AGENT_COMMAND_LIMIT, encoded);
        run.stdout.clear();
        run.stderr.clear();
        let limit = agent_limit(run.status);
        let around = serde_json::to_vec(&run).map_or(limit, |json| json.len());
        let room = limit.saturating_sub(around);
        let [beside_out, beside_err] = [&self.stdout, &self.stderr].map(|output| {
            let (text, _) = output.within(room, encoded);
            room - sized(&text, encoded).min(room / 2)
        });
        self.show_within(&mut run, [beside_err, beside_out], encoded);
        run
    }

    fn show_within(&self, run: &mut ProjectScriptRun, [out, err]: [usize; 2], size: Size) {
        (run.stdout, run.stdout_omitted_bytes) = self.stdout.within(out, size);
        (run.stderr, run.stderr_omitted_bytes) = self.stderr.within(err, size);
        run.stdout_truncated = run.stdout_omitted_bytes > 0;
        run.stderr_truncated = run.stderr_omitted_bytes > 0;
    }
}

fn agent_limit(status: ProjectScriptStatus) -> usize {
    if status == ProjectScriptStatus::Succeeded {
        AGENT_LIMIT
    } else {
        AGENT_FAILURE_LIMIT
    }
}

type Size = fn(char) -> usize;

fn encoded(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

fn sized(text: &str, size: Size) -> usize {
    text.chars().map(size).sum()
}

fn characters(bytes: &[u8]) -> impl DoubleEndedIterator<Item = (usize, char)> {
    bytes.utf8_chunks().collect::<Vec<_>>().into_iter().flat_map(|chunk| {
        let broken = (!chunk.invalid().is_empty()).then_some((chunk.invalid().len(), char::REPLACEMENT_CHARACTER));
        chunk.valid().chars().map(|ch| (ch.len_utf8(), ch)).chain(broken)
    })
}

fn fitting(characters: impl Iterator<Item = (usize, char)>, limit: usize, size: Size) -> (usize, String) {
    let mut text = String::new();
    let mut taken = 0;
    let mut used = 0;
    for (bytes, ch) in characters {
        used += size(ch);
        if used > limit {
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
