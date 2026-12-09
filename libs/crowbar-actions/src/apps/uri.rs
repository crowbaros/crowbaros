/// Returns `true` if `value` is a syntactically valid URI (`scheme:rest` per
/// RFC 3986, non-empty rest, no ASCII whitespace or control characters).
pub fn is_valid_uri(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    if scheme.is_empty() || rest.is_empty() {
        return false;
    }
    let mut bytes = scheme.bytes();
    if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
        return false;
    }
    !value.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

/// Heuristic used by CLI positional arguments to distinguish a link (such as
/// `https://example.org` or `mailto:person@example.org`) from a local file path.
pub fn looks_like_cli_link(value: &str) -> bool {
    if value.starts_with('/') || value.starts_with("./") || value.starts_with("../") || value.starts_with("~/") {
        return false;
    }
    if !is_valid_uri(value) {
        return false;
    }
    if let Some((scheme, rest)) = value.split_once(':') {
        rest.starts_with("//") || scheme.eq_ignore_ascii_case("mailto")
    } else {
        false
    }
}
