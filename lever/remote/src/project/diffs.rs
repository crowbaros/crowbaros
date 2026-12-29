// SPDX-License-Identifier: MIT

use super::pages::{PAGE, page};
use crowbar_protocol::{
    lever::{EMPTY_FILE_DIFF, TRUNCATED_DIFF},
    remote::lever::FileDiff,
};

/// The page of a stored diff at a byte offset, or nothing when no page can start there.
pub(crate) fn diff(stored: &str, offset: u32) -> Option<FileDiff> {
    let whole = if stored == EMPTY_FILE_DIFF { "" } else { stored };
    let kept = whole.strip_suffix(TRUNCATED_DIFF);
    let (text, next_offset) = page(kept.unwrap_or(whole), offset, PAGE)?;
    Some(FileDiff::Text {
        text: text.to_owned(),
        next_offset,
        truncated: kept.is_some(),
    })
}
