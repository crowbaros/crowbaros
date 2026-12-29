// SPDX-License-Identifier: MIT

pub(crate) const PAGE: usize = 32 * 1024;

/// The part of `text` from a byte offset, in whole lines where one fits in `limit`, and where the next part starts.
pub(crate) fn page(text: &str, offset: u32, limit: usize) -> Option<(&str, Option<u32>)> {
    let start = offset as usize;
    let rest = text.get(start..)?;
    if rest.len() <= limit {
        return Some((rest, None));
    }
    let part = &rest[..rest.floor_char_boundary(limit)];
    let part = part.rfind('\n').map_or(part, |end| &part[..=end]);
    Some((part, Some(u32::try_from(start + part.len()).ok()?)))
}
