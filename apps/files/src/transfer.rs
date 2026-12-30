// SPDX-License-Identifier: MIT
//! Wayland file selections. The URI list is byte-preserving for Unix filenames.
use crate::state::{ClipboardOp, FileClipboard};
pub(crate) use crowbar_fs::{GNOME_FILES_MIME as GNOME_FILES, KDE_CUT_MIME as KDE_CUT, URI_LIST_MIME as URI_LIST};
use crowbar_fs::{file_selection, parse_file_uri, percent_encode_path};
use gpui::{ClipboardEntry, ClipboardItem};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
};

// A Files-to-Files cut carries the identity observed when the person selected the source.
pub(crate) const FILES_CUT: &str = "application/vnd.crowbaros.files.cut+json";
pub(crate) const MISSING_IDENTITY: &str = "Refresh the source folder and cut the files again.";
const MAX_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) fn offer(clips: &[FileClipboard]) -> ClipboardItem {
    let cut = clips.first().is_some_and(|clip| clip.op == ClipboardOp::Cut);
    let selection = file_selection(clips.iter().map(|clip| clip.path.as_path()), cut);
    let mut entries: Vec<_> = selection
        .into_iter()
        .map(|(kind, bytes)| ClipboardEntry::Mime(kind, bytes))
        .collect();
    if cut {
        let files: Vec<_> = clips
            .iter()
            .map(|clip| (format!("file://{}", percent_encode_path(&clip.path)), clip.identity))
            .collect();
        let data = if files.len() == 1 {
            serde_json::to_vec(&files[0])
        } else {
            serde_json::to_vec(&files)
        };
        if let Ok(bytes) = data {
            entries.push(ClipboardEntry::Mime(FILES_CUT, bytes));
        }
    }
    ClipboardItem { entries }
}

