// SPDX-License-Identifier: MIT
//! Byte-preserving `file://` URI decoding and path percent-encoding/decoding.

use std::{
    ffi::{OsStr, OsString},
    fmt::{self, Write as _},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// Errors produced when parsing a `file://` URI or local open path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileUriError {
    RemoteScheme,
    RemoteHost,
    QueryOrFragment,
    InvalidFileUri,
    InvalidPercentEncoding,
    NullByte,
}

impl fmt::Display for FileUriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RemoteScheme => write!(f, "Only local files can be opened."),
            Self::RemoteHost => write!(f, "Only local file URIs can be opened."),
            Self::QueryOrFragment => write!(f, "A file URI must not contain a query or fragment."),
            Self::InvalidFileUri => write!(f, "Could not read that file URI."),
            Self::InvalidPercentEncoding => write!(f, "Could not decode that file URI."),
            Self::NullByte => write!(f, "File paths cannot contain NUL bytes."),
        }
    }
}

impl std::error::Error for FileUriError {}

pub const URI_LIST_MIME: &str = "text/uri-list";
pub const KDE_CUT_MIME: &str = "application/x-kde-cutselection";
pub const GNOME_FILES_MIME: &str = "x-special/gnome-copied-files";

/// What a program puts on the clipboard so that file managers and browsers
/// paste these files: each MIME type and its contents.
pub fn file_selection<'a>(paths: impl IntoIterator<Item = &'a Path>, cut: bool) -> [(&'static str, Vec<u8>); 3] {
    let uris: Vec<_> = paths
        .into_iter()
        .map(|path| format!("file://{}", percent_encode_path(path)))
        .collect();
    let (act, mark) = if cut { ("cut", "1") } else { ("copy", "0") };
    [
        (URI_LIST_MIME, format!("{}\r\n", uris.join("\r\n")).into_bytes()),
        (KDE_CUT_MIME, mark.into()),
        (GNOME_FILES_MIME, format!("{act}\n{}", uris.join("\n")).into_bytes()),
    ]
}

fn has_uri_scheme(bytes: &[u8]) -> bool {
    let Some(colon) = bytes.iter().position(|&b| b == b':') else {
        return false;
    };
    let scheme = &bytes[..colon];
    let Some(&first) = scheme.first() else {
        return false;
    };
    let valid = first.is_ascii_alphabetic()
        && scheme[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    valid
        && (bytes[colon + 1..].starts_with(b"//")
            || scheme.eq_ignore_ascii_case(b"http")
            || scheme.eq_ignore_ascii_case(b"https"))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Strictly percent-decode a byte slice (rejecting incomplete or invalid `%XX` sequences and
/// decoded NUL bytes).
pub fn percent_decode_strict(bytes: &[u8]) -> Result<Vec<u8>, FileUriError> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let (Some(&hi), Some(&lo)) = (bytes.get(index + 1), bytes.get(index + 2)) else {
                return Err(FileUriError::InvalidPercentEncoding);
            };
            let (Some(hi), Some(lo)) = (hex_value(hi), hex_value(lo)) else {
                return Err(FileUriError::InvalidPercentEncoding);
            };
            let decoded = (hi << 4) | lo;
            if decoded == 0 {
                return Err(FileUriError::NullByte);
            }
            out.push(decoded);
            index += 3;
        } else {
            if bytes[index] == 0 {
                return Err(FileUriError::NullByte);
            }
            out.push(bytes[index]);
            index += 1;
        }
    }
    Ok(out)
}

fn percent_decode_lenient_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(hi), Some(lo)) = (hex_value(hi), hex_value(lo))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Leniently percent-decode a string byte-for-byte, keeping malformed `%` sequences literal.
///
/// Intended for FreeDesktop `.trashinfo` `Path=` lines and non-strict path inputs where raw
/// Unix bytes must survive without failing on literal `%` characters.
pub fn percent_decode_lenient(input: &str) -> Vec<u8> {
    percent_decode_lenient_bytes(input.as_bytes())
}

/// Percent-encode a filesystem path byte-for-byte (keeping RFC 3986 unreserved characters and `/`).
pub fn percent_encode_path(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Parse a `file:` URI into a local [`PathBuf`], returning `Ok(None)` when `value` is not a URI.
///
/// Accepts `file:///path`, `file://localhost/path`, and `file:/path` (case-insensitive scheme and
/// `localhost`), preserving non-UTF-8 Unix bytes. Rejects remote hosts, non-file URI schemes
/// (`http://`, `https://`, etc.), `?` queries, `#` fragments, malformed `%XX` escapes, and NUL
/// bytes. Plain filenames containing `:` or `%20` return `Ok(None)`.
pub fn parse_file_uri(value: &OsStr) -> Result<Option<PathBuf>, FileUriError> {
    let bytes = value.as_bytes();
    if bytes.contains(&0) {
        return Err(FileUriError::NullByte);
    }
    if bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"file:") {
        let rest = &bytes[5..];
        let encoded_path = if let Some(after_slashes) = rest.strip_prefix(b"//") {
            let Some(slash) = after_slashes.iter().position(|&b| b == b'/') else {
                return Err(FileUriError::InvalidFileUri);
            };
            let authority = &after_slashes[..slash];
            if !authority.is_empty() && !authority.eq_ignore_ascii_case(b"localhost") {
                return Err(FileUriError::RemoteHost);
            }
            &after_slashes[slash..]
        } else if rest.starts_with(b"/") {
            rest
        } else {
            return Err(FileUriError::InvalidFileUri);
        };
        if encoded_path.contains(&b'?') || encoded_path.contains(&b'#') {
            return Err(FileUriError::QueryOrFragment);
        }
        let decoded = percent_decode_strict(encoded_path)?;
        if !decoded.starts_with(b"/") {
            return Err(FileUriError::InvalidFileUri);
        }
        return Ok(Some(PathBuf::from(OsString::from_vec(decoded))));
    }
    if has_uri_scheme(bytes) {
        return Err(FileUriError::RemoteScheme);
    }
    Ok(None)
}

