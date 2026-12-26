// SPDX-License-Identifier: MIT
//! Keeps the command in a copy from starting before the first process of the
//! copy has given up what it set the copy up with.
//!
//! `bwrap` forks the command from that first process, and neither waits for
//! the other. Until the first process is done it has the command's
//! capabilities, no [`filter`](super::filter), and the system's own `/proc`
//! open, which the command could reach through `/proc/1/fd` to read about
//! every process of the machine.
//!
//! The last thing `bwrap` does before it becomes the command, after it loaded
//! the filter, is to write one byte to a pipe of its own, which it has when it
//! is given `--json-status-fd`. [`Hold::new`] fills that pipe, so the write
//! waits. [`Hold::settled`] tells when the first process is done: it drops its
//! capabilities, closes its files and loads the filter, in that order.
//! [`Hold::let_go`] takes out exactly what was put in, because `bwrap` counts
//! the bytes left to tell a command that ran from one that could not start.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const PAGE: [u8; 4096] = [0; 4096];
const GIVEN_UP: [&str; 4] = ["CapInh", "CapPrm", "CapEff", "CapAmb"];

pub(super) struct Hold {
    first: PathBuf,
    filters: u64,
    pipe: File,
    pages: usize,
}

impl Hold {
    /// Holds the command that `first`, the folder in `/proc` of a `bwrap` that
    /// waits for its filter, will start. `None` when it has no such pipe.
    pub(super) fn new(first: &Path) -> Option<Self> {
        let filters = filters(&fs::read_to_string(first.join("status")).ok()?)?;
        let mut pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(last_pipe(first)?)
            .ok()?;
        let mut pages = 0;
        loop {
            match pipe.write(&PAGE) {
                Ok(written) if written == PAGE.len() => pages += 1,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock && pages > 0 => break,
                _ => return None,
            }
        }
        Some(Self {
            first: first.to_owned(),
            filters,
            pipe,
            pages,
        })
    }

    pub(super) fn settled(&self) -> bool {
        fs::read_to_string(self.first.join("status")).is_ok_and(|status| settled(&status, self.filters))
    }

    pub(super) fn let_go(mut self) -> std::io::Result<()> {
        (0..self.pages).try_for_each(|_| self.pipe.read_exact(&mut [0; PAGE.len()]))
    }
}

fn last_pipe(process: &Path) -> Option<PathBuf> {
    let mut found = None;
    for entry in fs::read_dir(process.join("fd")).ok()? {
        let entry = entry.ok()?;
        let number: u32 = entry.file_name().to_str()?.parse().ok()?;
        let is_pipe = fs::read_link(entry.path())
            .ok()?
            .as_os_str()
            .as_encoded_bytes()
            .starts_with(b"pipe:");
        if number <= 2 || !is_pipe {
            continue;
        }
        let info = fs::read_to_string(process.join("fdinfo").join(entry.file_name())).ok()?;
        let flags = i32::from_str_radix(field(&info, "flags")?, 8).ok()?;
        if flags & libc::O_ACCMODE == libc::O_WRONLY && found.replace(entry.path()).is_some() {
            return None;
        }
    }
    found
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(found, value)| (found == name).then(|| value.trim()))
}

fn filters(status: &str) -> Option<u64> {
    field(status, "Seccomp_filters")?.parse().ok()
}

pub(super) fn settled(status: &str, filters_before: u64) -> bool {
    let none = |name| field(status, name).and_then(|held| u64::from_str_radix(held, 16).ok()) == Some(0);
    GIVEN_UP.into_iter().all(none) && filters(status).is_some_and(|filters| filters > filters_before)
}
