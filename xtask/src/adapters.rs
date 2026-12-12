// SPDX-License-Identifier: MIT
//! Lever's harness adapters, read from Lever's own source: the ACP adapter
//! names no specific harness, the Claude Code adapter names no other
//! adapter, OpenCode's dialect of ACP names the ACP adapter alone, and
//! Lever's core outside the adapters and `factory.rs` names no `HarnessKind`
//! variant and no adapter module.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use crate::{
    manifests::{read_toml, workspace_members},
    source::{Token, code_tokens, group_end, read_code, read_sources},
    test_hooks::kept_out_of_what_ships,
};

/// Lever's sources, from the repository root.
const LEVER_SOURCE: &str = "lever/src";

/// Each adapter's module, a directory of Lever's sources, with the modules
/// of Lever that no file inside it may name, its tests included.
const ADAPTER_RULES: &[(&str, &[&str])] = &[
    ("acp", &["opencode", "claude", "codex", "antigravity"]),
    ("claude", &["acp", "opencode", "codex", "antigravity"]),
    ("codex", &["acp", "opencode", "claude", "antigravity"]),
    ("opencode", &["claude", "codex", "antigravity"]),
    ("antigravity", &["claude", "codex", "opencode"]),
];

/// Adapter modules that Lever's core outside the adapters and `factory.rs`
/// may not name.
const ADAPTER_MODULES: &[&str] = &["acp", "antigravity", "claude", "codex", "opencode"];

/// The one dispatch file outside the adapter directories that maps a
/// `HarnessKind` to its adapter module and specification.
const ADAPTER_DISPATCH_FILE: &str = "factory.rs";

/// The variants of `HarnessKind` that Lever's core may not branch on.
const HARNESS_KIND_VARIANTS: &[&str] = &["Acp", "Antigravity", "ClaudeCode", "Codex", "OpenCode"];

/// The one file in `crowbar-protocol` that defines `HarnessKind` and its
/// static per-kind facts.
const PROTOCOL_HARNESS_FILE: &str = "libs/crowbar-protocol/src/lever/harness.rs";

/// Files in Lever's core that still name a `HarnessKind` variant or an
/// adapter module outside tests, each as its file and what it names. No
/// other file may, and an entry whose file no longer names it must leave
/// the list, so it can only shrink.
const CORE_STILL_NAMES_HARNESS: &[(&str, &str)] = &[];

/// Display-only, gallery, and single-owner uses of `HarnessKind` variants
/// outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters,
/// `lever/src/factory.rs`, and test code, each as its file and why it stays.
/// An entry that gives no reason, or whose file no longer names a
/// `HarnessKind` variant outside tests, fails the check.
const WORKSPACE_HARNESS_KIND_KEPT: &[(&str, &str)] = &[
    (
        "apps/lever-settings/src/gallery.rs",
        "fixed design-gallery fixture data compiled only under #[cfg(feature = \"gallery\")]",
    ),
    (
        "apps/lever-settings/src/view/harnesses/wizard.rs",
        "Add harness kind-picker screen's own one-screen description for each kind",
    ),
    (
        "apps/shell/src/gallery/fixtures.rs",
        "fixed design-gallery fixture data compiled only under #[cfg(feature = \"gallery\")]",
    ),
    (
        "apps/shell/src/gallery/scenes.rs",
        "fixed design-gallery fixture data compiled only under #[cfg(feature = \"gallery\")]",
    ),
    (
        "lever/client/src/onboarding.rs",
        "terminal sign-in fallback command per kind (`opencode` / `claude`), started only by the terminal client and tracked as static starts in `xtask/src/hygiene.rs`",
    ),
    (
        "libs/crowbar-ui/src/harness_marks.rs",
        "maps each harness kind to its bundled SVG mark asset in `crowbar-ui`",
    ),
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
    match read_root_workspace_sources(repo_root) {
        Ok(files) => {
            let non_lever: Vec<(String, String)> = files
                .into_iter()
                .filter(|(path, _)| !path.starts_with(&format!("{LEVER_SOURCE}/")))
                .collect();
            errors.extend(workspace_harness_kind_errors(&non_lever, WORKSPACE_HARNESS_KIND_KEPT));
        }
        Err(err) => errors.push(err),
    }
}

