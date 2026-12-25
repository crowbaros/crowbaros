// SPDX-License-Identifier: MIT

use super::*;
use crate::appearance::{
    AppearancePaths,
    library::{open_theme, save_theme},
    tests::ONE_BLUE_PIXEL_PNG,
};
use serde_json::{Value, json};
use std::cell::Cell;

type Answer<'a> = &'a dyn Fn(&str, &str, u64) -> Result<Vec<u8>, ActionError>;

fn read(repository: &str, stopped: &dyn Fn() -> bool, fetch: Answer<'_>) -> Result<Imported, ActionError> {
    let watch = Watch {
        cancelled: stopped,
        progress: &|_| (),
    };
    let line = Line {
        watch,
        fetch: &|url, accept, limit, _| fetch(url, accept, limit),
    };
    super::read(repository, None, false, &line)
}

const URL: &str = "https://github.com/example/omarchy-bebop-theme";
const API: &str = "https://api.github.com/repos/example/omarchy-bebop-theme";
const REV: &str = "0123456789abcdef0123456789abcdef01234567";
const ART: &str = "1111111111111111111111111111111111111111";
const COLORS: &[u8] = include_bytes!("../../../tests/omarchy/bebop.toml");
const NOTICE: &[u8] = b"MIT License\nCopyright (c) 2026 Example";

fn blob(path: &str, size: usize) -> Value {
    json!({"path":path,"type":"blob","mode":"100644","sha":REV,"size":size,"url":"https://example.org/unused"})
}

fn listing(items: &[Value]) -> Vec<u8> {
    serde_json::to_vec(&json!({"truncated":false,"tree":items})).unwrap()
}

fn folder() -> Value {
    json!({"path":"backgrounds","type":"tree","mode":"040000","sha":ART})
}

