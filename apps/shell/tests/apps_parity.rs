// SPDX-License-Identifier: MIT
//! Parity test enforcing ADR 0049: the shell's launcher must delegate desktop
//! entry discovery/parsing/merging and Base launcher `launch` requests to
//! `crowbar-actions` (`crowbar_actions::apps`), never maintaining a separate
//! `.desktop` parser or bespoke `launch` wire request.

use std::fs;
use std::path::{Path, PathBuf};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read src directory") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Strips `#[cfg(test)] mod ... { ... }` blocks while preserving production code.
fn production_source(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if source[i..].starts_with("#[cfg(test)]") {
            let mut j = i + "#[cfg(test)]".len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if source[j..].starts_with("mod ")
                && let Some(rel_open) = source[j..].find('{')
                && !source[j..j + rel_open].contains(';')
            {
                let mut k = j + rel_open;
                let mut depth: usize = 0;
                let mut in_str = false;
                let mut escape = false;
                let mut in_line_comment = false;
                while k < bytes.len() {
                    let b = bytes[k];
                    if in_line_comment {
                        if b == b'\n' {
                            in_line_comment = false;
                        }
                        k += 1;
                        continue;
                    }
                    if in_str {
                        if escape {
                            escape = false;
                        } else if b == b'\\' {
                            escape = true;
                        } else if b == b'"' {
                            in_str = false;
                        }
                        k += 1;
                        continue;
                    }
                    if b == b'/' && k + 1 < bytes.len() && bytes[k + 1] == b'/' {
                        in_line_comment = true;
                        k += 2;
                        continue;
                    }
                    if b == b'"' {
                        in_str = true;
                        k += 1;
                        continue;
                    }
                    if b == b'{' {
                        depth += 1;
                    } else if b == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    k += 1;
                }
                i = k;
                continue;
            }
        }
        let ch = source[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[test]
fn shell_launcher_delegates_catalog_and_launch_to_crowbar_actions() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    assert!(!files.is_empty());

    let catalog = production_source(&fs::read_to_string(src_dir.join("catalog.rs")).expect("read src/catalog.rs"));
    assert!(
        catalog.contains("crowbar_actions::apps"),
        "src/catalog.rs must delegate desktop-entry discovery and merging to crowbar_actions::apps (ADR 0049)"
    );
    assert!(
        !catalog.contains("[Desktop Entry]"),
        "src/catalog.rs must not carry a separate [Desktop Entry] parser"
    );

    let launcher_client = production_source(
        &fs::read_to_string(src_dir.join("launcher_client.rs")).expect("read src/launcher_client.rs"),
    );
    assert!(
        launcher_client.contains("crowbar_actions::apps::launch_desktop_at"),
        "src/launcher_client.rs must delegate desktop launch requests to crowbar_actions::apps::launch_desktop_at (ADR 0049)"
    );
    assert!(
        !launcher_client.contains("\"op\": \"launch\""),
        "src/launcher_client.rs must not construct bespoke launch socket payloads"
    );
}
