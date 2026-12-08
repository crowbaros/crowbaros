//! Whether Void's repositories carry a name, for a name with no recipe: a
//! person should use xbps for what Void carries. Asks `xbps-query` from
//! PATH, so the tests put a stand-in of their own first on it.

use std::process::{Command, Stdio};

pub(crate) enum Carried {
    Yes,
    No,
    Unknown(String),
}

pub(crate) fn carries(name: &str) -> Carried {
    let output = Command::new("xbps-query")
        .arg("-R")
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    match output {
        Err(e) => Carried::Unknown(format!("cannot run xbps-query: {e}")),
        Ok(out) if out.status.success() => Carried::Yes,
        // xbps-query exits with ENOENT when no repository has the package.
        Ok(out) if out.status.code() == Some(2) => Carried::No,
        Ok(out) => Carried::Unknown(format!(
            "xbps-query failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}