fn read_root_workspace_sources(repo_root: &Path) -> Result<Vec<(String, String)>, String> {
    let manifest = read_toml(&repo_root.join("Cargo.toml"))?;
    let members = workspace_members(repo_root, &manifest)?;
    let mut files = Vec::new();
    for member in members {
        let src = repo_root.join(&member).join("src");
        if src.is_dir() {
            files.extend(read_sources(repo_root, &src)?);
        }
    }
    files.sort();
    Ok(files)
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

fn is_harness_kind_owner(path: &str) -> bool {
    if path == PROTOCOL_HARNESS_FILE {
        return true;
    }
    let Some(rel) = path.strip_prefix(&format!("{LEVER_SOURCE}/")) else {
        return false;
    };
    rel == ADAPTER_DISPATCH_FILE
        || ADAPTER_MODULES
            .iter()
            .any(|adapter| rel.starts_with(&format!("{adapter}/")))
}

/// Every file across the root workspace outside `libs/crowbar-protocol/src/lever/harness.rs`,
/// Lever's adapters, `lever/src/factory.rs`, and test code that names a
/// `HarnessKind` variant, checked against the kept list `kept`.
fn workspace_harness_kind_errors(files: &[(String, String)], kept: &[(&str, &str)]) -> Vec<String> {
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in read_code(files) {
        if file.test_only || file.for_tests {
            continue;
        }
        let path = file.path.as_str();
        if is_harness_kind_owner(path) {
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
        let variants = named_harness_kind_variants(&tokens);
        if !variants.is_empty() {
            found.insert(path.to_owned(), variants);
        }
    }

    let mut errors = Vec::new();
    for (path, variants) in &found {
        if kept.iter().any(|(file, _)| file == path) {
            continue;
        }
        for variant in variants {
            errors.push(format!(
                "{path}: names `{variant}`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `{PROTOCOL_HARNESS_FILE}`, Lever's adapters, and `{LEVER_SOURCE}/{ADAPTER_DISPATCH_FILE}`"
            ));
        }
    }
    for (path, reason) in kept {
        if reason.trim().is_empty() {
            errors.push(format!(
                "WORKSPACE_HARNESS_KIND_KEPT lists `{path}` with no reason: say why it stays"
            ));
        }
        if !found.contains_key(*path) {
            errors.push(format!(
                "WORKSPACE_HARNESS_KIND_KEPT lists `{path}`, but the file no longer names a `HarnessKind` variant outside tests: remove the entry"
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

    #[test]
    fn no_root_workspace_crate_branches_on_harness_kind_variants_outside_protocol_and_adapters() {
        let clean = [
            (
                "libs/crowbar-protocol/src/lever/harness.rs".to_owned(),
                "impl HarnessKind { pub const fn default_accent(self) -> &'static str { match self { Self::OpenCode => \"#49D7E8\", Self::ClaudeCode => \"#D97757\", Self::Acp => \"#6D8191\" } } }\nfn x() { let _ = HarnessKind::OpenCode; }\n".to_owned(),
            ),
            (
                "lever/src/factory.rs".to_owned(),
                "fn pick(k: HarnessKind) { match k { HarnessKind::OpenCode => {}, HarnessKind::ClaudeCode => {}, HarnessKind::Acp => {} } }\n".to_owned(),
            ),
            (
                "lever/src/opencode/mod.rs".to_owned(),
                "const K: HarnessKind = HarnessKind::OpenCode;\n".to_owned(),
            ),
            (
                "lever/src/claude/mod.rs".to_owned(),
                "const K: HarnessKind = HarnessKind::ClaudeCode;\n".to_owned(),
            ),
            (
                "lever/src/acp/mod.rs".to_owned(),
                "const K: HarnessKind = HarnessKind::Acp;\n".to_owned(),
            ),
            (
                "apps/shell/src/agent/state/mod.rs".to_owned(),
                "use crowbar_protocol::lever::HarnessKind;\nfn ok(k: HarnessKind) -> bool { k.supports_free_hosted_models() }\n#[cfg(test)]\nmod tests { fn t() { let _ = HarnessKind::OpenCode; } }\n".to_owned(),
            ),
            (
                "apps/lever-settings/src/state/mod.rs".to_owned(),
                "// HarnessKind::ClaudeCode\nconst NOTE: &str = \"HarnessKind::Acp\";\n#[cfg(feature = \"test-support\")]\npub fn seed() { let _ = HarnessKind::Acp; }\n".to_owned(),
            ),
        ];
        assert_eq!(workspace_harness_kind_errors(&clean, &[]), Vec::<String>::new());

        let mut offenders = clean.to_vec();
        offenders.push((
            "apps/shell/src/drawer/render/picker.rs".to_owned(),
            "fn free(k: HarnessKind) -> bool { k == HarnessKind::OpenCode }\n".to_owned(),
        ));
        offenders.push((
            "apps/lever-settings/src/view/harnesses/wizard.rs".to_owned(),
            "use crowbar_protocol::lever::HarnessKind as Kind;\nfn desc(k: Kind) -> &'static str { match k { Kind::OpenCode => \"a\", Kind::ClaudeCode => \"b\", Kind::Acp => \"c\" } }\n".to_owned(),
        ));
        offenders.push((
            "lever/client/src/cli.rs".to_owned(),
            "fn parse(s: &str) -> HarnessKind { use crowbar_protocol::lever::HarnessKind::*; if s == \"a\" { Acp } else { OpenCode } }\n".to_owned(),
        ));
        assert_eq!(
            workspace_harness_kind_errors(&offenders, &[]),
            [
                "apps/lever-settings/src/view/harnesses/wizard.rs: names `HarnessKind::Acp`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
                "apps/lever-settings/src/view/harnesses/wizard.rs: names `HarnessKind::ClaudeCode`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
                "apps/lever-settings/src/view/harnesses/wizard.rs: names `HarnessKind::OpenCode`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
                "apps/shell/src/drawer/render/picker.rs: names `HarnessKind::OpenCode`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
                "lever/client/src/cli.rs: names `HarnessKind::*`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
                "lever/client/src/cli.rs: names `HarnessKind::Acp`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
                "lever/client/src/cli.rs: names `HarnessKind::OpenCode`: ask `HarnessKind` instead of branching on a `HarnessKind` variant outside `libs/crowbar-protocol/src/lever/harness.rs`, Lever's adapters, and `lever/src/factory.rs`",
            ]
        );

        let kept = [
            (
                "apps/lever-settings/src/view/harnesses/wizard.rs",
                "one-screen description per kind",
            ),
            ("apps/shell/src/drawer/render/picker.rs", "temporary"),
            ("lever/client/src/cli.rs", "temporary"),
        ];
        assert_eq!(workspace_harness_kind_errors(&offenders, &kept), Vec::<String>::new());

        assert_eq!(
            workspace_harness_kind_errors(
                &offenders,
                &[
                    ("apps/lever-settings/src/view/harnesses/wizard.rs", "   "),
                    ("apps/shell/src/drawer/render/picker.rs", "reason"),
                    ("lever/client/src/cli.rs", "reason"),
                ],
            ),
            [
                "WORKSPACE_HARNESS_KIND_KEPT lists `apps/lever-settings/src/view/harnesses/wizard.rs` with no reason: say why it stays"
            ]
        );

        assert_eq!(
            workspace_harness_kind_errors(&clean, &[("apps/shell/src/agent/state/mod.rs", "stale entry")],),
            [
                "WORKSPACE_HARNESS_KIND_KEPT lists `apps/shell/src/agent/state/mod.rs`, but the file no longer names a `HarnessKind` variant outside tests: remove the entry"
            ]
        );
    }
}
