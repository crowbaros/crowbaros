//! `crowbar-log-limit DIRECTORY`: runs svlogd on a desktop service's log
//! directory and hands it the service's output, less the repeats of a flood.
//!
//! svlogd bounds what a log keeps and not what is written to it, so a program
//! that logs without end wears the disk and rotates away what came before.
//! Lines are of one kind when they differ only in the words that hold a digit.
//! Each kind may come in a burst and then slowly, and so may the whole log.
//! What is dropped is counted, and the log says so.

use std::collections::HashMap;
use std::io::{self, BufWriter, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

const SVLOGD: &str = "svlogd";
const KIND_BURST: u32 = 500;
const KIND_EVERY: Duration = Duration::from_secs(1);
const LOG_BURST: u32 = 1024 * 1024;
const LOG_BYTES_A_SECOND: u32 = 16 * 1024;
const KINDS: usize = 128;
const KIND_READS: usize = 256;
const SAY_EVERY: Duration = Duration::from_secs(10);
const LONGEST: usize = 8 * 1024;
const SAMPLE: usize = 200;

fn bytes(count: u32) -> Duration {
    Duration::from_secs(1) * count / LOG_BYTES_A_SECOND
}

/// An allowance that is spent at once up to its burst and comes back with time.
#[derive(Default)]
struct Budget {
    spent_until: Duration,
}

impl Budget {
    fn after(&self, cost: Duration, burst: Duration, now: Duration) -> Option<Duration> {
        let after = self.spent_until.max(now) + cost;
        (after.saturating_sub(now) <= burst).then_some(after)
    }

    fn whole(&self, now: Duration) -> bool {
        self.spent_until <= now
    }
}

#[derive(Default)]
struct Kind {
    budget: Budget,
    dropped: u64,
    sample: Vec<u8>,
}

/// What a line says without the words that hold a digit, such as a time, a
/// count or an ID.
fn kind(line: &[u8]) -> Vec<u8> {
    let read = &line[..line.len().min(KIND_READS)];
    let mut kind = Vec::with_capacity(read.len());
    for part in read.chunk_by(|a, b| a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric()) {
        if part.iter().any(u8::is_ascii_digit) {
            kind.push(b'0');
        } else {
            kind.extend_from_slice(part);
        }
    }
    kind
}

#[derive(Default)]
struct Limit {
    log: Budget,
    kinds: HashMap<Vec<u8>, Kind>,
    said: Option<Duration>,
}

impl Limit {
    /// Whether `line` goes to the log. One that does not is counted.
    fn keeps(&mut self, line: &[u8], now: Duration) -> bool {
        let mut key = kind(line);
        if !self.kinds.contains_key(&key) && self.kinds.len() >= KINDS {
            self.kinds.retain(|_, k| k.dropped > 0 || !k.budget.whole(now));
            if self.kinds.len() >= KINDS {
                key.clear();
            }
        }
        let kind = self.kinds.entry(key).or_default();
        let of_kind = kind.budget.after(KIND_EVERY, KIND_EVERY * KIND_BURST, now);
        let size = u32::try_from(line.len()).unwrap_or(u32::MAX);
        let of_log = self.log.after(bytes(size), bytes(LOG_BURST), now);
        if let (Some(of_kind), Some(of_log)) = (of_kind, of_log) {
            kind.budget.spent_until = of_kind;
            self.log.spent_until = of_log;
            return true;
        }
        if kind.dropped == 0 {
            kind.sample = line[..line.len().min(SAMPLE)].trim_ascii_end().to_vec();
        }
        kind.dropped += 1;
        false
    }

    /// When the log should next say what was dropped, if anything was.
    fn says_at(&self) -> Option<Duration> {
        self.kinds
            .values()
            .any(|k| k.dropped > 0)
            .then(|| self.said.map_or(Duration::ZERO, |said| said + SAY_EVERY))
    }

    /// A line for each kind that lost some since the log last said so.
    fn say(&mut self, now: Duration) -> Vec<u8> {
        self.said = Some(now);
        let mut said = Vec::new();
        for kind in self.kinds.values_mut().filter(|k| k.dropped > 0) {
            said.extend_from_slice(format!("crowbar-log-limit: dropped {} more like: ", kind.dropped).as_bytes());
            said.append(&mut kind.sample);
            said.push(b'\n');
            kind.dropped = 0;
        }
        said
    }
}

/// Takes the lines that are whole, or already too long to wait for, off the front of `held`.
fn take_lines(held: &mut Vec<u8>, mut line: impl FnMut(&[u8])) {
    let mut rest = held.as_slice();
    loop {
        let reach = &rest[..rest.len().min(LONGEST)];
        let end = match reach.iter().position(|b| *b == b'\n') {
            Some(at) => at + 1,
            None if reach.len() == LONGEST => LONGEST,
            None => break,
        };
        line(&rest[..end]);
        rest = &rest[end..];
    }
    let left = rest.len();
    held.drain(..held.len() - left);
}

fn write_line(output: &mut impl Write, line: &[u8]) -> io::Result<()> {
    output.write_all(line)?;
    if line.ends_with(b"\n") {
        Ok(())
    } else {
        output.write_all(b"\n")
    }
}

/// Carries what arrives to `output` until the service's end of it closes.
fn carry(arrivals: &Receiver<Vec<u8>>, output: impl Write) -> io::Result<()> {
    let mut output = BufWriter::new(output);
    let mut limit = Limit::default();
    let mut held = Vec::new();
    let started = Instant::now();
    loop {
        let arrived = match limit.says_at() {
            Some(at) => arrivals.recv_timeout(at.saturating_sub(started.elapsed())),
            None => arrivals.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let now = started.elapsed();
        let ended = arrived == Err(RecvTimeoutError::Disconnected);
        let mut kept = Vec::new();
        let mut take = |line: &[u8]| {
            if limit.keeps(line, now) {
                kept.push(line.to_vec());
            }
        };
        if let Ok(mut chunk) = arrived {
            held.append(&mut chunk);
            take_lines(&mut held, &mut take);
        }
        if ended && !held.is_empty() {
            take(&held);
        }
        for line in kept {
            write_line(&mut output, &line)?;
        }
        if limit.says_at().is_some_and(|at| ended || at <= now) {
            output.write_all(&limit.say(now))?;
        }
        output.flush()?;
        if ended {
            return Ok(());
        }
    }
}

fn arrivals(mut input: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (sender, receiver) = sync_channel(4);
    std::thread::spawn(move || {
        let mut chunk = vec![0; 64 * 1024];
        loop {
            match input.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if sender.send(chunk[..read].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
    receiver
}

/// `crowbar-log-limit`, as each desktop service's log service starts it.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
    let [directory] = args else {
        return Err("usage: crowbar-log-limit DIRECTORY".into());
    };
    let failed = |e: io::Error| format!("{SVLOGD}: {e}");
    let mut logger = Command::new(SVLOGD)
        .args(["-tt", directory])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let carried = match logger.stdin.take() {
        Some(input) => carry(&arrivals(io::stdin()), input),
        None => Err(io::ErrorKind::BrokenPipe.into()),
    };
    let ended = logger.wait().map_err(failed)?;
    carried.map_err(failed)?;
    if ended.success() {
        Ok(())
    } else {
        Err(format!("{SVLOGD}: {ended}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn log(input: &[u8]) -> Vec<String> {
        let mut output = Vec::new();
        carry(&arrivals(io::Cursor::new(input.to_vec())), &mut output).unwrap();
        String::from_utf8(output).unwrap().lines().map(Into::into).collect()
    }

    fn dropped(lines: &[String]) -> usize {
        lines
            .iter()
            .filter_map(|line| line.strip_prefix("crowbar-log-limit: dropped "))
            .map(|line| line.split(' ').next().unwrap().parse::<usize>().unwrap())
            .sum()
    }

    #[test]
    fn a_flood_is_cut_and_counted_and_the_lines_around_it_are_kept() {
        let mut input = b"before\n".to_vec();
        for n in 0..100_000 {
            writeln!(
                input,
                "[2026-12-24T19:10:{:02}Z ERROR] Protocol error 0 on wp_viewport@{n}",
                n % 60
            )
            .unwrap();
        }
        input.extend_from_slice(b"SHELL exits\n");
        let lines = log(&input);
        assert_eq!(lines[0], "before");
        assert!(lines.iter().any(|line| line == "SHELL exits"));
        let kept = lines.iter().filter(|line| line.starts_with('[')).count();
        assert!((500..600).contains(&kept), "{kept}");
        assert_eq!(kept + dropped(&lines), 100_000);
        assert!(lines.iter().any(|line| line.contains("more like: [2026-12-24T19:10:")));
    }

    #[test]
    fn a_line_with_no_end_is_cut_to_pieces_and_one_left_at_the_end_is_kept() {
        let long = "x".repeat(LONGEST + 5);
        assert_eq!(log(long.as_bytes()), ["x".repeat(LONGEST), "x".repeat(5)]);
        assert_eq!(log(b"one\n\ntwo"), ["one", "", "two"]);
    }

    #[test]
    fn what_was_dropped_is_said_at_once_and_then_every_ten_seconds() {
        let mut limit = Limit::default();
        let at = Duration::from_secs;
        while limit.keeps(b"again\n", at(1)) {}
        assert_eq!(limit.says_at(), Some(at(0)));
        assert_eq!(limit.say(at(1)), b"crowbar-log-limit: dropped 1 more like: again\n");
        assert_eq!(limit.says_at(), None);
        assert!(!limit.keeps(b"again\n", at(1)));
        assert_eq!(limit.says_at(), Some(at(11)));
    }

    proptest! {
        #[test]
        fn ordinary_lines_pass_unchanged_and_in_order(
            lines in prop::collection::vec("[ -~]{0,80}", 0..KIND_BURST as usize),
        ) {
            let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
            prop_assert_eq!(log(input.as_bytes()), lines);
        }

        #[test]
        fn no_kind_and_no_log_goes_over_its_limit_and_every_line_is_kept_or_counted(
            arrivals in prop::collection::vec((0..2_000_u64, 0..300_usize, 1..4_000_usize), 1..3_000),
        ) {
            let (mut limit, mut now) = (Limit::default(), Duration::ZERO);
            let mut kept = HashMap::<usize, u32>::new();
            let (mut size, mut said) = (0, Vec::new());
            for (wait, name, length) in &arrivals {
                now += Duration::from_millis(*wait / 20);
                let mut line: Vec<u8> = "z".repeat(name + 1).into_bytes();
                line.extend(" 7".repeat(length / 2).into_bytes());
                line.push(b'\n');
                if limit.keeps(&line, now) {
                    *kept.entry(*name).or_default() += 1;
                    size += line.len() as u64;
                }
                if limit.says_at().is_some_and(|at| at <= now) {
                    said.extend(limit.say(now));
                }
                prop_assert!(limit.kinds.len() <= KINDS + 1);
            }
            said.extend(limit.say(now));
            let seconds = now.as_secs() + 1;
            prop_assert!(size <= u64::from(LOG_BURST) + seconds * u64::from(LOG_BYTES_A_SECOND));
            prop_assert!(kept.values().all(|kept| u64::from(*kept) <= u64::from(KIND_BURST) + seconds));
            let said: Vec<String> = String::from_utf8(said).unwrap().lines().map(Into::into).collect();
            prop_assert_eq!(kept.values().sum::<u32>() as usize + dropped(&said), arrivals.len());
        }
    }
}
