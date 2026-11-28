// SPDX-License-Identifier: MIT
//! Path normalization, URI percent-encoding/decoding, breadcrumbs, and entry-name validation.

use std::{
    env,
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::{Component, Path, PathBuf},
};

pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn trash_root() -> PathBuf {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home_dir().join(".local/share"));
    data.join("Trash")
}

pub fn breadcrumbs(path: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    if let Ok(rel) = path.strip_prefix(home) {
        let mut out = vec![("~".into(), home.to_path_buf())];
        let mut acc = home.to_path_buf();
        for comp in rel.components() {
            if let Component::Normal(seg) = comp {
                acc.push(seg);
                out.push((seg.to_string_lossy().into_owned(), acc.clone()));
            }
        }
        return out;
    }

    let mut out = vec![("/".into(), PathBuf::from("/"))];
    let mut acc = PathBuf::from("/");
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            acc.push(seg);
            out.push((seg.to_string_lossy().into_owned(), acc.clone()));
        }
    }
    out
}

/// Up to two ancestor directories shown to the left of `current_dir` in Miller columns, stopping
/// at `home` (or filesystem root). Pure path arithmetic with no disk I/O.
pub fn miller_ancestors(current_dir: &Path, home: &Path) -> Vec<PathBuf> {
    let mut ancestors: Vec<PathBuf> = Vec::new();
    let mut cursor = current_dir;
    if current_dir != home {
        while let Some(parent) = cursor.parent() {
            if parent == cursor || ancestors.len() >= 2 {
                break;
            }
            ancestors.push(parent.to_path_buf());
            if parent == home {
                break;
            }
            cursor = parent;
        }
    }
    ancestors.reverse();
    ancestors
}

pub fn display_path(path: &Path, home: &Path) -> String {
    if path == home {
        "~".into()
    } else if let Ok(rel) = path.strip_prefix(home) {
        format!("~/{}", rel.display())
    } else {
        path.display().to_string()
    }
}

fn decode_percent_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Decodes a percent-encoded path byte for byte, so names that are not UTF-8 survive.
pub(super) fn decode_percent_path(input: &str) -> PathBuf {
    PathBuf::from(OsString::from_vec(decode_percent_bytes(input)))
}

pub fn encode_percent_path(path: &Path) -> String {
    let mut out = String::new();
    for b in path.as_os_str().as_encoded_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn expand_path(raw: &str, home: &Path, current: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(uri) = trimmed.strip_prefix("file://") {
        // file:///path, file://localhost/path, or file://host/path: the path starts at the first slash.
        let path = uri.find('/').map_or("/", |at| &uri[at..]);
        return normalize_path(&decode_percent_path(path));
    }
    if trimmed.is_empty() || trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return normalize_path(&home.join(rest));
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        normalize_path(p)
    } else {
        normalize_path(&current.join(p))
    }
}

pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                // `link/..` is the parent of the link's target, not the folder holding the link.
                if fs::symlink_metadata(&out).is_ok_and(|m| m.file_type().is_symlink())
                    && let Ok(real) = fs::canonicalize(&out)
                {
                    out = real;
                }
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

pub fn rename_stem_end(name: &str, is_dir: bool) -> usize {
    if is_dir {
        return name.len();
    }
    let Some(dot) = name.rfind('.') else {
        return name.len();
    };
    if dot == 0 {
        // Hidden file without an extension (e.g. ".bashrc")
        name.len()
    } else {
        dot
    }
}

pub fn validate_entry_name(name: &str) -> Result<String, String> {
    // The name is kept as typed: spaces at either end are part of it.
    if name.trim().is_empty() {
        return Err("Name cannot be empty.".into());
    }
    if name == "." || name == ".." {
        return Err("Invalid name.".into());
    }
    if name.contains('/') || name.contains('\0') {
        return Err("Name cannot contain slashes.".into());
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::test_support::temp_dir;

    #[test]
    fn breadcrumbs_and_path_expansion() {
        let home = Path::new("/home/alex");
        assert_eq!(breadcrumbs(home, home), vec![("~".into(), PathBuf::from("/home/alex"))]);
        assert_eq!(
            breadcrumbs(Path::new("/home/alex/Code/crowbaros"), home),
            vec![
                ("~".into(), PathBuf::from("/home/alex")),
                ("Code".into(), PathBuf::from("/home/alex/Code")),
                ("crowbaros".into(), PathBuf::from("/home/alex/Code/crowbaros")),
            ]
        );
        assert_eq!(
            expand_path("~/Code", home, Path::new("/tmp")),
            PathBuf::from("/home/alex/Code")
        );
        assert_eq!(
            expand_path("file:///home/alex/My%20Docs", home, home),
            PathBuf::from("/home/alex/My Docs")
        );
        assert_eq!(rename_stem_end("report.pdf", false), 6);
        assert_eq!(rename_stem_end(".bashrc", false), 7);
        assert_eq!(rename_stem_end("archive.tar.gz", false), 11);
        assert_eq!(rename_stem_end("v1.0", true), 4);
    }

    #[test]
    fn parent_of_a_link_is_the_parent_of_its_target() {
        let root = temp_dir("link-parent");
        fs::create_dir_all(root.join("a/b")).unwrap();
        std::os::unix::fs::symlink(root.join("a/b"), root.join("link")).unwrap();
        let canon = fs::canonicalize(&root).unwrap();

        assert_eq!(normalize_path(&canon.join("link/..")), canon.join("a"));
        assert_eq!(normalize_path(&canon.join("a/b/..")), canon.join("a"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn file_uris_with_a_host_keep_their_path() {
        let home = Path::new("/home/alex");
        assert_eq!(expand_path("file://laptop/tmp/x", home, home), PathBuf::from("/tmp/x"));
        assert_eq!(
            expand_path("file://localhost/tmp/x", home, home),
            PathBuf::from("/tmp/x")
        );
    }

    #[test]
    fn rename_keeps_spaces_the_person_typed() {
        assert_eq!(validate_entry_name("foo ").unwrap(), "foo ");
        assert!(validate_entry_name("   ").is_err());
    }

    #[test]
    fn miller_ancestors_caps_at_two_and_stops_at_home() {
        let home = Path::new("/home/alex");
        assert!(miller_ancestors(home, home).is_empty());
        assert_eq!(
            miller_ancestors(Path::new("/home/alex/Code"), home),
            vec![PathBuf::from("/home/alex")]
        );
        assert_eq!(
            miller_ancestors(Path::new("/home/alex/Code/crowbaros/apps"), home),
            vec![
                PathBuf::from("/home/alex/Code"),
                PathBuf::from("/home/alex/Code/crowbaros"),
            ]
        );
        assert!(miller_ancestors(Path::new("/"), home).is_empty());
    }
}
