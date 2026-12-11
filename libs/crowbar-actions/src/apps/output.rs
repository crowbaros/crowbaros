//! The apps' output: the pipe every app the person or a thread starts writes
//! into, which runsv keeps for Base's `crowbar-apps` service and hands to
//! svlogd, and the log svlogd keeps of it, where the reason a launch failed is
//! read back.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

/// Where an app's output goes: Base's `crowbar-apps` service links it to its
/// own output, the pipe runsv keeps open for svlogd, so an app writing to it
/// outlives a restart of the service.
pub const APPS_OUTPUT: &str = "/run/crowbar-apps-output";
/// The log svlogd keeps of the apps' output, rotated as each desktop
/// service's is. The person reads it.
pub const APPS_LOG: &str = "/var/log/crowbar-apps/current";
/// How long a failed launch waits for `gio`'s reason to reach the apps' log.
pub const DIAGNOSTIC_WAIT: Duration = Duration::from_millis(500);
/// Most bytes of each log file read back for `gio`'s reason a launch failed.
const MAX_DIAGNOSTIC_SCAN_BYTES: u64 = 4096;
/// Longest reason a failed launch reports.
const MAX_DIAGNOSTIC_BYTES: usize = 256;

/// Opens `path` for an app's standard output and error: the apps' pipe, or a
/// plain file. None when it cannot be opened, or is a pipe nothing reads, so
/// opening it never waits. The app gets a blocking descriptor, as it would
/// from a terminal.
pub fn open_apps_output(path: &Path) -> Option<File> {
    let file = OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let flags = fcntl_getfl(&file).ok()?;
    fcntl_setfl(&file, flags.difference(OFlags::NONBLOCK)).ok()?;
    Some(file)
}

/// Where the apps' log ended before a launch, so that what `gio` writes after
/// it can be told from what was there.
pub struct LogMark {
    path: PathBuf,
    kept: Option<File>,
}

impl LogMark {
    /// Marks the end of the log at `path` as it is now.
    pub fn now(path: &Path) -> Self {
        let kept = File::open(path)
            .and_then(|mut file| file.seek(SeekFrom::End(0)).map(|_| file))
            .ok();
        Self {
            path: path.to_path_buf(),
            kept,
        }
    }

