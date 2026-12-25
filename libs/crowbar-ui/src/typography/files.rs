// SPDX-License-Identifier: MIT

use crowbar_protocol::launcher::{MAX_FONT_BYTES, MAX_FONT_FILES};
use crowbar_theme::{fontconfig, typography::FontName};
use gpui::App;
use std::{fmt, process::Command, sync::Arc};

/// Why the files of a font did not come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoFont {
    Missing,
    /// They are too large, or are no longer what they were listed as.
    Unusable,
    /// Nobody could be asked. The font is looked for again soon.
    NotNow,
}

type Read = dyn Fn(FontName) -> Result<Vec<Vec<u8>>, NoFont> + Send + Sync;

/// Where a program gets the files of a font it does not draw yet: by default what is installed for
/// its own account. A program that cannot read them sets another way as a global.
#[derive(Clone)]
pub struct FontFiles(Arc<Read>);

impl gpui::Global for FontFiles {}

impl fmt::Debug for FontFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FontFiles")
    }
}

impl FontFiles {
    pub fn new(read: impl Fn(FontName) -> Result<Vec<Vec<u8>>, NoFont> + Send + Sync + 'static) -> Self {
        Self(Arc::new(read))
    }

    pub(super) fn of(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_else(|| Self::new(installed))
    }

    pub(super) fn read(&self, name: FontName) -> Result<Vec<Vec<u8>>, NoFont> {
        let files = self.0(name)?;
        if files.is_empty() {
            Err(NoFont::Missing)
        } else {
            Ok(files)
        }
    }
}

fn installed(name: FontName) -> Result<Vec<Vec<u8>>, NoFont> {
    let listed = Command::new(fontconfig::LIST_PATH)
        .args(fontconfig::family_args(name))
        .output()
        .map_err(|_| NoFont::Missing)?;
    let faces = fontconfig::read_faces(&String::from_utf8_lossy(&listed.stdout));
    let mut left = MAX_FONT_BYTES;
    fontconfig::files_to_draw(&faces, name)
        .iter()
        .take(MAX_FONT_FILES)
        .map(|file| {
            let bytes = crowbar_fs::read_regular_bounded(file, left).map_err(|_| NoFont::Unusable)?;
            left -= bytes.len() as u64;
            Ok(bytes)
        })
        .collect()
}
