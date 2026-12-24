// SPDX-License-Identifier: MIT

use super::files;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::store) enum Receipt {
    Missing,
    Written { these: bool },
}

impl Receipt {
    pub(in crate::store) fn read(dir: &Path, app: Application, palette: Option<&[u8]>) -> io::Result<Self> {
        let Some(record) = files::read(&dir.join(app.receipt()), LIMIT)? else {
            return Ok(Self::Missing);
        };
        let digest = palette.map(files::digest);
        Ok(Self::Written {
            these: digest.is_some_and(|digest| {
                record
                    .split(|&byte| byte == b'\n')
                    .any(|line| line == digest.as_bytes())
            }),
        })
    }

    pub(in crate::store) fn write(dir: &Path, app: Application, palettes: &[&[u8]]) -> io::Result<()> {
        let digests = palettes.iter().map(|bytes| files::digest(bytes)).collect::<Vec<_>>();
        let record = digests.join("\n").into_bytes();
        let path = dir.join(app.receipt());
        if files::read(&path, LIMIT)?.as_ref() == Some(&record) {
            return Ok(());
        }
        files::replace(&path, &record)
    }
}
