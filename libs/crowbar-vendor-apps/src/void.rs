//! Whether Void's repositories carry a name, for a name with no recipe: a
//! person should use xbps for what Void carries. Asks `xbps-query` from
//! PATH, so the tests put a stand-in of their own first on it.

use std::process::{Command, Output, Stdio};

use crowbar_actions::software::XBPS_QUERY_NAME;

pub(crate) enum Carried {
    Yes,
    No,
    Unknown(String),
}

fn repository_query(name: &str) -> Command {
    let mut command = Command::new(XBPS_QUERY_NAME);
    command
        .arg("-R")
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command
}

fn cannot_run(e: &std::io::Error) -> String {
    format!("cannot run {XBPS_QUERY_NAME}: {e}")
}

fn query_failed(out: &Output) -> String {
    format!(
        "{XBPS_QUERY_NAME} failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

pub(crate) fn carries(name: &str) -> Carried {
    match repository_query(name).output() {
        Err(e) => Carried::Unknown(cannot_run(&e)),
        Ok(out) if out.status.success() => Carried::Yes,
        // xbps-query exits with ENOENT when no repository has the package.
        Ok(out) if out.status.code() == Some(2) => Carried::No,
        Ok(out) => Carried::Unknown(query_failed(&out)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn ended(status: i32, stderr: &[u8]) -> Output {
        Output {
            status: ExitStatus::from_raw(status),
            stdout: Vec::new(),
            stderr: stderr.to_vec(),
        }
    }

    #[test]
    fn the_repositories_are_asked_with_xbps_query_from_the_path() {
        let command = repository_query("restic");
        assert_eq!(command.get_program(), "xbps-query");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["-R", "restic"]);
        assert_eq!(command.get_envs().count(), 0);
    }

    #[test]
    fn a_query_that_fails_is_worded_with_the_programs_name() {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(cannot_run(&missing), "cannot run xbps-query: entity not found");
        assert_eq!(
            cannot_run(&std::io::Error::other("no room")),
            "cannot run xbps-query: no room"
        );
        assert_eq!(
            query_failed(&ended(1 << 8, b"  ERROR: failed to fetch\n")),
            "xbps-query failed (exit status: 1): ERROR: failed to fetch"
        );
        assert_eq!(
            query_failed(&ended(9, b"")),
            "xbps-query failed (signal: 9 (SIGKILL)): "
        );
    }
}
