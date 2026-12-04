// SPDX-License-Identifier: MIT
//! Parity test enforcing ADR 0049: Studio Settings must read and write
//! appearance solely through `crowbar-actions`, never with file-writing or
//! `ThemeStore::apply_theme` code of its own.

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

/// Strips `#[cfg(test)] mod ... { ... }` blocks from a Rust source file while
/// preserving all production code (including lines after `#[cfg(test)] use ...;`).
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
fn production_source_keeps_code_after_cfg_test_imports_and_strips_test_modules() {
    let sample = r#"
#[cfg(test)]
use something::TestHelper;

#[cfg(test)]
mod external_tests;

pub fn real_code() {
    let _ = "appearance.json";
}

#[cfg(test)]
mod tests {
    fn helper() {
        let _ = "current-theme.json";
    }
}
"#;
    let prod = production_source(sample);
    assert!(
        prod.contains("appearance.json"),
        "must keep production code after #[cfg(test)] use and out-of-line mod"
    );
    assert!(
        !prod.contains("current-theme.json"),
        "must strip #[cfg(test)] mod tests"
    );
}

#[test]
fn studio_settings_writes_no_appearance_files_with_code_of_its_own() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    assert!(!files.is_empty());

    let forbidden = [
        "appearance.json",
        "appearance.lock",
        "current-theme.json",
        "theme.ini",
        "colors.css",
        "wallpaper.raw",
        "wallpaper::FILE_NAME",
        "apply_theme(",
        "sync_theme_store",
        "ThemeStore::for_user",
        "ThemeStore::new",
    ];

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read source file");
        let prod = production_source(&content);
        for needle in forbidden {
            if prod.contains(needle) {
                violations.push(format!(
                    "{}: contains forbidden appearance writer token '{needle}'",
                    path.display()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Studio Settings must delegate appearance persistence to crowbar-actions (ADR 0049):\n{}",
        violations.join("\n")
    );
}

#[test]
fn studio_settings_lists_snapshots_through_crowbar_actions_not_sudo() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let storage_path = manifest_dir.join("src/storage.rs");
    let content = fs::read_to_string(&storage_path).expect("read src/storage.rs");
    let prod = production_source(&content);

    assert!(
        prod.contains("crowbar_actions::snapshots::list"),
        "src/storage.rs must list system snapshots through crowbar_actions::snapshots::list (ADR 0049, ADR 0054)"
    );
    assert!(
        !prod.contains("\"-n\""),
        "src/storage.rs must not invoke `sudo -n` to list snapshots"
    );
}