#[test]
fn github_reads_only_selected_data_from_the_same_commit_and_saves_nothing() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let executable = |name, size| {
        let mut file = blob(name, size);
        file["mode"] = json!("100755");
        file
    };
    let root = listing(&[
        blob("install.sh", 500),
        blob("hyprland.conf", 200),
        blob("preview.png", 200_000_000),
        folder(),
        executable(FILE, COLORS.len()),
        executable(MARKER, 0),
        executable("LICENSE", NOTICE.len()),
    ]);
    let mut art = (1..=17)
        .rev()
        .map(|n| blob(&format!("{n:02}.png"), ONE_BLUE_PIXEL_PNG.len()))
        .collect::<Vec<_>>();
    art.push(executable("0 #雨%?.png", ONE_BLUE_PIXEL_PNG.len()));
    art.push(blob("a.webm", 1 << 30));
    art.push(blob("a.mp4", 1 << 30));
    art.push(blob("setup.sh", 500));
    let art = listing(&art);
    let mut requests = vec![
        (format!("{API}/commits/release%2Fsummer"), COMMIT, 41, REV.as_bytes()),
        (format!("{API}/git/trees/{REV}"), TREE, MAX_TREE, &root),
    ];
    let raw = format!("https://raw.githubusercontent.com/example/omarchy-bebop-theme/{REV}");
    requests.extend([
        (format!("{raw}/colors.toml"), RAW, COLORS.len() as u64, COLORS),
        (format!("{raw}/LICENSE"), RAW, NOTICE.len() as u64, NOTICE),
        (format!("{API}/git/trees/{ART}"), TREE, MAX_TREE, art.as_slice()),
    ]);
    let names = std::iter::once("0%20%23%E9%9B%A8%25%3F.png".to_owned()).chain((1..=15).map(|n| format!("{n:02}.png")));
    for name in names {
        requests.push((
            format!("{raw}/backgrounds/{name}"),
            RAW,
            ONE_BLUE_PIXEL_PNG.len() as u64,
            &ONE_BLUE_PIXEL_PNG,
        ));
    }
    let sent = Cell::new(0);
    let draft = read(
        &format!("{URL}/tree/release/summer"),
        &|| false,
        &|url, accept, limit| {
            let (expected, header, cap, body) = &requests[sent.get()];
            assert_eq!((url, accept, limit), (expected.as_str(), *header, *cap));
            sent.set(sent.get() + 1);
            Ok(body.to_vec())
        },
    )
    .unwrap();
    assert_eq!(sent.get(), requests.len());
    assert_eq!(draft.theme.name, "Bebop");
    assert_eq!(draft.theme.pictures().len(), 16);
    assert_eq!(draft.theme.pictures()[0].name(), "0 #雨%?.png");
    assert_eq!(draft.theme.pictures()[15].name(), "15.png");
    assert!(!paths.config_dir().exists());
    let report = serde_json::to_value(&draft.report).unwrap();
    assert!(report["source"].as_str().unwrap().contains(REV));
    assert_eq!(
        report["credits"],
        "Omarchy · github.com/example/omarchy-bebop-theme · 0123456789ab · MIT License · Copyright (c) 2026 Example"
    );
    assert_eq!(report["export"], "private-pictures");
    for label in [
        "Ignored executable bits on colors.toml",
        "Ignored executable bits on light.mode",
        "Ignored executable bits on LICENSE",
        "Ignored executable bits on pictures (1)",
        "Video wallpapers (2)",
        "Beyond 16 wallpapers (2)",
        "app settings",
    ] {
        assert!(report["skipped"].as_str().unwrap().contains(label));
    }
    assert!(!report.to_string().contains("unused"));
    assert!(!report.to_string().contains(".png"));
    save_theme(&paths, &draft.theme).unwrap();
    let saved = open_theme(&paths, "bebop").unwrap();
    assert_eq!(saved.colors(), draft.theme.colors());
    assert_eq!(saved.pictures()[0].name(), "0.png");
    assert_eq!(saved.pictures()[0].verified_bytes().unwrap(), ONE_BLUE_PIXEL_PNG);
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn the_repository_and_revision_are_checked_before_any_request() {
    for url in [
        "http://github.com/a/b",
        "https://github.com.evil.example/a/b",
        "https://example.org/github.com/a/b",
        "https://unused@github.com/a/b",
        "https://github.com:443/a/b",
        "https://github.com//b",
        "https://github.com/a/..",
        "https://github.com/a/.git",
        "https://github.com/a/b?unused",
        "https://github.com/a/b#unused",
        "https://github.com/a/b/blob/main/colors.toml",
        "https://github.com/a/b/tree/",
        "https://github.com/a/b//tree/main",
        "https://github.com/a/b/tree/x//y",
        "https://github.com/a/b/tree/../unused",
        "https://github.com/a/b/tree/next%2Fitem",
        "https://github.com/a/b/tree/main?unused",
        "https://github.com/a/b/tree/x\\y",
        "https://github.com/a/b/tree/main\n",
    ] {
        let err = read(url, &|| false, &|_, _, _| panic!("unexpected network read")).unwrap_err();
        assert!(!err.message.contains("unused"));
    }
    for suffix in ["", "/", ".git"] {
        assert_eq!(
            project(&format!("{URL}{suffix}")).unwrap(),
            ("example/omarchy-bebop-theme", "HEAD")
        );
    }
    assert_eq!(project(&format!("{URL}/tree/{REV}")).unwrap().1, REV);
    assert_eq!(
        project("https://github.com/tree/tree/tree/main").unwrap(),
        ("tree/tree", "main")
    );
    assert!(project(&format!("{URL}/tree/{}", "a".repeat(129))).is_err());
}

#[test]
fn a_full_commit_pin_must_match_the_resolved_commit_in_any_letter_case() {
    for revision in [
        REV.to_owned(),
        REV.to_uppercase(),
        format!("{}{}", REV[..20].to_uppercase(), &REV[20..]),
    ] {
        for resolved in [REV, ART] {
            let url = format!("{URL}/tree/{revision}");
            let result = read(&url, &|| false, &|url, accept, _| match accept {
                COMMIT => Ok(resolved.as_bytes().to_vec()),
                TREE => {
                    assert_eq!(url, format!("{API}/git/trees/{REV}"));
                    Ok(listing(&[blob(FILE, COLORS.len())]))
                }
                RAW => Ok(COLORS.to_vec()),
                _ => panic!("unexpected request"),
            });
            assert_eq!(result.is_ok(), resolved == REV);
        }
    }
}

