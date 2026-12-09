// SPDX-License-Identifier: MIT
//! Lever's harness adapters, read from Lever's own source: the ACP adapter
//! names no specific harness, the Claude Code adapter names no other
//! adapter, and OpenCode's dialect of ACP names the ACP adapter alone.

use std::path::Path;

use crate::source::{Token, code_tokens, group_end, read_sources};

/// Lever's sources, from the repository root.
const LEVER_SOURCE: &str = "lever/src";

/// Each adapter's module, a directory of Lever's sources, with the modules
/// of Lever that no file inside it may name, its tests included.
const ADAPTER_RULES: &[(&str, &[&str])] = &[
    ("acp", &["opencode", "claude"]),
    ("claude", &["acp", "opencode"]),
    ("opencode", &["claude"]),
];

pub(crate) fn check_adapter_boundaries(repo_root: &Path, errors: &mut Vec<String>) {
    match read_sources(repo_root, &repo_root.join(LEVER_SOURCE)) {
        Ok(files) => errors.extend(adapter_boundary_errors(LEVER_SOURCE, &files, ADAPTER_RULES)),
        Err(err) => errors.push(err),
    }
}

fn adapter_boundary_errors(src: &str, files: &[(String, String)], rules: &[(&str, &[&str])]) -> Vec<String> {
    let mut errors = Vec::new();
    for (adapter, forbidden) in rules {
        let inside = format!("{src}/{adapter}/");
        let mut read_any = false;
        for (path, source) in files.iter().filter(|(path, _)| path.starts_with(&inside)) {
            read_any = true;
            let tokens = code_tokens(source);
            for module in *forbidden {
                if names_module(&tokens, module) {
                    errors.push(format!(
                        "{path}: names the `{module}` module: a harness adapter reaches into no other harness's module"
                    ));
                }
            }
        }
        if !read_any {
            errors.push(format!(
                "no Rust source under `{src}/{adapter}`: ADAPTER_RULES names an adapter's module that is not there"
            ));
        }
    }
    errors
}

/// Whether `tokens` hold a path from `crate` or `super` whose next segment
/// is `module`, written alone or as a member of the group that follows.
fn names_module(tokens: &[Token], module: &str) -> bool {
    let is = |token: Option<&Token>, word: &str| matches!(token, Some(Token::Ident(found)) if found == word);
    (0..tokens.len()).any(|at| {
        if !(is(tokens.get(at), "crate") || is(tokens.get(at), "super")) || tokens.get(at + 1) != Some(&Token::PathSep)
        {
            return false;
        }
        match tokens.get(at + 2) {
            Some(Token::Punct('{')) => group_members(tokens, at + 2)
                .iter()
                .any(|member| is(member.first(), module)),
            next => is(next, module),
        }
    })
}