    /// The bounded line `gio` wrote to the log after this mark, waiting up to
    /// `wait` for it to arrive. Running apps write to the same log, so no
    /// other line counts. Where svlogd has started a new file since the mark,
    /// the one marked is read to its end, then the new one from its start.
    pub fn launch_diagnostic(mut self, wait: Duration) -> Option<String> {
        let deadline = Instant::now() + wait;
        let mut marked = Vec::new();
        let mut newer: Option<(File, Vec<u8>)> = None;
        loop {
            if let Some(file) = self.kept.as_mut() {
                read_more(file, &mut marked);
            }
            if newer.is_none() && self.rotated() {
                newer = File::open(&self.path).ok().map(|file| (file, Vec::new()));
            }
            if let Some((file, read)) = newer.as_mut() {
                read_more(file, read);
            }
            let found = gio_line(&marked).or_else(|| newer.as_ref().and_then(|(_, read)| gio_line(read)));
            if found.is_some() || Instant::now() >= deadline {
                return found;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn rotated(&self) -> bool {
        let Ok(now) = fs::metadata(&self.path) else {
            return false;
        };
        self.kept
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .is_none_or(|kept| (kept.dev(), kept.ino()) != (now.dev(), now.ino()))
    }
}

fn read_more(file: &mut File, read: &mut Vec<u8>) {
    let room = MAX_DIAGNOSTIC_SCAN_BYTES.saturating_sub(read.len() as u64);
    let _ = file.take(room).read_to_end(read);
}

fn gio_line(bytes: &[u8]) -> Option<String> {
    let whole = &bytes[..bytes.iter().rposition(|&b| b == b'\n').map_or(0, |end| end + 1)];
    let text = String::from_utf8_lossy(whole);
    let chosen = text
        .lines()
        .filter_map(|line| {
            let line = without_stamp(line.trim());
            line.find("gio:").map(|at| &line[at..])
        })
        .next()?;
    let cleaned: String = chosen.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(MAX_DIAGNOSTIC_BYTES);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_string())
}

/// `line` without the time `svlogd -tt` starts it with
/// (`2026-12-11_10:20:30.12345 `).
fn without_stamp(line: &str) -> &str {
    let Some((stamp, rest)) = line.split_once(' ') else {
        return line;
    };
    let shape = stamp.bytes().enumerate().all(|(at, byte)| match at {
        4 | 7 => byte == b'-',
        10 => byte == b'_',
        13 | 16 => byte == b':',
        19 => byte == b'.',
        _ => byte.is_ascii_digit(),
    });
    if stamp.len() > 20 && shape {
        rest.trim_start()
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn append(path: &Path, text: &str) {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    #[test]
    fn only_what_gio_wrote_after_the_mark_is_its_reason_with_or_without_svlogds_time() {
        let dir = temp_dir();
        let log = dir.path().join("current");
        append(&log, "2026-12-11_10:00:00.00001 gio: an earlier failure\n");
        let mark = LogMark::now(&log);
        append(
            &log,
            "2026-12-11_10:00:01.12345 an app writing\n2026-12-11_10:00:01.12346 gio: file:///x: No such file\n",
        );
        assert_eq!(
            mark.launch_diagnostic(Duration::ZERO).as_deref(),
            Some("gio: file:///x: No such file")
        );

        let mark = LogMark::now(&log);
        append(&log, "gio: plain\n");
        assert_eq!(mark.launch_diagnostic(Duration::ZERO).as_deref(), Some("gio: plain"));

        let mark = LogMark::now(&log);
        append(&log, "2026-12-11_10:00:02.00001 an app wrote no newline gio: joined\n");
        assert_eq!(mark.launch_diagnostic(Duration::ZERO).as_deref(), Some("gio: joined"));
    }

    #[test]
    fn a_reason_svlogd_put_in_a_new_file_is_still_found() {
        let dir = temp_dir();
        let log = dir.path().join("current");
        append(&log, "2026-12-11_10:00:00.00001 before\n");
        let mark = LogMark::now(&log);
        append(&log, "2026-12-11_10:00:01.00001 an app writing\n");
        fs::rename(&log, dir.path().join("@400000006759a1b2.s")).unwrap();
        append(&log, "2026-12-11_10:00:02.00001 gio: in the new file\n");

        assert_eq!(
            mark.launch_diagnostic(Duration::ZERO).as_deref(),
            Some("gio: in the new file")
        );
    }

    #[test]
    fn a_reason_still_on_its_way_is_waited_for_and_a_half_line_is_not_read() {
        let dir = temp_dir();
        let log = dir.path().join("current");
        append(&log, "");
        let mark = LogMark::now(&log);
        append(&log, "gio: half");
        let late = log.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            append(&late, " and the rest\n");
        });

        assert_eq!(
            mark.launch_diagnostic(Duration::from_secs(5)).as_deref(),
            Some("gio: half and the rest")
        );
        writer.join().unwrap();
        assert_eq!(LogMark::now(&log).launch_diagnostic(Duration::ZERO), None);
    }

    #[test]
    fn a_log_that_did_not_exist_at_the_mark_is_read_from_its_start() {
        let dir = temp_dir();
        let log = dir.path().join("current");
        let mark = LogMark::now(&log);
        append(&log, "gio: first\n");
        assert_eq!(mark.launch_diagnostic(Duration::ZERO).as_deref(), Some("gio: first"));
    }

    #[test]
    fn an_app_writing_through_the_link_keeps_writing_after_the_process_that_made_it_ends() {
        let dir = temp_dir();
        let (read, write) = rustix::pipe::pipe().unwrap();
        let mut holder = std::process::Command::new("sleep")
            .arg("30")
            .stdout(write)
            .spawn()
            .unwrap();
        let link = dir.path().join("output");
        std::os::unix::fs::symlink(format!("/proc/{}/fd/1", holder.id()), &link).unwrap();

        let mut output = open_apps_output(&link).unwrap();
        output.write_all(b"before\n").unwrap();
        holder.kill().unwrap();
        holder.wait().unwrap();
        output.write_all(b"after\n").unwrap();
        drop(output);

        let mut got = String::new();
        File::from(read).read_to_string(&mut got).unwrap();
        assert_eq!(got, "before\nafter\n");
        assert!(
            open_apps_output(&link).is_none(),
            "a link to an ended process names nothing"
        );
    }

    #[test]
    fn a_pipe_nothing_reads_is_not_opened_and_one_that_is_read_is_handed_on_blocking() {
        let dir = temp_dir();
        let fifo = dir.path().join("output");
        rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::from_raw_mode(0o600)).unwrap();
        assert!(
            open_apps_output(&fifo).is_none(),
            "opening a pipe nothing reads must not wait"
        );

        let reader = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)
            .unwrap();
        let mut output = open_apps_output(&fifo).unwrap();
        assert!(!fcntl_getfl(&output).unwrap().contains(OFlags::NONBLOCK));
        output.write_all(b"an app writing\n").unwrap();
        let mut read = String::new();
        (&reader).read_to_string(&mut read).ok();
        assert_eq!(read, "an app writing\n");

        let file = dir.path().join("apps.log");
        append(&file, "before\n");
        open_apps_output(&file).unwrap().write_all(b"after\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "before\nafter\n");
    }
}