#[test]
fn malformed_metadata_is_refused_and_an_entry_that_cannot_be_used_is_left_out() {
    for path in ["", ".", "..", "../a.png", "/a.png", "a/b"] {
        assert!(entries(&listing(&[blob(path, 1)])).is_err());
    }
    assert_eq!(entries(&listing(&[blob("Icon\r", 0), blob(FILE, 1)])).unwrap().len(), 2);
    assert!(entries(&listing(&[blob(FILE, 1), blob(FILE, 2)])).is_err());
    assert!(entries(br#"{"truncated":true,"tree":[]}"#).is_err());
    assert!(entries(b"{").is_err());
    let many = (0..513).map(|n| blob(&n.to_string(), n)).collect::<Vec<_>>();
    assert!(entries(&listing(&many[..512])).is_ok());
    assert!(entries(&listing(&many)).is_err());
    let link = ("120000", "blob", 20);
    for (name, (mode, kind, size), skipped) in [
        (FILE, link, None),
        (FILE, ("100644", "blob", MAX_PALETTE + 1), None),
        (MARKER, link, Some("light.mode, which cannot be read")),
        (
            MARKER,
            ("100644", "blob", MAX_MARKER + 1),
            Some("light.mode, which cannot be read"),
        ),
        (
            "backgrounds",
            ("160000", "commit", 1),
            Some("The backgrounds folder, which cannot be read"),
        ),
        ("a.png", link, Some("Pictures that are only links (1)")),
        ("a.png", ("040000", "tree", 1), Some("Other background entries (1)")),
        ("Icon\r", ("100644", "blob", 0), Some("Other background entries (1)")),
        (
            "a\n.png",
            ("100644", "blob", 9),
            Some("Pictures that cannot be read (1)"),
        ),
        (
            "a\\b.png",
            ("100644", "blob", 9),
            Some("Pictures that cannot be read (1)"),
        ),
    ] {
        let wrong = json!({"path":name,"mode":mode,"type":kind,"sha":REV,"size":size});
        let mut root = vec![];
        if name != FILE {
            root.push(blob(FILE, COLORS.len()));
        }
        let is_art = ![FILE, MARKER, "backgrounds"].contains(&name);
        root.push(if is_art { folder() } else { wrong.clone() });
        let result = read(URL, &|| false, &|url, _, _| {
            if url.ends_with("/commits/HEAD") {
                return Ok(REV.as_bytes().to_vec());
            }
            if url.ends_with(REV) {
                return Ok(listing(&root));
            }
            if url.ends_with(ART) {
                return Ok(listing(std::slice::from_ref(&wrong)));
            }
            assert!(url.ends_with(FILE) && name != FILE, "unexpected download {url}");
            Ok(COLORS.to_vec())
        });
        match skipped {
            None => assert!(result.is_err(), "{name} {mode}"),
            Some(words) => {
                let report = serde_json::to_value(result.unwrap().report).unwrap();
                assert!(report["skipped"].as_str().unwrap().contains(words), "{report}");
            }
        }
    }
}

#[test]
fn a_cancelled_or_inconsistent_fetch_never_returns_a_partial_theme() {
    assert!(read(URL, &|| true, &|_, _, _| panic!("unexpected network read")).is_err());
    let cancelled = Cell::new(false);
    let result = read(URL, &|| cancelled.get(), &|_, _, _| {
        assert!(!cancelled.replace(true));
        Ok(REV.as_bytes().to_vec())
    });
    assert_eq!(result.unwrap_err().kind, crate::ErrorKind::Conflict);
    for (index, bytes) in [
        (0, b"not-a-commit".as_slice()),
        (0, ART.as_bytes()),
        (1, &[0; MAX_TREE as usize + 1]),
        (2, b"short"),
        (2, &[b'x'; COLORS.len()]),
        (2, &[b'x'; COLORS.len() + 1]),
        (4, b"truncated"),
    ] {
        let n = Cell::new(0);
        let result = read(&format!("{URL}/tree/{REV}"), &|| false, &|_, _, _| {
            let i = n.get();
            n.set(i + 1);
            if i == index {
                return Ok(bytes.to_vec());
            }
            Ok(match i {
                0 => REV.as_bytes().to_vec(),
                1 => listing(&[blob(FILE, COLORS.len()), folder()]),
                2 => COLORS.to_vec(),
                3 => listing(&[blob("corrupt.jpg", 3)]),
                _ => panic!("unexpected request"),
            })
        });
        assert!(result.is_err(), "response {index}");
        assert_eq!(n.get(), index + 1);
    }
}
