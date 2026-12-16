// SPDX-License-Identifier: MIT
use crowbar_fs::FileTarget;
use std::io;
use std::path::Path;

const MAX_BYTES: u64 = 32 * 1024 * 1024;

pub(crate) fn remaining_bytes(len: usize) -> usize {
    (MAX_BYTES as usize).saturating_sub(len)
}

pub(crate) fn read(path: &Path) -> io::Result<String> {
    let bytes = crowbar_fs::read_regular_bounded(path, MAX_BYTES).map_err(|err| match err {
        crowbar_fs::ReadError::NotRegularFile => io::Error::other("Choose a regular file"),
        crowbar_fs::ReadError::TooLarge { .. } => io::Error::other("Choose a regular file up to 32 MiB"),
        crowbar_fs::ReadError::NotFound(e)
        | crowbar_fs::ReadError::PermissionDenied(e)
        | crowbar_fs::ReadError::Io(e) => e,
    })?;
    if bytes.contains(&0) {
        return Err(io::Error::other("Expected a text file up to 32 MiB"));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::other("Expected UTF-8 text"))
}

pub(crate) fn load(path: &Path) -> io::Result<(FileTarget, String)> {
    let target = FileTarget::inspect(&path.canonicalize()?)?;
    let text = read(target.path())?;
    target.verify()?;
    Ok((target, text))
}

pub(crate) fn save(target: &FileTarget, text: &str) -> io::Result<FileTarget> {
    if text.len() as u64 > MAX_BYTES || text.contains('\0') {
        return Err(io::Error::other("Save UTF-8 text up to 32 MiB without NUL bytes"));
    }
    target.write(text.as_bytes())
}

pub(crate) fn cli_paths(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::path::PathBuf> {
    args.map(std::path::PathBuf::from).collect()
}

pub(crate) fn prose(path: Option<&Path>) -> Option<crowbar_spelling::prose::Prose> {
    use crowbar_spelling::prose::Prose;

    let Some(path) = path else { return Some(Prose::Plain) };
    match path.extension() {
        Some(ext) if ext.eq_ignore_ascii_case("txt") => Some(Prose::Plain),
        Some(ext) if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") => Some(Prose::Markdown),
        None => match path.file_name()?.to_str()?.to_ascii_lowercase().as_str() {
            "readme" | "changelog" | "contributing" | "authors" | "news" | "license" => Some(Prose::Markdown),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn language(path: Option<&Path>) -> &'static str {
    match path.and_then(Path::extension).and_then(|ext| ext.to_str()) {
        Some("md" | "markdown") => "markdown",
        Some("json") => "json",
        Some("toml") => "toml",
        Some("yaml" | "yml") => "yaml",
        Some("sh" | "bash") => "bash",
        Some("rs") => "rust",
        Some("py") => "python",
        _ => "text",
    }
}

/// Return a match in the UTF-16 coordinates used by the native input handler.
pub(crate) fn next_match(text: &str, query: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let start = text[cursor..]
        .find(query)
        .map(|i| i + cursor)
        .or_else(|| text.find(query))?;
    let start = text[..start].encode_utf16().count();
    Some(start..start + query.encode_utf16().count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Read;

    #[test]
    fn suggestions_cannot_grow_a_document_past_the_save_limit() {
        assert_eq!(remaining_bytes(32 * 1024 * 1024 - 1), 1);
        assert_eq!(remaining_bytes(32 * 1024 * 1024), 0);
        assert_eq!(remaining_bytes(32 * 1024 * 1024 + 1), 0);
    }

    #[test]
    fn spelling_requires_a_known_prose_name_even_when_highlighting_falls_back_to_text() {
        use crowbar_spelling::prose::Prose;
        assert_eq!(prose(None), Some(Prose::Plain));
        for name in ["notes.txt", "letters.TXT"] {
            assert_eq!(prose(Some(Path::new(name))), Some(Prose::Plain));
        }
        for name in [
            "Notes.md",
            "FILE.MARKDOWN",
            "README",
            "readme",
            "CONTRIBUTING",
            "ChangeLog",
            "Authors",
            "NEWS",
            "LICENSE",
        ] {
            assert_eq!(prose(Some(Path::new(name))), Some(Prose::Markdown));
        }
        for name in [
            "README.rs",
            "unknown",
            ".env",
            "file.txt.bak",
            "settings.ini",
            "Cargo.toml",
            "lock.json",
            "build.sh",
            "Makefile",
            "notes.yaml",
            "README.md.orig",
        ] {
            assert_eq!(prose(Some(Path::new(name))), None, "{name}");
        }
    }

    #[test]
    fn replacement_leaves_old_open_descriptor_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note");
        let target = save(&FileTarget::inspect(&path).unwrap(), "first").unwrap();
        let mut original = File::open(&path).unwrap();
        save(&target, "second").unwrap();
        let mut text = String::new();
        original.read_to_string(&mut text).unwrap();
        assert_eq!(text, "first");
        assert_eq!(read(&path).unwrap(), "second");
    }

    #[test]
    fn refuses_binary_data_and_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binary");
        fs::write(&path, b"a\0b").unwrap();
        assert!(read(&path).is_err());
        let file = File::create(dir.path().join("large")).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        assert!(read(&dir.path().join("large")).is_err());
        assert!(read(Path::new("/dev/null")).is_err());
        assert!(FileTarget::inspect(dir.path()).is_err());
    }

    #[test]
    fn cli_preserves_each_path_including_non_utf8_names() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let args = [OsString::from("two words.md"), OsString::from_vec(vec![0xff])];
        assert_eq!(cli_paths(args.clone().into_iter()), args.map(std::path::PathBuf::from));
        assert!(cli_paths(std::iter::empty()).is_empty());
    }

    #[test]
    fn find_wraps_and_returns_native_input_offsets() {
        assert_eq!(next_match("🌱abc abc", "abc", 7), Some(6..9));
        assert_eq!(next_match("🌱abc abc", "abc", 11), Some(2..5));
        assert_eq!(next_match("🌱", "", 0), None);
    }
}
