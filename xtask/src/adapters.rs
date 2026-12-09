// SPDX-License-Identifier: MIT
//! Lever's harness adapters, read from Lever's own source: the ACP adapter
//! names no specific harness, the Claude Code adapter names no other
//! adapter, OpenCode's dialect of ACP names the ACP adapter alone, and
//! Lever's core outside the adapters and `factory.rs` names no `HarnessKind`
//! variant and no adapter module.

use std::{collections::BTreeSet, path::Path};

use crate::{
    source::{Token, code_tokens, group_end, read_code, read_sources},
    test_hooks::kept_out_of_what_ships,
};

/// Lever's sources, from the repository root.
const LEVER_SOURCE: &str = "lever/src";

/// Each adapter's module, a directory of Lever's sources, with the modules
/// of Lever that no file inside it may name, its tests included.
const ADAPTER_RULES: &[(&str, &[&str])] = &[
    ("acp", &["opencode", "claude"]),
    ("claude", &["acp", "opencode"]),
    ("opencode", &["claude"]),
];

/// Adapter modules that Lever's core outside the adapters and `factory.rs`
/// may not name.
const ADAPTER_MODULES: &[&str] = &["acp", "claude", "opencode"];

/// The one dispatch file outside the adapter directories that maps a
/// `HarnessKind` to its adapter module and specification.
const ADAPTER_DISPATCH_FILE: &str = "factory.rs";

/// The variants of `HarnessKind` that Lever's core may not branch on.
const HARNESS_KIND_VARIANTS: &[&str] = &["Acp", "ClaudeCode", "OpenCode"];

/// Files in Lever's core that still name a `HarnessKind` variant or an
/// adapter module outside tests, each as its file and what it names. No
/// other file may, and an entry whose file no longer names it must leave
/// the list, so it can only shrink.
const CORE_STILL_NAMES_HARNESS: &[(&str, &str)] = &[
    ("lever/src/main.rs", "claude"),
    ("lever/src/service/catalog.rs", "HarnessKind::OpenCode"),
    ("lever/src/service/instance_resolve.rs", "HarnessKind::Acp"),
    ("lever/src/service/instance_resolve.rs", "HarnessKind::ClaudeCode"),
    ("lever/src/service/instance_resolve.rs", "HarnessKind::OpenCode"),
    ("lever/src/service/instances/mod.rs", "HarnessKind::Acp"),
    ("lever/src/service/instances/mod.rs", "HarnessKind::ClaudeCode"),
    ("lever/src/service/instances/mod.rs", "HarnessKind::OpenCode"),
    ("lever/src/service/instances/ops.rs", "HarnessKind::Acp"),
    ("lever/src/service/instances/ops.rs", "HarnessKind::ClaudeCode"),
    ("lever/src/service/instances/ops.rs", "HarnessKind::OpenCode"),
];

