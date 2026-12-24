// SPDX-License-Identifier: MIT

use super::files;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// The person's wish in place of a digest. Deleting the file lets the palette follow again.
const LEFT_ALONE: &[u8] = b"left alone";
const LIMIT: u64 = 129;

/// The terminals whose palettes follow the desktop through a file CrowbarOS writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Application {
    Foot,
    Ghostty,
}

impl Application {
    pub const ALL: [Self; 2] = [Self::Foot, Self::Ghostty];

    pub fn label(self) -> &'static str {
        match self {
            Self::Foot => "Foot",
            Self::Ghostty => "Ghostty",
        }
    }

    fn receipt(self) -> &'static str {
        match self {
            Self::Foot => "foot.sha256",
            Self::Ghostty => "ghostty.sha256",
        }
    }
}

/// What CrowbarOS knows of the palette file it last wrote for a terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::store) enum Receipt {
    Missing,
    LeftAlone,
    Written { these: bool },
}

impl Receipt {
    /// Compare the receipt with the bytes of the palette file.
    pub(in crate::store) fn read(dir: &Path, app: Application, palette: Option<&[u8]>) -> io::Result<Self> {
        let Some(record) = files::read(&dir.join(app.receipt()), LIMIT)? else {
            return Ok(Self::Missing);
        };
        if record == LEFT_ALONE {
            return Ok(Self::LeftAlone);
        }
        let digest = palette.map(files::digest);
        Ok(Self::Written {
            these: digest.is_some_and(|digest| {
                record
                    .split(|&byte| byte == b'\n')
                    .any(|line| line == digest.as_bytes())
            }),
        })
    }

    /// Name every state the palette file can have until the write is finished.
    pub(in crate::store) fn write(dir: &Path, app: Application, palettes: &[&[u8]]) -> io::Result<()> {
        let digests = palettes.iter().map(|bytes| files::digest(bytes)).collect::<Vec<_>>();
        replace(dir, app, digests.join("\n").as_bytes())
    }

    /// Remember that the person asked for these files to stay as they are.
    pub(super) fn leave_alone(dir: &Path, apps: &[Application]) -> io::Result<()> {
        apps.iter().try_for_each(|&app| replace(dir, app, LEFT_ALONE))
    }
}

fn replace(dir: &Path, app: Application, record: &[u8]) -> io::Result<()> {
    let path = dir.join(app.receipt());
    if files::read(&path, LIMIT)?.as_deref() == Some(record) {
        return Ok(());
    }
    files::replace(&path, record)
}