pub(crate) fn full_paths<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Result<String, String> {
    let lines: Vec<_> = paths
        .into_iter()
        .map(|path| {
            path.to_str().ok_or_else(|| {
                let name = path
                    .iter()
                    .find(|name| name.to_str().is_none())
                    .unwrap_or(path.as_os_str());
                format!(
                    "Could not copy the path: a name isn't valid UTF-8. Rename “{}” first.",
                    name.display()
                )
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(lines.join("\n"))
}

pub(crate) const PASTED: [&str; 3] = [FILES_CUT, GNOME_FILES, URI_LIST];

pub(crate) fn files_offered(types: Option<Vec<String>>, contents: impl FnOnce() -> Option<ClipboardItem>) -> bool {
    match types {
        Some(types) => types.iter().any(|mime| PASTED.contains(&mime.as_str())),
        None => contents().is_some_and(|item| {
            item.entries()
                .iter()
                .any(|entry| matches!(entry, ClipboardEntry::Mime(mime, _) if PASTED.contains(mime)))
        }),
    }
}

pub(crate) enum Transfer {
    Copy(Vec<PathBuf>),
    Cut(Vec<FileClipboard>),
    ExternalCut(Vec<PathBuf>),
}

fn local_path(uri: &str) -> Result<PathBuf, String> {
    parse_file_uri(uri.as_ref())
        .map_err(|err| err.to_string())?
        .filter(|path| path.is_absolute() && path.file_name().is_some())
        .ok_or_else(|| "The selection must contain local file URIs.".into())
}

pub(crate) struct ClipboardOffer {
    pub(crate) mime: &'static str,
    pub(crate) data: Box<dyn Read + Send>,
    pub(crate) kde_marker: Option<Box<dyn Read + Send>>,
}

impl ClipboardOffer {
    pub(crate) fn read(self) -> Result<Transfer, String> {
        let contents = read(self.mime, self.data)?;
        match (contents, self.kde_marker) {
            (Transfer::Copy(paths), Some(marker)) => {
                let mut flag = Vec::new();
                marker
                    .take(2)
                    .read_to_end(&mut flag)
                    .map_err(|e| format!("Could not read the cut marker: {e}"))?;
                match flag.as_slice() {
                    b"1" => Ok(Transfer::ExternalCut(paths)),
                    b"0" => Ok(Transfer::Copy(paths)),
                    _ => Err("The clipboard's file operation is unknown.".into()),
                }
            }
            (transfer, _) => Ok(transfer),
        }
    }
}

fn read(mime: &str, source: impl Read) -> Result<Transfer, String> {
    let mut text = String::new();
    source
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|err| format!("Could not read the clipboard: {err}"))?;
    if text.len() as u64 > MAX_BYTES {
        return Err("The file selection is too large to paste.".into());
    }
    if mime == FILES_CUT {
        type Record = (String, Option<(u64, u64)>);
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum CutFiles {
            One(Record),
            Many(Vec<Record>),
        }
        let records = match serde_json::from_str(&text).map_err(|_| "Could not read the cut files’ identities.")? {
            CutFiles::One(record) => vec![record],
            CutFiles::Many(records) => records,
        };
        if records.is_empty() {
            return Err("The clipboard contains no files.".into());
        }
        let mut clips = Vec::with_capacity(records.len());
        let mut seen = HashSet::new();
        for (uri, identity) in records {
            if identity.is_none() {
                return Err(MISSING_IDENTITY.into());
            }
            let path = local_path(&uri)?;
            if seen.insert(path.clone()) {
                clips.push(FileClipboard {
                    op: ClipboardOp::Cut,
                    path,
                    identity,
                });
            }
        }
        return Ok(Transfer::Cut(clips));
    }
    let mut lines = text.lines();
    let cut = if mime == GNOME_FILES {
        match lines.next() {
            Some("copy") => false,
            Some("cut") => true,
            _ => return Err("The clipboard's file operation is unknown.".into()),
        }
    } else {
        false
    };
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
    Ok(if cut {
        Transfer::ExternalCut(paths)
    } else {
        Transfer::Copy(paths)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[test]
    fn full_paths_are_joined_without_escaping_or_a_last_line_break() {
        let paths = ["/home/ada/my book/one.md", "/tmp/two\nlines", "/"].map(Path::new);
        assert_eq!(
            full_paths(paths).unwrap(),
            "/home/ada/my book/one.md\n/tmp/two\nlines\n/"
        );
        for path in ["/tmp/two\nlines", "/tmp/ spaces at both ends "] {
            assert_eq!(full_paths([Path::new(path)]).unwrap(), path);
        }
    }

    #[test]
    fn files_offers_byte_preserving_uris_and_standard_cut_marker() {
        let clip = FileClipboard {
            op: ClipboardOp::Cut,
            path: PathBuf::from(OsString::from_vec(b"/tmp/a #\xff".to_vec())),
            identity: Some((1, 9)),
        };
        let item = offer(std::slice::from_ref(&clip));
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
        assert_eq!(bytes(KDE_CUT), b"1");
        assert_eq!(bytes(GNOME_FILES), b"cut\nfile:///tmp/a%20%23%FF");
        assert!(matches!(read(FILES_CUT, bytes(FILES_CUT)), Ok(Transfer::Cut(decoded)) if decoded == [clip]));
    }

    #[test]
    fn every_selected_item_is_offered_in_order_with_its_own_cut_identity() {
        let clips = [("one note", 1), ("two", 2)].map(|(name, inode)| FileClipboard {
            op: ClipboardOp::Cut,
            path: PathBuf::from("/tmp").join(name),
            identity: Some((1, inode)),
        });
        let item = offer(&clips);
        for entry in item.entries() {
            if let ClipboardEntry::Mime(mime, payload) = entry {
                match *mime {
                    URI_LIST => assert_eq!(payload, b"file:///tmp/one%20note\r\nfile:///tmp/two\r\n"),
                    GNOME_FILES => assert_eq!(payload, b"cut\nfile:///tmp/one%20note\nfile:///tmp/two"),
                    FILES_CUT => {
                        assert!(matches!(read(mime, payload.as_slice()), Ok(Transfer::Cut(items)) if items == clips));
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn kde_cut_requires_a_valid_marker_alongside_the_uri_list() {
        let read = |marker: &'static [u8]| {
            ClipboardOffer {
                mime: URI_LIST,
                data: Box::new(&b"file:///tmp/file"[..]),
                kde_marker: Some(Box::new(marker)),
            }
            .read()
        };
        assert!(matches!(read(b"1"), Ok(Transfer::ExternalCut(paths)) if paths == [PathBuf::from("/tmp/file")]));
        assert!(matches!(read(b"0"), Ok(Transfer::Copy(_))));
        assert!(read(b"10").is_err());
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
        assert!(
            matches!(read(GNOME_FILES, &b"cut\nfile:///one"[..]), Ok(Transfer::ExternalCut(paths)) if paths == [PathBuf::from("/one")])
        );
        assert!(read(GNOME_FILES, &b"cut\nfile:///one\nfile://remote/two"[..]).is_err());
    }

    #[test]
    fn files_are_offered_by_any_format_paste_reads_and_the_contents_stay_unread() {
        let unread = || panic!("the offer names its formats");
        for mime in PASTED {
            assert!(files_offered(Some(vec!["text/plain".into(), mime.into()]), unread));
        }
        for types in [vec![], vec!["text/plain".into(), KDE_CUT.into()]] {
            assert!(!files_offered(Some(types), unread));
        }
    }
}
