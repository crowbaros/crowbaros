//! The version an app reports, read from the app itself, and the version a
//! release's tag names, so the two can be compared.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How long an app may take to print its version.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The first version number in the text: digits with at least one dot
/// between them, and any `-pre` or `+build` after: `0.172.0` in both
/// `codex-cli 0.172.0` and `rust-v0.172.0`.
pub(crate) fn number(text: &str) -> Option<&str> {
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

/// What the app prints when asked its version: the first line that holds a
/// version number, on its output or else on its errors, or the first of all
/// where none does, without a `Warning: ` before it.
pub(crate) fn reported(program: &Path, args: &[String], env: &BTreeMap<String, String>) -> Result<String, String> {
    reported_within(program, args, env, TIMEOUT)
}

/// The same, given at most `timeout`. The app runs in a process group of
/// its own, so a process it leaves behind holding its output is stopped
/// with it, and the wait ends.
fn reported_within(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    timeout: Duration,
) -> Result<String, String> {
    // The app may have been written a moment ago, by the install.
    let output = crate::exec::output_within(Command::new(program).args(args).envs(env), timeout)
        .map_err(|e| format!("cannot run {}: {e}", program.display()))?
        .ok_or_else(|| {
            format!(
                "{} did not say its version in {} seconds",
                program.display(),
                timeout.as_secs()
            )
        })?;
    let first = |wanted: fn(&str) -> bool| {
        [&output.stdout, &output.stderr].into_iter().find_map(|bytes| {
            let text = String::from_utf8_lossy(bytes);
            let line = text.lines().map(str::trim).find(|line| wanted(line))?;
            Some(line.strip_prefix("Warning: ").unwrap_or(line).to_string())
        })
    };
    let line = first(|line| number(line).is_some()).or_else(|| first(|line| !line.is_empty()));
    match (output.status.success(), line) {
        (true, Some(line)) => Ok(line),
        (true, None) => Err(format!("{} printed no version", program.display())),
        (false, line) => Err(format!(
            "{} failed ({}){}",
            program.display(),
            output.status,
            line.map_or_default(|l| format!(": {l}"))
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
    fn the_version_is_the_first_line_with_a_number_or_the_first_of_all() {
        let args = ["-c".to_string(), "echo; echo 'tool 1.2.3'; echo more".to_string()];
        assert_eq!(
            reported(Path::new("/bin/sh"), &args, &BTreeMap::new()).unwrap(),
            "tool 1.2.3"
        );
        let warned = [
            "-c".to_string(),
            "echo 'Warning: no server'; echo 'Warning: version is 0.40.26'".to_string(),
        ];
        assert_eq!(
            reported(Path::new("/bin/sh"), &warned, &BTreeMap::new()).unwrap(),
            "version is 0.40.26"
        );
        let beside = [
            "-c".to_string(),
            "echo 'loading settings'; echo 'tool 1.2.3' >&2".to_string(),
        ];
        assert_eq!(
            reported(Path::new("/bin/sh"), &beside, &BTreeMap::new()).unwrap(),
            "tool 1.2.3"
        );
        let both = ["-c".to_string(), "echo 'lib 9.9' >&2; echo 'tool 1.2.3'".to_string()];
        assert_eq!(
            reported(Path::new("/bin/sh"), &both, &BTreeMap::new()).unwrap(),
            "tool 1.2.3"
        );
        let none = ["-c".to_string(), "echo tool; echo more; echo other >&2".to_string()];
        assert_eq!(reported(Path::new("/bin/sh"), &none, &BTreeMap::new()).unwrap(), "tool");
        let failing = ["-c".to_string(), "echo broken >&2; exit 3".to_string()];
        assert!(
            reported(Path::new("/bin/sh"), &failing, &BTreeMap::new())
                .unwrap_err()
                .contains("broken")
        );
        assert!(reported(Path::new("/nonexistent/app"), &[], &BTreeMap::new()).is_err());
    }

    #[test]
    fn an_app_that_leaves_a_process_holding_its_output_is_stopped_in_time() {
        let start = std::time::Instant::now();
        let args = ["-c".to_string(), "sleep 60 & sleep 60".to_string()];
        let error = reported_within(Path::new("/bin/sh"), &args, &BTreeMap::new(), Duration::from_secs(1)).unwrap_err();
        assert!(error.contains("did not say its version"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
