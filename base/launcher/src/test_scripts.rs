// SPDX-License-Identifier: MIT
//! Scripts that stand in for outside programs in this crate's tests.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes an executable script from a child `sh`, so the only descriptor
/// open for writing it lives in that child. Written from this process,
/// another test thread's fork could inherit the descriptor before its
/// exec, and running the script then fails with "Text file busy".
pub(crate) fn write_script(path: &Path, content: &str) {
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(content.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success(), "could not write {}", path.display());
}
