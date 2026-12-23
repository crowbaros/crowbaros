// SPDX-License-Identifier: MIT
//! Which changes in a copy could be made to the real system, and why the
//! others could not. The rules a file itself has to keep are the root
//! helper's.

use crowbar_ipc::root_helper::{AppliedFileRule, MAX_APPLIED_TEXT, applied_mode, applied_path, applied_text};
use std::path::Path;

pub(super) const MAX_TEXT: u64 = MAX_APPLIED_TEXT as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    Rule(AppliedFileRule),
    Folder,
    Link,
    Special,
    LeftOut,
    Unreadable,
    TooMuch,
}

impl From<AppliedFileRule> for Reason {
    fn from(rule: AppliedFileRule) -> Self {
        Self::Rule(rule)
    }
}

impl Reason {
    pub(super) const fn text(self) -> &'static str {
        match self {
            Self::Rule(rule) => rule.text(),
            Self::Folder => "A folder cannot be applied, nor what a new or removed folder holds.",
            Self::Link => "A link cannot be applied.",
            Self::Special => "Only regular files can be applied.",
            Self::LeftOut => "The system has something here that the copy left out, so the two cannot be compared.",
            Self::Unreadable => "It cannot be read in the copy.",
            Self::TooMuch => "The changes before it hold too much text to apply more at once.",
        }
    }
}

pub(super) fn path(path: &Path) -> Result<(), Reason> {
    if path == Path::new("etc") {
        return Err(Reason::Folder);
    }
    if !path.starts_with("etc") {
        return Err(AppliedFileRule::OutsideEtc.into());
    }
    let whole = Path::new("/").join(path);
    applied_path(whole.to_str().ok_or(AppliedFileRule::Name)?).map_err(Reason::Rule)
}

pub(super) fn mode(mode: u32) -> Result<(), Reason> {
    applied_mode(mode).map_err(Reason::Rule)
}

pub(super) fn text(bytes: Vec<u8>) -> Result<String, Reason> {
    if bytes.len() > MAX_APPLIED_TEXT {
        return Err(AppliedFileRule::Large.into());
    }
    let text = String::from_utf8(bytes).map_err(|_| AppliedFileRule::NotText)?;
    applied_text(&text)?;
    Ok(text)
}
