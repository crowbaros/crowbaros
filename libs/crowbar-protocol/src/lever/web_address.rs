// SPDX-License-Identifier: MIT

/// The host of an `http` or `https` address a person can open, without a
/// port. `None` for one with credentials or that is written to mislead.
pub fn web_host(url: &str) -> Option<&str> {
    if url.contains('\\') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    if url.split('%').skip(1).any(|escape| {
        !escape
            .as_bytes()
            .first_chunk::<2>()
            .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
    }) {
        return None;
    }
    let (_, rest) = url.split_once("://")?;
    let suffix = rest.find(['/', '?', '#']).map_or("", |at| &rest[at..]);
    let authority = &url[..url.len() - suffix.len()];
    let parsed = super::check_base_url(authority).ok()?;
    let last = parsed.host.rsplit('.').next()?;
    if let Some(digits) = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"))
        && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
    {
        return None;
    }
    Some(parsed.host)
}