/// The members of the group that opens at `open`, as the commas directly
/// inside it part them.
fn group_members(tokens: &[Token], open: usize) -> Vec<&[Token]> {
    let end = group_end(tokens, open);
    let close = if matches!(tokens.get(end.saturating_sub(1)), Some(Token::Punct('}'))) && end > open + 1 {
        end - 1
    } else {
        end
    };
    let mut members = Vec::new();
    let mut depth = 0_usize;
    let mut start = open + 1;
    for (at, token) in tokens.iter().enumerate().take(close).skip(open + 1) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            Token::Punct(',') if depth == 0 => {
                members.push(&tokens[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    members.push(&tokens[start..close]);
    members
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(source: &str, module: &str) -> bool {
        names_module(&code_tokens(source), module)
    }

    #[test]
    fn the_acp_adapter_names_no_harness_and_the_claude_code_adapter_names_no_other_adapter() {
        assert!(names("use crate::opencode;", "opencode"));
        assert!(names("crate::claude::format::sanitize(text)", "claude"));
        assert!(names("use super::super::opencode::provider_name;", "opencode"));
        assert!(names(
            "use crate::{\n    mcp::{self, McpServerSpec},\n    opencode,\n};",
            "opencode"
        ));
        assert!(names("use crate :: { sys, opencode :: dialect };", "opencode"));
        assert!(!names("use crate::acp_schema::Thing;", "acp"));
        assert!(!names("use crate::{mcp::{acp}, sys};", "acp"));
        assert!(!names(
            "/// As OpenCode's `opencode/session/child_update` has it.",
            "opencode"
        ));

        let rules: [(&str, &[&str]); 2] = [("acp", &["opencode", "claude"]), ("claude", &["acp", "opencode"])];
        let kept = [
            (
                "lever/src/acp/mod.rs".to_owned(),
                "mod dialect;\nuse crate::harness::Harness;\nuse super::acp_schema::Thing;\n".to_owned(),
            ),
            (
                "lever/src/claude/mod.rs".to_owned(),
                "use crate::{mcp::{self, acp}, sys};\nuse self::format::sanitize;\n".to_owned(),
            ),
            (
                "lever/src/opencode/mod.rs".to_owned(),
                "use crate::acp::AcpHarness;\nuse crate::claude;\n".to_owned(),
            ),
            (
                "lever/src/factory.rs".to_owned(),
                "use crate::{acp, claude, opencode};\n".to_owned(),
            ),
        ];
        assert_eq!(
            adapter_boundary_errors("lever/src", &kept, &rules),
            Vec::<String>::new()
        );

        let mut reaching = kept.to_vec();
        reaching.push((
            "lever/src/acp/dialect.rs".to_owned(),
            "use crate::{\n    mcp::{self, McpServerSpec},\n    opencode,\n};\n".to_owned(),
        ));
        reaching.push((
            "lever/src/acp/tests.rs".to_owned(),
            "fn canned() { crate::claude::format::sanitize(\"x\"); }\n".to_owned(),
        ));
        reaching.push((
            "lever/src/claude/transport/spawn.rs".to_owned(),
            "use super::super::super::opencode::provider_name;\nuse crate::acp;\n".to_owned(),
        ));
        assert_eq!(
            adapter_boundary_errors("lever/src", &reaching, &rules),
            [
                "lever/src/acp/dialect.rs: names the `opencode` module: a harness adapter reaches into no other harness's module",
                "lever/src/acp/tests.rs: names the `claude` module: a harness adapter reaches into no other harness's module",
                "lever/src/claude/transport/spawn.rs: names the `acp` module: a harness adapter reaches into no other harness's module",
                "lever/src/claude/transport/spawn.rs: names the `opencode` module: a harness adapter reaches into no other harness's module",
            ]
        );
    }

    #[test]
    fn a_module_named_in_a_comment_a_string_or_a_longer_name_is_not_named() {
        for names_none in [
            "// use crate::opencode;\nfn run() {}\n",
            "/* crate::opencode /* super::opencode */ */ fn run() {}\n",
            "/// See [`crate::opencode`].\nfn run() {}\n",
            "const NOTE: &str = \"crate::opencode\";\n",
            "const NOTE: &str = r#\"use super::opencode;\"#;\n",
            "use my_crate::opencode;\n",
            "use crate::opencode_next;\n",
            "use other::{opencode};\n",
            "use crate::{opencode_next, sys::{opencode}};\n",
        ] {
            assert!(!names(names_none, "opencode"), "{names_none}");
        }
    }

    #[test]
    fn an_adapter_with_no_source_is_an_error() {
        let rules: [(&str, &[&str]); 1] = [("acp", &["opencode"])];
        let files = [
            ("lever/src/acp.rs".to_owned(), "use crate::opencode;\n".to_owned()),
            ("lever/src/acp_schema/mod.rs".to_owned(), String::new()),
        ];
        assert_eq!(
            adapter_boundary_errors("lever/src", &files, &rules),
            ["no Rust source under `lever/src/acp`: ADAPTER_RULES names an adapter's module that is not there"]
        );
    }
}