pub(crate) fn check_adapter_boundaries(repo_root: &Path, errors: &mut Vec<String>) {
    match read_sources(repo_root, &repo_root.join(LEVER_SOURCE)) {
        Ok(files) => {
            errors.extend(adapter_boundary_errors(LEVER_SOURCE, &files, ADAPTER_RULES));
            errors.extend(core_harness_boundary_errors(
                LEVER_SOURCE,
                &files,
                CORE_STILL_NAMES_HARNESS,
            ));
        }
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

/// What Lever's core outside `acp/`, `claude/`, `opencode/`, `factory.rs`,
/// and test code names of `HarnessKind` variants or adapter modules, checked
/// against the shrink-only list `still`.
fn core_harness_boundary_errors(src: &str, files: &[(String, String)], still: &[(&str, &str)]) -> Vec<String> {
    let prefix = format!("{src}/");
    let dispatch = format!("{prefix}{ADAPTER_DISPATCH_FILE}");
    let mut found: BTreeSet<(String, String)> = BTreeSet::new();

    for file in read_code(files) {
        if file.test_only || file.for_tests {
            continue;
        }
        let path = file.path.as_str();
        let Some(rel) = path.strip_prefix(&prefix) else {
            continue;
        };
        if path == dispatch
            || ADAPTER_MODULES
                .iter()
                .any(|adapter| rel.starts_with(&format!("{adapter}/")))
        {
            continue;
        }
        let kept_out = kept_out_of_what_ships(&file.code);
        let tokens: Vec<Token> = file
            .code
            .into_iter()
            .enumerate()
            .filter(|(at, _)| !kept_out.iter().any(|&(from, to)| from <= *at && *at < to))
            .map(|(_, token)| token)
            .collect();
        for module in ADAPTER_MODULES {
            if names_module(&tokens, module) {
                found.insert((path.to_owned(), (*module).to_owned()));
            }
        }
        for variant in named_harness_kind_variants(&tokens) {
            found.insert((path.to_owned(), variant));
        }
    }

    let mut errors = Vec::new();
    for (path, what) in &found {
        if still.contains(&(path.as_str(), what.as_str())) {
            continue;
        }
        if ADAPTER_MODULES.contains(&what.as_str()) {
            errors.push(format!(
                "{path}: names the `{what}` adapter module: Lever's core outside `factory.rs` asks `HarnessKindSpec` and reaches into no adapter module"
            ));
        } else {
            errors.push(format!(
                "{path}: names `{what}`: Lever's core outside `factory.rs` asks `HarnessKindSpec` and branches on no `HarnessKind` variant"
            ));
        }
    }
    for (path, what) in still {
        if !found.contains(&((*path).to_owned(), (*what).to_owned())) {
            errors.push(format!(
                "CORE_STILL_NAMES_HARNESS lists `{what}` in `{path}`, but the file no longer names it outside tests: remove the entry"
            ));
        }
    }
    errors
}

/// Every `HarnessKind` variant (or glob `HarnessKind::*`) named among
/// `tokens`, however imported: `HarnessKind::OpenCode`, grouped imports
/// `HarnessKind::{Acp, OpenCode}`, aliased `HarnessKind as HK` then
/// `HK::OpenCode`, or bare `OpenCode` after `use ...::HarnessKind::*`.
fn named_harness_kind_variants(tokens: &[Token]) -> BTreeSet<String> {
    let mut kind_names: BTreeSet<&str> = BTreeSet::from(["HarnessKind"]);
    for window in tokens.windows(3) {
        if let [Token::Ident(src), Token::Ident(as_kw), Token::Ident(alias)] = window
            && src == "HarnessKind"
            && as_kw == "as"
        {
            kind_names.insert(alias.as_str());
        }
    }

    let mut named = BTreeSet::new();
    let mut has_glob = false;
    for at in 0..tokens.len() {
        let Some(Token::Ident(name)) = tokens.get(at) else {
            continue;
        };
        if !kind_names.contains(name.as_str()) || tokens.get(at + 1) != Some(&Token::PathSep) {
            continue;
        }
        match tokens.get(at + 2) {
            Some(Token::Ident(variant)) if HARNESS_KIND_VARIANTS.contains(&variant.as_str()) => {
                named.insert(format!("HarnessKind::{variant}"));
            }
            Some(Token::Punct('*')) => {
                named.insert("HarnessKind::*".to_owned());
                has_glob = true;
            }
            Some(Token::Punct('{')) => {
                for member in group_members(tokens, at + 2) {
                    match member.first() {
                        Some(Token::Ident(variant)) if HARNESS_KIND_VARIANTS.contains(&variant.as_str()) => {
                            named.insert(format!("HarnessKind::{variant}"));
                        }
                        Some(Token::Punct('*')) => {
                            named.insert("HarnessKind::*".to_owned());
                            has_glob = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if has_glob {
        for at in 0..tokens.len() {
            let Token::Ident(variant) = &tokens[at] else {
                continue;
            };
            if !HARNESS_KIND_VARIANTS.contains(&variant.as_str()) {
                continue;
            }
            let preceded_by_qualifier = at
                .checked_sub(1)
                .is_some_and(|before| matches!(tokens[before], Token::Punct('.') | Token::PathSep));
            if !preceded_by_qualifier {
                named.insert(format!("HarnessKind::{variant}"));
            }
        }
    }
    named
}

/// Whether `tokens` hold a path from `crate`, `super`, or `crowbar_lever`
/// whose next segment is `module`, written alone or as a member of the group
/// that follows.
fn names_module(tokens: &[Token], module: &str) -> bool {
    let is = |token: Option<&Token>, word: &str| matches!(token, Some(Token::Ident(found)) if found == word);
    (0..tokens.len()).any(|at| {
        if !(is(tokens.get(at), "crate") || is(tokens.get(at), "super") || is(tokens.get(at), "crowbar_lever"))
            || tokens.get(at + 1) != Some(&Token::PathSep)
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

    #[test]
    fn levers_core_names_no_harness_kind_variant_or_adapter_module_outside_factory() {
        let clean = [
            (
                "lever/src/lib.rs".to_owned(),
                "pub(crate) mod acp;\npub mod claude;\npub(crate) mod opencode;\npub mod factory;\npub mod harness;\npub mod service;\n".to_owned(),
            ),
            (
                "lever/src/factory.rs".to_owned(),
                "use crate::{acp, claude, opencode};\nfn pick(k: HarnessKind) { match k { HarnessKind::OpenCode => {}, HarnessKind::ClaudeCode => {}, HarnessKind::Acp => {} } }\n".to_owned(),
            ),
            (
                "lever/src/harness.rs".to_owned(),
                "use crowbar_protocol::lever::HarnessKind;\npub struct HarnessConfig { pub kind: HarnessKind }\n#[cfg(test)]\nmod tests { fn t() { let _ = HarnessKind::ClaudeCode; } }\n".to_owned(),
            ),
            (
                "lever/src/acp/mod.rs".to_owned(),
                "const K: HarnessKind = HarnessKind::Acp;\n".to_owned(),
            ),
            (
                "lever/src/service/mod.rs".to_owned(),
                "#[cfg(any(test, feature = \"test-support\"))]\nmod test_support;\n".to_owned(),
            ),
            (
                "lever/src/service/test_support.rs".to_owned(),
                "pub fn fake() { let _ = HarnessKind::OpenCode; }\n".to_owned(),
            ),
            (
                "lever/src/settings.rs".to_owned(),
                "// HarnessKind::OpenCode and crate::claude\nconst NOTE: &str = \"HarnessKind::Acp\";\n#[cfg(feature = \"test-support\")]\npub fn seed() { let _ = HarnessKind::ClaudeCode; }\n".to_owned(),
            ),
        ];
        assert_eq!(
            core_harness_boundary_errors("lever/src", &clean, &[]),
            Vec::<String>::new()
        );

        let mut offenders = clean.to_vec();
        offenders.push((
            "lever/src/main.rs".to_owned(),
            "fn main() { crowbar_lever::claude::sweep_stale_mcp_configs(); }\n".to_owned(),
        ));
        offenders.push((
            "lever/src/probe.rs".to_owned(),
            concat!(
                "use crate::opencode;\n",
                "use crowbar_protocol::lever::HarnessKind as Kind;\n",
                "fn check(k: Kind) -> bool { matches!(k, Kind::ClaudeCode) }\n",
            )
            .to_owned(),
        ));
        offenders.push((
            "lever/src/service/catalog.rs".to_owned(),
            "fn free(k: HarnessKind) -> bool { use crowbar_protocol::lever::HarnessKind::*; matches!(k, OpenCode) }\n"
                .to_owned(),
        ));
        offenders.push((
            "lever/src/service/ops.rs".to_owned(),
            "use crowbar_protocol::lever::HarnessKind::{self, Acp};\n".to_owned(),
        ));
        assert_eq!(
            core_harness_boundary_errors("lever/src", &offenders, &[]),
            [
                "lever/src/main.rs: names the `claude` adapter module: Lever's core outside `factory.rs` asks `HarnessKindSpec` and reaches into no adapter module",
                "lever/src/probe.rs: names `HarnessKind::ClaudeCode`: Lever's core outside `factory.rs` asks `HarnessKindSpec` and branches on no `HarnessKind` variant",
                "lever/src/probe.rs: names the `opencode` adapter module: Lever's core outside `factory.rs` asks `HarnessKindSpec` and reaches into no adapter module",
                "lever/src/service/catalog.rs: names `HarnessKind::*`: Lever's core outside `factory.rs` asks `HarnessKindSpec` and branches on no `HarnessKind` variant",
                "lever/src/service/catalog.rs: names `HarnessKind::OpenCode`: Lever's core outside `factory.rs` asks `HarnessKindSpec` and branches on no `HarnessKind` variant",
                "lever/src/service/ops.rs: names `HarnessKind::Acp`: Lever's core outside `factory.rs` asks `HarnessKindSpec` and branches on no `HarnessKind` variant",
            ]
        );

        let still = [
            ("lever/src/main.rs", "claude"),
            ("lever/src/probe.rs", "HarnessKind::ClaudeCode"),
            ("lever/src/probe.rs", "opencode"),
            ("lever/src/service/catalog.rs", "HarnessKind::*"),
            ("lever/src/service/catalog.rs", "HarnessKind::OpenCode"),
            ("lever/src/service/ops.rs", "HarnessKind::Acp"),
        ];
        assert_eq!(
            core_harness_boundary_errors("lever/src", &offenders, &still),
            Vec::<String>::new()
        );
        assert_eq!(
            core_harness_boundary_errors("lever/src", &clean, &[("lever/src/main.rs", "claude")]),
            [
                "CORE_STILL_NAMES_HARNESS lists `claude` in `lever/src/main.rs`, but the file no longer names it outside tests: remove the entry"
            ]
        );
    }
}