/// Leniently parse a `file://` URI into a [`PathBuf`], returning `None` if `value` does not
/// start with `file://` (ASCII case-insensitive).
///
/// Unlike [`parse_file_uri`], this follows the forgiving file-manager policy: any authority
/// before the first `/` (such as `file://localhost/path` or `file://laptop/path`) is stripped to
/// yield the path component (defaulting to `/`), raw non-UTF-8 Unix bytes are preserved, and
/// malformed `%` sequences stay literal.
pub fn parse_file_uri_lenient(value: &OsStr) -> Option<PathBuf> {
    let bytes = value.as_bytes();
    if bytes.len() < 7 || !bytes[..7].eq_ignore_ascii_case(b"file://") {
        return None;
    }
    let after_slashes = &bytes[7..];
    let path_bytes = after_slashes
        .iter()
        .position(|&b| b == b'/')
        .map_or(&b"/"[..], |at| &after_slashes[at..]);
    Some(PathBuf::from(OsString::from_vec(percent_decode_lenient_bytes(
        path_bytes,
    ))))
}

/// Parse a CLI argument or desktop open target into a local [`PathBuf`], decoding local `file:`
/// URIs and passing plain filesystem paths through untouched.
pub fn parse_open_path(value: &OsStr) -> Result<PathBuf, FileUriError> {
    match parse_file_uri(value)? {
        Some(path) => Ok(path),
        None => Ok(PathBuf::from(value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_local_file_uris_and_preserves_plain_paths_and_non_utf8() {
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/my%20photo%231.png")).unwrap(),
            PathBuf::from("/tmp/my photo#1.png")
        );
        assert_eq!(
            parse_open_path(OsStr::new("FILE://LocalHost/tmp/a%2Fb.png")).unwrap(),
            PathBuf::from("/tmp/a/b.png")
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:/tmp/direct.txt")).unwrap(),
            PathBuf::from("/tmp/direct.txt")
        );
        assert_eq!(
            parse_open_path(OsStr::new("photo%2010:30.png")).unwrap(),
            PathBuf::from("photo%2010:30.png")
        );

        let non_utf8 = parse_open_path(OsStr::new("file:///tmp/bad-%FF.bin")).unwrap();
        assert_eq!(non_utf8.as_os_str().as_bytes(), b"/tmp/bad-\xff.bin");
    }

    #[test]
    fn rejects_remote_uris_queries_fragments_bad_escapes_and_nuls() {
        assert_eq!(
            parse_open_path(OsStr::new("file://example.org/tmp/a.png")),
            Err(FileUriError::RemoteHost)
        );
        assert_eq!(
            parse_open_path(OsStr::new("https://example.org/a.png")),
            Err(FileUriError::RemoteScheme)
        );
        assert_eq!(
            parse_open_path(OsStr::new("file://localhost")),
            Err(FileUriError::InvalidFileUri)
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/a.png?v=1")),
            Err(FileUriError::QueryOrFragment)
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/a.png#top")),
            Err(FileUriError::QueryOrFragment)
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/bad%2")),
            Err(FileUriError::InvalidPercentEncoding)
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/bad%ZZ")),
            Err(FileUriError::InvalidPercentEncoding)
        );
        assert_eq!(
            parse_open_path(OsStr::new("file:///tmp/a%00b")),
            Err(FileUriError::NullByte)
        );
    }

    #[test]
    fn percent_encode_and_lenient_decode_roundtrip_arbitrary_bytes() {
        let raw = PathBuf::from(OsString::from_vec(b"/tmp/My Docs/50% \xff.txt".to_vec()));
        let encoded = percent_encode_path(&raw);
        assert_eq!(encoded, "/tmp/My%20Docs/50%25%20%FF.txt");
        assert_eq!(percent_decode_lenient(&encoded), raw.as_os_str().as_bytes());
        assert_eq!(percent_decode_lenient("/tmp/100%_ok"), b"/tmp/100%_ok");
        assert_eq!(percent_decode_lenient("/a%20"), b"/a ");
        assert_eq!(percent_decode_lenient("/a%+1"), b"/a%+1");

        assert_eq!(
            parse_file_uri_lenient(OsStr::new("file://laptop/tmp/x%20y")),
            Some(PathBuf::from("/tmp/x y"))
        );
        assert_eq!(
            parse_file_uri_lenient(OsStr::new("FILE://localhost/tmp/a")),
            Some(PathBuf::from("/tmp/a"))
        );
        let raw_uri = OsString::from_vec(b"file:///tmp/raw-\xff-%20".to_vec());
        assert_eq!(
            parse_file_uri_lenient(&raw_uri).unwrap().as_os_str().as_bytes(),
            b"/tmp/raw-\xff- "
        );
        assert_eq!(parse_file_uri_lenient(OsStr::new("/plain/path")), None);
    }
}
