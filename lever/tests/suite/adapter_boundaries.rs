//! Harness adapter boundaries, read from Lever's own source: the ACP adapter
//! names no specific harness, and the Claude Code adapter names no other
//! adapter.

use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("read an adapter's source directory") {
            let path = entry.expect("read a directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn starts_with_segment(path: &str, module: &str) -> bool {
    path.strip_prefix(module)
        .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn group_members(group: &str) -> Vec<&str> {
    let mut members = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (at, c) in group.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => {
                members.push(&group[start..at]);
                return members;
            }
            '}' => depth -= 1,
            ',' if depth == 0 => {
                members.push(&group[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    members
}

fn names_module(source: &str, module: &str) -> bool {
    let code: String = source.chars().filter(|c| !c.is_whitespace()).collect();
    ["crate::", "super::"].iter().any(|root| {
        code.match_indices(root).any(|(at, _)| {
            let rest = &code[at + root.len()..];
            match rest.strip_prefix('{') {
                Some(group) => group_members(group)
                    .iter()
                    .any(|member| starts_with_segment(member, module)),
                None => starts_with_segment(rest, module),
            }
        })
    })
}

#[test]
fn the_acp_adapter_names_no_harness_and_the_claude_code_adapter_names_no_other_adapter() {
    assert!(names_module("use crate::opencode;", "opencode"));
    assert!(names_module("crate::claude::format::sanitize(text)", "claude"));
    assert!(names_module("use super::super::opencode::provider_name;", "opencode"));
    assert!(names_module(
        "use crate::{\n    mcp::{self, McpServerSpec},\n    opencode,\n};",
        "opencode"
    ));
    assert!(!names_module("use crate::acp_schema::Thing;", "acp"));
    assert!(!names_module("use crate::{mcp::{acp}, sys};", "acp"));
    assert!(!names_module(
        "/// As OpenCode's `opencode/session/child_update` has it.",
        "opencode"
    ));

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let rules: [(&str, &[&str]); 2] = [("acp", &["opencode", "claude"]), ("claude", &["acp", "opencode"])];
    let mut found = Vec::new();
    for (adapter, forbidden) in rules {
        let files = rust_files(&src.join(adapter));
        assert!(!files.is_empty(), "no Rust source under src/{adapter}");
        for file in files {
            let source = fs::read_to_string(&file).expect("read a source file");
            let name = file.strip_prefix(&src).expect("a file under src").display().to_string();
            for module in forbidden {
                if names_module(&source, module) {
                    found.push(format!("src/{name} names the `{module}` module"));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "a harness adapter reaches into another harness's module:\n{}",
        found.join("\n")
    );
}
