// SPDX-License-Identifier: MIT
use crowbar_protocol::{launcher::MAX_LAUNCH_ARG_BYTES, lever::UpdateProject};
use std::path::{Path, PathBuf};

fn scheme(address: &str) -> Option<(&str, &str)> {
    let (name, rest) = address.split_once(':')?;
    (name.starts_with(|ch: char| ch.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.')))
    .then_some((name, rest))
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn position(text: &str) -> bool {
    let Some(line) = text.strip_prefix('L') else {
        return false;
    };
    match line.split_once('C') {
        Some((line, column)) => digits(line) && digits(column),
        None => digits(line),
    }
}

fn without_line(address: &str) -> &str {
    let Some((path, suffix)) = address.rsplit_once(':') else {
        return address;
    };
    if path.is_empty() {
        return address;
    }
    if let Some((start, end)) = suffix.split_once('-')
        && digits(start)
        && digits(end)
    {
        return path;
    }
    if !digits(suffix) {
        return address;
    }
    match path.rsplit_once(':') {
        Some((file, line)) if !file.is_empty() && digits(line) => file,
        _ => path,
    }
}

fn decode(address: &str) -> Option<String> {
    let address = match address.split_once('#') {
        Some((path, anchor)) => {
            let numbered = match anchor.split_once('-') {
                Some((start, end)) => position(start) && position(end),
                None => position(anchor),
            };
            numbered.then_some(path)?
        }
        None => address,
    };
    if address.contains(['?', '#', '<', '>', '\\']) || address.trim() != address {
        return None;
    }
    let local = match scheme(address) {
        Some((name, rest)) if name.eq_ignore_ascii_case("file") => {
            if rest.starts_with('/') {
                let path = crowbar_fs::parse_file_uri(without_line(address).as_ref()).ok()??;
                return path.into_os_string().into_string().ok();
            }
            without_line(rest)
        }
        Some((name, _)) if name.contains('.') && without_line(address) == name => name,
        Some(_) => return None,
        None => without_line(address),
    };
    let decoded = String::from_utf8(crowbar_fs::percent_decode_strict(local.as_bytes()).ok()?).ok()?;
    (scheme(&decoded).is_none() && local.starts_with('/') == decoded.starts_with('/')).then_some(decoded)
}

pub(super) fn local_destination(target: &str) -> bool {
    scheme(target).is_none_or(|(name, _)| name.eq_ignore_ascii_case("file"))
}

pub(crate) fn resolve(address: &str, folder: Option<&str>) -> Option<String> {
    let local = decode(address)?;
    if local.is_empty()
        || local == "~"
        || local.starts_with("~/")
        || local.starts_with("//")
        || local.chars().any(UpdateProject::unsafe_character)
    {
        return None;
    }
    let path = Path::new(&local);
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        let dir = Path::new(folder?);
        if !dir.is_absolute() {
            return None;
        }
        dir.join(path)
    };
    let mut path: PathBuf = path.components().collect();
    if local.ends_with('/') || local.ends_with("/.") {
        path.push("");
    }
    let path = path.into_os_string().into_string().ok()?;
    (path.len() <= MAX_LAUNCH_ARG_BYTES && !path.chars().any(UpdateProject::unsafe_character)).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_link_can_name_a_folder_a_file_or_a_line_but_only_unescaped_line_numbers_are_removed() {
        for (address, expected) in [
            (".", "/work/Books"),
            ("./notes/", "/work/Books/notes/"),
            ("../next/report.md:42", "/work/Books/../next/report.md"),
            ("src/main.rs:42:7", "/work/Books/src/main.rs"),
            ("src/main.rs#L42", "/work/Books/src/main.rs"),
            ("main.rs#L42C7", "/work/Books/main.rs"),
            ("main.rs:42-50", "/work/Books/main.rs"),
            ("src/main.rs#L42-L50", "/work/Books/src/main.rs"),
            ("file:///work/Books/a.rs#L42C5-L50C8", "/work/Books/a.rs"),
            ("file:src/main.rs%23L42", "/work/Books/src/main.rs#L42"),
            ("file:./plan%3A42.md", "/work/Books/plan:42.md"),
            ("./plan%3A42.md", "/work/Books/plan:42.md"),
            ("./What%20now%3F.md", "/work/Books/What now?.md"),
            ("main.rs:42:7", "/work/Books/main.rs"),
            ("/work/Books/src/main.rs:42:7", "/work/Books/src/main.rs"),
            ("file:///work/Books/plan%3A42%3A7", "/work/Books/plan:42:7"),
            ("file:///work/Books/plan%3A42:7:9", "/work/Books/plan:42"),
            ("./README:42", "/work/Books/README"),
            ("file:README:42", "/work/Books/README"),
            ("file:42", "/work/Books/42"),
            ("file:Chapter%201", "/work/Books/Chapter 1"),
            ("docs/plan%3A42", "/work/Books/docs/plan:42"),
            ("docs/x:line", "/work/Books/docs/x:line"),
            ("file://localhost/tmp/version%3A42:7", "/tmp/version:42"),
            ("file:/tmp/%23list%3F", "/tmp/#list?"),
            ("file:///tmp/100%25%2520done", "/tmp/100%%20done"),
            ("/tmp/-x+y:42", "/tmp/-x+y"),
            ("/", "/"),
        ] {
            assert_eq!(
                resolve(address, Some("/work/Books")).as_deref(),
                Some(expected),
                "{address}"
            );
        }
    }

    #[test]
    fn unsupported_unsafe_and_unresolved_targets_never_reach_the_launcher() {
        for address in [
            "",
            "file:",
            "https://example.org/file:42",
            "http:42",
            "~/Documents/plan.md",
            "%7E/Documents/plan.md",
            "mailto:a@example.org",
            "tel:42",
            "README:42",
            "ssh://example.org/home",
            "custom+scheme:doc",
            "data:image/png,AAA",
            "javascript:alert(1)",
            "crowbar-thread://t-abc",
            "file://host/secret",
            "file://localhost",
            "file://localhost:43/path",
            "file:////host/secret",
            "//host/share",
            "%2Fetc/passwd",
            "https%3A//example.org/file",
            "file:%2Fhome/file",
            "file:mailto:user",
            "file:///x?download=1",
            "guide#part",
            "guide#L",
            "guide#L42C",
            "guide#L2C8-L",
            "guide#L2#L3",
            "guide#L42?query",
            "#L32",
            "notes/Chapter #3.md",
            "What now?.md",
            "plan%3A42.md",
            "file:plan%3A42.md",
            "#section",
            "bad%",
            "wrong%zz",
            "raw%FF",
            "bad%00name",
            "/tmp/\ntext",
            "file:///tmp/a%0D",
            "file:///tmp/%E2%80%AEfile",
            "bad\\name",
            " /tmp/guide",
            "https://example.org\\@other.example/path",
        ] {
            assert_eq!(resolve(address, Some("/work/Books")), None, "{address:?}");
        }
        for folder in [None, Some(""), Some("relative"), Some("/unsafe\nfolder")] {
            assert_eq!(resolve("docs/file.md", folder), None);
            assert_eq!(resolve("/docs/file.md", folder).as_deref(), Some("/docs/file.md"));
        }
        assert!(resolve(&"x".repeat(MAX_LAUNCH_ARG_BYTES), Some("/")).is_none());
    }

    proptest! {
        #[test]
        fn an_encoded_document_names_the_same_bytes_once_with_or_without_a_line_number(
            folder in "/[a-zA-Z0-9/ ]{1,24}/work",
            name in "[a-zA-Z0-9% +?#é中_()-]{1,48}",
            line in 1..=u32::MAX,
            column in 1..=u32::MAX,
        ) {
            let folder: PathBuf = Path::new(&folder).components().collect();
            let folder = folder.to_str().unwrap();
            let file = format!("docs/{name}.md");
            let encoded = crowbar_fs::percent_encode_path(Path::new(&file));
            let expected = format!("{folder}/{file}");
            for path in [encoded.clone(), format!("./{encoded}"), format!("file:{encoded}")] {
                for target in [
                    &path,
                    &format!("{path}:{line}"),
                    &format!("{path}:{line}:{column}"),
                    &format!("{path}#L{line}"),
                    &format!("{path}#L{line}C{column}"),
                    &format!("{path}#L{line}-L{line}"),
                    &format!("{path}:{line}-{line}"),
                ] {
                    prop_assert_eq!(resolve(target, Some(folder)), Some(expected.clone()));
                    prop_assert_eq!(resolve(target, None), None);
                }
            }
            for prefix in ["", "file:", "FiLe://", "file://LOCALHOST"] {
                let target = format!("{prefix}/dir/{encoded}:{line}");
                for origin in [Some(folder), None] {
                    prop_assert_eq!(resolve(&target, origin), Some(format!("/dir/{file}")));
                }
            }
        }
    }
}
