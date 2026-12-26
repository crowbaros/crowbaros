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
//!
//! `bwrap` counts the bytes left in the pipe to tell a command that ran from
//! one that could not start, so [`Hold::let_go`] takes out exactly what was put
//! in. It does so in one read of a pipe of one page: after a part of it, the
//! command could run to its end and `bwrap` count what is left of the rest.

use rustix::pipe::fcntl_setpipe_size;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const PAGE: [u8; 4096] = [0; 4096];
const GIVEN_UP: [&str; 4] = ["CapInh", "CapPrm", "CapEff", "CapAmb"];

pub(super) struct Hold {
    first: PathBuf,
    filters: u64,
    pipe: File,
}

impl Hold {
    /// Holds the command that `first`, the folder in `/proc` of a `bwrap` that
    /// waits for its filter, will start. `None` when it has no such pipe.
    pub(super) fn new(first: &Path) -> Option<Self> {
        let filters = filters(&fs::read_to_string(first.join("status")).ok()?)?;
        let pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(last_pipe(first)?)
            .ok()?;
        fill(&pipe)?;
        Some(Self {
            first: first.to_owned(),
            filters,
            pipe,
        })
    }

    pub(super) fn settled(&self) -> bool {
        fs::read_to_string(self.first.join("status")).is_ok_and(|status| settled(&status, self.filters))
    }

    pub(super) fn let_go(mut self) -> std::io::Result<()> {
        self.pipe.read_exact(&mut [0; PAGE.len()])
    }
}

pub(super) fn fill(mut pipe: &File) -> Option<()> {
    let holds = fcntl_setpipe_size(pipe, PAGE.len()).ok()?;
    (holds == PAGE.len() && pipe.write(&PAGE).ok()? == PAGE.len()).then_some(())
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

pub(super) fn filters(status: &str) -> Option<u64> {
    field(status, "Seccomp_filters")?.parse().ok()
}

pub(super) fn settled(status: &str, filters_before: u64) -> bool {
    let none = |name| field(status, name).and_then(|held| u64::from_str_radix(held, 16).ok()) == Some(0);
    GIVEN_UP.into_iter().all(none) && filters(status).is_some_and(|filters| filters > filters_before)
}
