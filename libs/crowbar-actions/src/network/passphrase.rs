// SPDX-License-Identifier: MIT
//! Where the passphrase for a network comes from, and the rule it must meet.
//!
//! This library holds a passphrase only in a [`Secret`], and no message here
//! says anything of what one holds.

use crate::error::ActionError;
use crowbar_ipc::secret::Secret;
use rustix::fs::{FileType, Mode, OFlags};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

/// The shortest passphrase WPA takes.
pub const MIN_PASSPHRASE: usize = 8;
/// The longest passphrase WPA takes.
pub const MAX_PASSPHRASE: usize = 63;

const FILE_ROOM: usize = MAX_PASSPHRASE + 2;

/// What the person gave when asked for a network's passphrase.
#[derive(Debug)]
pub enum PassphraseAnswer {
    /// The passphrase typed, ended by Enter.
    Passphrase(Secret),
    /// The person canceled, or the terminal closed.
    Cancelled,
    /// A signal from elsewhere came while the prompt waited.
    Interrupted,
    /// There is no terminal to ask at.
    NoTerminal,
}

/// Where a caller asks the person for a network's passphrase, once the
/// network has been found in range and needs one.
pub trait PassphrasePort {
    /// Asks for the passphrase of the network named `ssid`.
    fn ask(&self, ssid: &str) -> PassphraseAnswer;
}

/// For a caller that asks nobody.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPassphrasePrompt;

impl PassphrasePort for NoPassphrasePrompt {
    fn ask(&self, _: &str) -> PassphraseAnswer {
        PassphraseAnswer::NoTerminal
    }
}

pub(super) fn check(passphrase: &Secret) -> Result<(), ActionError> {
    let bytes = passphrase.as_bytes();
    let printable = bytes.iter().all(|byte| matches!(byte, b' '..=b'~'));
    if printable && (MIN_PASSPHRASE..=MAX_PASSPHRASE).contains(&bytes.len()) {
        return Ok(());
    }
    Err(ActionError::invalid_input(format!(
        "A Wi-Fi passphrase is one line of {MIN_PASSPHRASE} to {MAX_PASSPHRASE} letters, digits, spaces and symbols in ASCII."
    )))
}

fn not_opened() -> ActionError {
    ActionError::invalid_input("The passphrase file could not be opened. Give the path of a private file of yours.")
}

fn not_private() -> ActionError {
    ActionError::invalid_input(
        "The passphrase file must be a regular file that you own and that no one else can read or write, not a link.",
    )
}

pub(super) fn read_file(path: &str) -> Result<Secret, ActionError> {
    if !Path::new(path).is_absolute() {
        return Err(ActionError::invalid_input(
            "Give passphrase_file as the absolute path of a private file, never the passphrase itself.",
        ));
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::LOOP) => return Err(not_private()),
        Err(_) => return Err(not_opened()),
    };
    let stat = rustix::fs::fstat(&file).map_err(|_| not_opened())?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != crowbar_ipc::peer::current_euid()
        || stat.st_mode & 0o077 != 0
    {
        return Err(not_private());
    }
    let mut room = Secret::zeroed(FILE_ROOM);
    let mut held = 0;
    while held < FILE_ROOM {
        match (&file).read(&mut room.as_mut_slice()[held..]) {
            Ok(0) => break,
            Ok(read) => held += read,
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(not_opened()),
        }
    }
    let line = room.as_bytes()[..held]
        .strip_suffix(b"\n")
        .unwrap_or(&room.as_bytes()[..held]);
    let mut passphrase = Secret::with_capacity(FILE_ROOM);
    passphrase.extend_from_slice(line);
    check(&passphrase)?;
    Ok(passphrase)
}
