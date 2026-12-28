// SPDX-License-Identifier: MIT

use smol::{
    Timer, future,
    io::{AsyncRead, AsyncReadExt},
    process::{Command, Stdio},
};
use std::{io, path::Path, time::Duration};

const INSTALL: &str = "Install Tailscale in Software, then sign in.";
const UNAVAILABLE: &str = "Tailscale did not respond. Check that tailscaled is running and try again.";
const FAILED: &str = "Tailscale could not apply the request. Check tailscale status and tailscale serve status.";
pub(super) const OPERATOR: &str = "This account needs Tailscale operator permission. Ask an administrator to run tailscale set --operator=<your-login>.";

pub(super) fn run(args: &[&str]) -> Result<Vec<u8>, String> {
    let program = if Path::new("/usr/bin/tailscale").is_file() {
        "/usr/bin/tailscale"
    } else {
        "/usr/local/bin/tailscale"
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => INSTALL,
            io::ErrorKind::PermissionDenied => "Cannot run Tailscale. Check the program permissions.",
            _ => UNAVAILABLE,
        })?;
    let collect = async {
        let (stdout, stderr) = future::try_zip(
            bounded(child.stdout.take(), 1024 * 1024),
            bounded(child.stderr.take(), 16 * 1024),
        )
        .await?;
        if child.status().await.map_err(|_| UNAVAILABLE)?.success() {
            Ok(stdout)
        } else {
            Err(failure(&stderr))
        }
    };
    smol::block_on(future::or(collect, async {
        Timer::after(Duration::from_secs(4)).await;
        Err(UNAVAILABLE)
    }))
    .map_err(String::from)
}

async fn bounded(pipe: Option<impl AsyncRead + Unpin>, limit: u64) -> Result<Vec<u8>, &'static str> {
    let mut data = Vec::new();
    let size = pipe
        .ok_or(UNAVAILABLE)?
        .take(limit + 1)
        .read_to_end(&mut data)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if size as u64 > limit {
        return Err("Tailscale returned too much data. Check tailscale status and tailscale serve status.");
    }
    Ok(data)
}

fn failure(stderr: &[u8]) -> &'static str {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if message.contains("requires root") || message.contains("must be root") {
        "Tailscale Serve also shares files or a Unix socket. Ask an administrator to review those routes."
    } else if message.contains("access denied")
        || message.contains("permission denied")
        || message.contains("--operator")
        || message.contains("serve config denied")
    {
        OPERATOR
    } else if message.contains("tailscaled") {
        UNAVAILABLE
    } else {
        FAILED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smol::io::Cursor;

    #[test]
    fn command_errors_never_echo_private_output() {
        assert_eq!(failure(b"Access denied: serve config access denied\nprivate"), OPERATOR);
        assert_eq!(failure(b"cannot reach tailscaled: private"), UNAVAILABLE);
        assert_eq!(failure(b"private"), FAILED);
    }

    #[test]
    fn partial_output_over_the_limit_is_not_accepted() {
        for length in 0..=32 {
            let bytes = vec![42; length];
            let output = smol::block_on(bounded(Some(Cursor::new(&bytes)), 16));
            assert_eq!(output.ok(), (length <= 16).then_some(bytes));
        }
    }
}
