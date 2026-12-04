// SPDX-License-Identifier: MIT
//! Wayland file selections. The URI list is byte-preserving for Unix filenames.
use crate::state::{ClipboardOp, FileClipboard};
use crowbar_fs::{parse_file_uri, percent_encode_path};
use gpui::{ClipboardEntry, ClipboardItem};
use std::{collections::HashSet, io::Read, path::PathBuf};

pub const URI_LIST: &str = "text/uri-list";
pub const GNOME_FILES: &str = "x-special/gnome-copied-files";
// A Files-to-Files cut carries the identity observed when the person selected the source.
pub const FILES_CUT: &str = "application/vnd.crowbaros.files.cut+json";
const MAX_BYTES: u64 = 8 * 1024 * 1024;

pub fn offer(clip: &FileClipboard) -> ClipboardItem {
    let uri = format!("file://{}", percent_encode_path(&clip.path));
    let op = if clip.op == ClipboardOp::Cut { "cut" } else { "copy" };
    let mut entries = vec![
        ClipboardEntry::Mime(URI_LIST, format!("{uri}\r\n").into_bytes()),
        ClipboardEntry::Mime(GNOME_FILES, format!("{op}\n{uri}").into_bytes()),
    ];
    if clip.op == ClipboardOp::Cut {
        let data = serde_json::to_vec(&(&uri, clip.identity)).expect("a URI and two integers serialize");
        entries.push(ClipboardEntry::Mime(FILES_CUT, data));
    }
    ClipboardItem::from_entries(entries)
}

pub enum Transfer {
    Copy(Vec<PathBuf>),
    Cut(FileClipboard),
}

fn local_path(uri: &str) -> Result<PathBuf, String> {
    parse_file_uri(uri.as_ref())
        .map_err(|err| err.to_string())?
        .filter(|path| path.is_absolute() && path.file_name().is_some())
        .ok_or_else(|| "The selection must contain local file URIs.".into())
}

pub fn read(mime: &str, source: impl Read) -> Result<Transfer, String> {
    let mut text = String::new();
    source
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|err| format!("Could not read the clipboard: {err}"))?;
    if text.len() as u64 > MAX_BYTES {
        return Err("The file selection is too large to paste.".into());
    }
    if mime == FILES_CUT {
        let (uri, identity): (String, Option<(u64, u64)>) =
            serde_json::from_str(&text).map_err(|_| "Could not read the cut file's identity.")?;
        if identity.is_none() {
            return Err("Refresh the source folder and cut the file again.".into());
        }
        return Ok(Transfer::Cut(FileClipboard {
            op: ClipboardOp::Cut,
            path: local_path(&uri)?,
            identity,
        }));
    }
    let mut lines = text.lines();
    if mime == GNOME_FILES {
        match lines.next() {
            Some("copy") => {}
            Some("cut") => {
                return Err("Pasting a cut from this app is not supported yet. Copy the files instead.".into());
            }
            _ => return Err("The clipboard's file operation is unknown.".into()),
        }
    }
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for line in lines.filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let path = local_path(line)?;
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err("The clipboard contains no files.".into());
    }
    Ok(Transfer::Copy(paths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[test]
    fn files_offers_byte_preserving_uris_and_standard_cut_marker() {
        let clip = FileClipboard {
            op: ClipboardOp::Cut,
            path: PathBuf::from(OsString::from_vec(b"/tmp/a #\xff".to_vec())),
            identity: Some((1, 9)),
        };
        let item = offer(&clip);
        let bytes = |kind| {
            item.entries()
                .iter()
                .find_map(|e| match e {
                    ClipboardEntry::Mime(name, bytes) if *name == kind => Some(bytes.as_slice()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(bytes(URI_LIST), b"file:///tmp/a%20%23%FF\r\n");
        assert_eq!(bytes(GNOME_FILES), b"cut\nfile:///tmp/a%20%23%FF");
        assert!(matches!(read(FILES_CUT, bytes(FILES_CUT)), Ok(Transfer::Cut(decoded)) if decoded == clip));
    }

    #[test]
    fn external_lists_validate_all_paths_before_copy_and_ignore_duplicate_uris() {
        let list = b"# comment\r\nfile:///one\r\nfile://localhost/two\r\nfile:///one\r\n";
        assert!(
            matches!(read(URI_LIST,&list[..]),Ok(Transfer::Copy(v)) if v == [PathBuf::from("/one"),PathBuf::from("/two")])
        );
        for bad in [
            "file://remote/path",
            "file:///bad%00",
            "/plain-text",
            "file:///bad%fe%zz",
            "https://example.org/file",
        ] {
            assert!(read(URI_LIST, format!("file:///valid\n{bad}").as_bytes()).is_err());
        }
        assert!(read(GNOME_FILES, &b"cut\nfile:///one"[..]).is_err());
    }
}
