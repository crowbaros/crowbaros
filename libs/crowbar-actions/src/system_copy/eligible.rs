// SPDX-License-Identifier: MIT
//! Which changes in a copy could be made to the real system, and why the
//! others could not.

use crate::unseen::unseen;
use std::ffi::OsStr;
use std::path::Path;

pub(super) const MAX_TEXT: u64 = 32 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    OutsideEtc,
    Protected,
    Name,
    Folder,
    Link,
    Special,
    LeftOut,
    Owner,
    Names,
    Attributes,
    Mode,
    Unreadable,
    Large,
    TooMuch,
    NotText,
    Unseen,
}

impl Reason {
    pub(super) const fn text(self) -> &'static str {
        match self {
            Self::OutsideEtc => {
                "Only files under /etc can be applied. Use the software actions to install or remove software."
            }
            Self::Protected => {
                "Files for accounts, sign-in, SSH and startup, files root runs or loads, and CrowbarOS's own files cannot be changed from a copy."
            }
            Self::Name => "Its name has characters that cannot be shown.",
            Self::Folder => "A folder cannot be applied, nor what a new or removed folder holds.",
            Self::Link => "A link cannot be applied.",
            Self::Special => "Only regular files can be applied.",
            Self::LeftOut => "The system has something here that the copy left out, so the two cannot be compared.",
            Self::Owner => "The system's file belongs to another account or group than root.",
            Self::Names => "The system's file has more than one name.",
            Self::Attributes => "It has an access list or attributes, which cannot be applied.",
            Self::Mode => {
                "Its permissions cannot be applied. Everyone must be able to read the file and only root to write it."
            }
            Self::Unreadable => "It cannot be read in the copy.",
            Self::Large => "It is larger than 32 KiB.",
            Self::TooMuch => "The changes before it hold too much text to apply more at once.",
            Self::NotText => "It is not plain text.",
            Self::Unseen => "It has invisible characters or unusual spaces.",
        }
    }
}

const PROTECTED: &[&str] = &[
    "NetworkManager",
    "acpi",
    "anacrontab",
    "bash",
    "ca-certificates",
    "cron",
    "crontab",
    "crypttab",
    "dbus-1",
    "default",
    "depmod",
    "dkms",
    "doas",
    "dracut",
    "e2scrub",
    "elogind",
    "environment",
    "fish",
    "fstab",
    "group",
    "grub",
    "gshadow",
    "kernel",
    "ld",
    "login",
    "logrotate",
    "modprobe",
    "modules",
    "modules-load",
    "nsswitch",
    "pam",
    "passwd",
    "pkcs11",
    "polkit-1",
    "ppp",
    "profile",
    "rc",
    "resolvconf",
    "runit",
    "securetty",
    "security",
    "shadow",
    "shells",
    "ssh",
    "ssl",
    "subgid",
    "subuid",
    "sudo",
    "sudoers",
    "sv",
    "sysctl",
    "udev",
    "xbps",
    "zprofile",
    "zsh",
    "zshenv",
    "zshrc",
    "zzz",
];

fn protected(below_etc: &Path) -> bool {
    let Some(first) = below_etc.iter().next().and_then(OsStr::to_str) else {
        return false;
    };
    let name = first.split_once('.').map_or(first, |(name, _)| name);
    PROTECTED.contains(&name.trim_end_matches('-'))
        || first.ends_with("-hook")
        || below_etc
            .iter()
            .any(|part| part.to_string_lossy().to_lowercase().contains("crowbar"))
}

fn misleads(c: char) -> bool {
    unseen(c) || c != ' ' && c.is_whitespace() || matches!(c, '\u{2800}' | '\u{FE00}'..='\u{FE0F}')
}

pub(super) fn path(path: &Path) -> Result<(), Reason> {
    let below = path.strip_prefix("etc").map_err(|_| Reason::OutsideEtc)?;
    if below.as_os_str().is_empty() {
        return Err(Reason::Folder);
    }
    if protected(below) {
        return Err(Reason::Protected);
    }
    match path.to_str() {
        Some(path) if !path.contains(misleads) => Ok(()),
        _ => Err(Reason::Name),
    }
}

pub(super) fn mode(mode: u32) -> Result<(), Reason> {
    if mode & 0o7022 == 0 && mode & 0o444 == 0o444 {
        Ok(())
    } else {
        Err(Reason::Mode)
    }
}

pub(super) fn text(bytes: Vec<u8>) -> Result<String, Reason> {
    if bytes.len() as u64 > MAX_TEXT {
        return Err(Reason::Large);
    }
    let text = String::from_utf8(bytes).map_err(|_| Reason::NotText)?;
    let other = |c: &char| !matches!(c, '\n' | '\t');
    if text.chars().filter(other).any(char::is_control) {
        Err(Reason::NotText)
    } else if text.chars().filter(other).any(misleads) {
        Err(Reason::Unseen)
    } else {
        Ok(text)
    }
}
