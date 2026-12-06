//! The version an app reports, read from the app itself, and the version a
//! release's tag names, so the two can be compared.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// How long an app may take to print its version.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The first version number in the text: digits with at least one dot
/// between them, and any `-pre` or `+build` after: `0.172.0` in both
/// `codex-cli 0.172.0` and `rust-v0.172.0`.
pub fn number(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_digit() || (start > 0 && bytes[start - 1].is_ascii_digit()) {
            start += 1;
            continue;
        }
        let mut end = start;
        let mut dots = 0;
        while end < bytes.len() {
            if bytes[end].is_ascii_digit() {
                end += 1;
            } else if bytes[end] == b'.' && end + 1 < bytes.len() && bytes[end + 1].is_ascii_digit() {
                dots += 1;
                end += 1;
            } else {
                break;
            }
        }
        if dots > 0 {
            if end < bytes.len() && matches!(bytes[end], b'-' | b'+' | b'~') {
                let tail = end + 1;
                let mut more = tail;
                while more < bytes.len() && (bytes[more].is_ascii_alphanumeric() || b".-+~".contains(&bytes[more])) {
                    more += 1;
                }
                if more > tail {
                    end = more;
                }
            }
            return Some(text[start..end].trim_end_matches(['.', '-', '+', '~']));
        }
        start = end.max(start + 1);
    }
    None
}

/// What the app prints when asked its version: the first line it writes.
pub fn reported(program: &Path, args: &[String]) -> Result<String, String> {
    reported_within(program, args, TIMEOUT)
}

/// The same, given at most `timeout`. The app runs in a process group of
/// its own, so a process it leaves behind holding its output is stopped
/// with it, and the wait ends.
fn reported_within(program: &Path, args: &[String], timeout: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new(program);
    command
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The app may have been written a moment ago, by the install.
    let child =
        crate::vendor_apps::exec::spawn(&mut command).map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    let pid = child.id();
    let (send, receive) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let _ = send.send(child.wait_with_output());
    });
    let output = match receive.recv_timeout(timeout) {
        Ok(output) => output.map_err(|e| e.to_string())?,
        Err(_) => {
            // SAFETY: kill(2) on the process group the child leads, which
            // Linux gives no new process while any process is still in it.
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
            // The waiting thread ends once the group's pipes close; it is
            // not waited for, in case a process left the group.
            drop(waiter);
            return Err(format!(
                "{} did not say its version in {} seconds",
                program.display(),
                timeout.as_secs()
            ));
        }
    };
    let _ = waiter.join();
    let first = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(String::from)
    };
    match (
        output.status.success(),
        first(&output.stdout).or_else(|| first(&output.stderr)),
    ) {
        (true, Some(line)) => Ok(line),
        (true, None) => Err(format!("{} printed no version", program.display())),
        (false, line) => Err(format!(
            "{} failed ({}){}",
            program.display(),
            output.status,
            line.map(|l| format!(": {l}")).unwrap_or_default()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_is_found_in_what_an_app_says_and_in_a_tag() {
        assert_eq!(number("codex-cli 0.172.0"), Some("0.172.0"));
        assert_eq!(number("rust-v0.172.0"), Some("0.172.0"));
        assert_eq!(number("v1.2.3-beta.1 (abc)"), Some("1.2.3-beta.1"));
        assert_eq!(number("1.10.0~rc1"), Some("1.10.0~rc1"));
        assert_eq!(number("2.0.31 (Claude Code)"), Some("2.0.31"));
        assert_eq!(number("tool 3 build 4.5"), Some("4.5"));
        assert_eq!(number("release 7."), None);
        assert_eq!(number("no number"), None);
    }

    #[test]
    fn the_version_is_the_first_line_the_app_prints() {
        let args = ["-c".to_string(), "echo; echo 'tool 1.2.3'; echo more".to_string()];
        assert_eq!(reported(Path::new("/bin/sh"), &args).unwrap(), "tool 1.2.3");
        let failing = ["-c".to_string(), "echo broken >&2; exit 3".to_string()];
        assert!(reported(Path::new("/bin/sh"), &failing).unwrap_err().contains("broken"));
        assert!(reported(Path::new("/nonexistent/app"), &[]).is_err());
    }

    #[test]
    fn an_app_that_leaves_a_process_holding_its_output_is_stopped_in_time() {
        let start = std::time::Instant::now();
        let args = ["-c".to_string(), "sleep 60 & sleep 60".to_string()];
        let error = reported_within(Path::new("/bin/sh"), &args, Duration::from_secs(1)).unwrap_err();
        assert!(error.contains("did not say its version"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
