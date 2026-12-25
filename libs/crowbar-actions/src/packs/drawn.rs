// SPDX-License-Identifier: MIT
//! Reads the files of one font for a program that cannot reach the person's folders, the shell.

use super::{Packs, fonts};
use crowbar_protocol::launcher::{MAX_FONT_BYTES, MAX_FONT_FILES};
use crowbar_theme::{fontconfig, typography::FontName};
use std::fmt;

/// Why the files of a font are not handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontRefusal {
    Missing,
    TooLarge,
    /// A file is gone, is no font, does not hold the family asked for, or goes by the name of a
    /// bundled font as well, which it would stand in for.
    NotTheFont,
}

impl fmt::Display for FontRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "This font is not installed.",
            Self::TooLarge => "The files of this font are too large for the desktop.",
            Self::NotTheFont => "The files of this font could not be read.",
        })
    }
}

impl std::error::Error for FontRefusal {}

pub(super) fn files_of_font(
    packs: &Packs,
    list: &str,
    scan: &str,
    name: FontName,
) -> Result<Vec<Vec<u8>>, FontRefusal> {
    let faces = packs
        .faces_listed(list, fontconfig::family_args(name))
        .map_err(|_| FontRefusal::Missing)?;
    let files = fontconfig::files_to_draw(&faces, name);
    if files.is_empty() {
        return Err(FontRefusal::Missing);
    }
    let mut left = MAX_FONT_BYTES;
    let mut read = Vec::new();
    for file in files.iter().take(MAX_FONT_FILES) {
        let bytes = crowbar_fs::read_regular_bounded(file, left).map_err(|error| match error {
            crowbar_fs::ReadError::TooLarge { .. } => FontRefusal::TooLarge,
            _ => FontRefusal::NotTheFont,
        })?;
        let printed = fonts::scanned(scan, &bytes).map_err(|_| FontRefusal::NotTheFont)?;
        let holds_it = fontconfig::read_faces(&printed).iter().any(|face| face.family == name);
        if !holds_it || fontconfig::names_a_bundled_font(&printed) {
            return Err(FontRefusal::NotTheFont);
        }
        left -= bytes.len() as u64;
        read.push(bytes);
    }
    Ok(read)
}
