// SPDX-License-Identifier: MIT
//! Code that exists for tests alone, which what ships may not hold.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use crate::source::{Token, cfg_requires_tests, group_end, item_end, read_code, read_rust_sources, spells};

/// Test hooks that are still compiled into what ships, each as its file and
/// its name. A test hook is a function, a method, a type, a field, a
/// constant, or a static whose name ends `_for_test` or `_for_tests`, or a
/// type whose name ends `TestState`. In every crate of both workspaces it
/// is declared in test code, or under a `cfg` that requires `test` or the
/// `test-support` feature: on the hook, on a module or an `impl` block
/// around it, or on the `mod` that declares its file. No other hook may be
/// declared outside those, and an entry that is no longer must leave the
/// list, so it can only shrink.
const TEST_HOOKS_STILL_SHIPPED: &[(&str, &str)] = &[
    ("compositor/src/ask/lifecycle.rs", "ask_waiting_threads_for_tests"),
    ("compositor/src/ask/mod.rs", "AskTestState"),
    ("compositor/src/ask/render.rs", "ask_forget_fonts_for_tests"),
    ("compositor/src/dmabuf.rs", "import_memfds_for_tests"),
    ("compositor/src/state/mod.rs", "pointer_position_for_tests"),
    ("compositor/src/trees/readers.rs", "set_tree_timeouts_for_test"),
    ("compositor/src/xcursor.rs", "file_for_tests"),
    ("lever/src/service/mod.rs", "set_capture_runtime_dir_for_test"),
    ("lever/src/service/mod.rs", "set_crowbar_bin_for_test"),
    ("lever/src/service/mod.rs", "set_share_timeouts_for_test"),
    ("lever/src/service/root_asks.rs", "set_root_ask_in_turn_wait_for_test"),
    ("lever/src/service/terminal.rs", "set_terminal_read_timeout_for_test"),
    ("lever/src/service/titles.rs", "set_title_timeout_for_test"),
    ("libs/crowbar-ipc/src/secret.rs", "backing_for_tests"),
];

pub(crate) fn check_test_hooks(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut files = Vec::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if src.is_dir()
            && let Err(err) = read_rust_sources(repo_root, &src, &mut files)
        {
            errors.push(err);
        }
    }
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    errors.extend(test_hook_errors(&files, TEST_HOOKS_STILL_SHIPPED));
}

/// The errors for each test hook what ships holds that `still` does not
/// excuse, and for each entry of `still` that excuses none.
fn test_hook_errors(files: &[(String, String)], still: &[(&str, &str)]) -> Vec<String> {
    let shipped = shipped_test_hooks(files);
    let mut errors: Vec<String> = shipped
        .iter()
        .filter(|(path, name)| !still.contains(&(path.as_str(), name.as_str())))
        .map(|(path, name)| {
            format!(
                "{path}: `{name}` is for tests, and is compiled into what ships: declare it in test code, or under `#[cfg(test)]` or `#[cfg(feature = \"test-support\")]`, on it or on a module or an `impl` block around it"
            )
        })
        .collect();
    for (path, name) in still {
        if !shipped.contains(&((*path).to_owned(), (*name).to_owned())) {
            errors.push(format!(
                "TEST_HOOKS_STILL_SHIPPED lists `{name}` in `{path}`, but the file no longer declares it outside test code: remove the entry"
            ));
        }
    }
    errors
}

/// Each test hook declared outside test code and outside every `cfg` that
/// [`cfg_requires_tests`], as its file and its name.
fn shipped_test_hooks(files: &[(String, String)]) -> BTreeSet<(String, String)> {
    let mut shipped = BTreeSet::new();
    for file in read_code(files) {
        if file.test_only || file.for_tests {
            continue;
        }
        let kept_out = kept_out_of_what_ships(&file.code);
        for (at, name) in declared_hooks(&file.code) {
            if !kept_out.iter().any(|&(from, to)| from <= at && at < to) {
                shipped.insert((file.path.clone(), name.to_owned()));
            }
        }
    }
    shipped
}

/// The parts of `tokens` under a `cfg` that [`cfg_requires_tests`]: the item, the
/// field, or the statement an attribute is written before, and, for one
/// written `#![…]`, what is left of the block or the file it is in.
fn kept_out_of_what_ships(tokens: &[Token]) -> Vec<(usize, usize)> {
    let mut kept = Vec::new();
    let mut open = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('{') => open.push(index),
            Token::Punct('}') => {
                open.pop();
            }
            Token::Punct('#') => {
                let inner = tokens.get(index + 1) == Some(&Token::Punct('!'));
                let bracket = index + 1 + usize::from(inner);
                if tokens.get(bracket) != Some(&Token::Punct('[')) {
                    continue;
                }
                let end = group_end(tokens, bracket);
                let attribute = tokens.get(bracket + 1..end.saturating_sub(1)).unwrap_or_default();
                if !cfg_requires_tests(attribute) {
                    continue;
                }
                if inner {
                    let block_end = open.last().map_or(tokens.len(), |&opened| group_end(tokens, opened));
                    kept.push((index, block_end));
                } else {
                    kept.push((index, item_end(tokens, end)));
                }
            }
            _ => {}
        }
    }
    kept
}

/// Whether a name is a test hook's: it ends `_for_test` or `_for_tests`,
/// in either case, or it is a type's and ends `TestState`.
fn is_hook_name(name: &str, is_type: bool) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with("_for_test") || lower.ends_with("_for_tests") || (is_type && name.ends_with("TestState"))
}

/// Each test hook the tokens declare, as the index of its name and the
/// name: a function or a method, a type, a constant or a static, and a
/// field of a struct or a union.
fn declared_hooks(tokens: &[Token]) -> Vec<(usize, &str)> {
    let mut hooks = Vec::new();
    for (index, window) in tokens.windows(2).enumerate() {
        let [Token::Ident(keyword), Token::Ident(name)] = window else {
            continue;
        };
        let after = tokens.get(index + 2);
        let (declares, is_type) = match keyword.as_str() {
            "fn" => (true, false),
            "struct" | "enum" | "trait" | "type" => (true, true),
            "union" => (matches!(after, Some(Token::Punct('{' | '<'))), true),
            "const" | "static" => (after == Some(&Token::Punct(':')), false),
            "mut" => (
                index > 0 && spells(&tokens[index - 1..], &["static"]) && after == Some(&Token::Punct(':')),
                false,
            ),
            _ => (false, false),
        };
        if !declares {
            continue;
        }
        if is_hook_name(name, is_type) {
            hooks.push((index + 1, name.as_str()));
        }
        if matches!(keyword.as_str(), "struct" | "union") {
            hooks.extend(
                named_fields(tokens, index + 2)
                    .into_iter()
                    .filter(|(_, field)| is_hook_name(field, false)),
            );
        }
    }
    hooks
}

/// The fields a struct or a union declares with names, each as the index of
/// its name and the name, where `after_name` is the index after the name of
/// the struct.
fn named_fields(tokens: &[Token], after_name: usize) -> Vec<(usize, &str)> {
    let mut index = after_name;
    if tokens.get(index) == Some(&Token::Punct('<')) {
        let mut depth = 0_usize;
        while let Some(token) = tokens.get(index) {
            match token {
                Token::Punct('<') => depth += 1,
                Token::Punct('>') if tokens[index - 1] != Token::Punct('-') => depth = depth.saturating_sub(1),
                _ => {}
            }
            index += 1;
            if depth == 0 {
                break;
            }
        }
    }
    if tokens.get(index) == Some(&Token::Punct('(')) {
        return Vec::new();
    }
    let open = loop {
        match tokens.get(index) {
            Some(Token::Punct('{')) => break index,
            Some(Token::Punct('(' | '[')) => index = group_end(tokens, index),
            Some(Token::Punct(';' | '}')) | None => return Vec::new(),
            Some(_) => index += 1,
        }
    };
    let close = group_end(tokens, open).saturating_sub(1);
    let mut fields = Vec::new();
    let mut depth = 0_usize;
    for at in open + 1..close {
        match &tokens[at] {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            Token::Ident(name) if depth == 0 && tokens.get(at + 1) == Some(&Token::Punct(':')) => {
                fields.push((at, name.as_str()));
            }
            _ => {}
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files
            .iter()
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect()
    }

    fn shipped(files: &[(&str, &str)]) -> Vec<String> {
        shipped_test_hooks(&sources(files))
            .into_iter()
            .map(|(path, name)| format!("{path}: {name}"))
            .collect()
    }

    fn shipped_in(source: &str) -> Vec<String> {
        shipped_test_hooks(&sources(&[("lever/src/lib.rs", source)]))
            .into_iter()
            .map(|(_, name)| name)
            .collect()
    }

    #[test]
    fn a_test_hook_declared_in_what_ships_is_found_whatever_it_is() {
        let source = concat!(
            "pub fn set_share_timeouts_for_test(limit: u8) {}\n",
            "pub(crate) fn file_for_tests() -> u8 { 1 }\n",
            "pub struct AskTestState {\n    pub shown: bool,\n}\n",
            "pub enum WaitTestState {\n    Idle,\n}\n",
            "type ClockTestState = u8;\n",
            "const LIMIT_FOR_TEST: u8 = 1;\n",
            "pub static CLOCK_FOR_TESTS: u8 = 1;\n",
            "static mut SEED_FOR_TEST: u8 = 1;\n",
            "pub struct Service<T: Fn(u8) -> u8>\nwhere\n    T: Send,\n{\n",
            "    live: Vec<(u8, u8)>,\n    pub(crate) clock_for_test: Option<Box<dyn Fn(u8, u8) -> T>>,\n}\n",
            "impl Service {\n    pub fn set_crowbar_bin_for_test(&mut self) {}\n}\n",
            "pub trait Probe {\n    fn state_for_tests(&self) -> u8;\n}\n",
            "union Raw {\n    word_for_test: u32,\n}\n",
        );
        assert_eq!(
            shipped_in(source),
            [
                "AskTestState",
                "CLOCK_FOR_TESTS",
                "ClockTestState",
                "LIMIT_FOR_TEST",
                "SEED_FOR_TEST",
                "WaitTestState",
                "clock_for_test",
                "file_for_tests",
                "set_crowbar_bin_for_test",
                "set_share_timeouts_for_test",
                "state_for_tests",
                "word_for_test",
            ]
        );
    }

    #[test]
    fn a_name_that_only_looks_like_a_test_hook_is_not_one() {
        let source = concat!(
            "pub fn run_for_testing() {}\n",
            "fn latest_state() {}\n",
            "fn ask_test_state() {}\n",
            "pub struct TestStateful;\n",
            "pub struct Pair(u8, u8);\n",
            "fn live(service: &mut Service, clock_for_test: u8) {\n",
            "    service.set_share_timeouts_for_test(1);\n",
            "    let limit_for_test: u8 = clock_for_test;\n",
            "    let made = Made { hook_for_test: limit_for_test };\n",
            "    let _ = \"fn hidden_for_test() {} struct HiddenTestState;\";\n",
            "    Service::set_crowbar_bin_for_test(service);\n",
            "}\n",
            "// fn commented_for_test() {}\n",
            "macro_rules! hook { ($name:ident) => { fn $name() {} }; }\n",
        );
        assert_eq!(shipped_in(source), Vec::<String>::new());
    }

    #[test]
    fn a_test_hook_under_a_cfg_for_tests_on_itself_is_kept_out_of_what_ships() {
        let source = concat!(
            "#[cfg(test)]\npub fn a_for_test() {}\n",
            "#[cfg(feature = \"test-support\")]\npub fn b_for_test() {}\n",
            "/// Sets the limit.\n#[cfg(any(test, feature = \"test-support\"))]\n#[must_use]\npub(crate) fn c_for_tests() -> u8 { 1 }\n",
            "#[doc(hidden)]\n#[cfg(feature = \"test-support\")]\npub struct AskTestState {\n    pub shown_for_test: bool,\n}\n",
            "#[cfg(feature = \"test-support\")]\nconst LIMIT_FOR_TEST: u8 = 1;\n",
            "#[cfg(all(unix, feature = \"test-support\"))]\npub static CLOCK_FOR_TESTS: u8 = 1;\n",
            "pub struct Service {\n    live: HashMap<u8, u8>,\n",
            "    #[cfg(feature = \"test-support\")]\n    clock_for_test: HashMap<u8, u8>,\n    after: u8,\n}\n",
            "pub fn live() {}\n",
        );
        assert_eq!(shipped_in(source), Vec::<String>::new());
    }

    #[test]
    fn a_cfg_that_holds_in_what_ships_keeps_no_test_hook_out_of_it() {
        let source = concat!(
            "#[cfg(not(test))]\npub fn a_for_test() {}\n",
            "#[cfg(any(test, unix))]\npub fn b_for_test() {}\n",
            "#[cfg(feature = \"nested\")]\npub fn c_for_test() {}\n",
            "#[cfg_attr(test, allow(dead_code))]\npub fn d_for_test() {}\n",
            "#[cfg(feature = \"test-support\")]\npub fn kept_for_test() {}\npub fn e_for_test() {}\n",
            "pub struct Service {\n    #[cfg(feature = \"test-support\")]\n    kept_for_tests: u8,\n    f_for_test: u8,\n}\n",
            "#[cfg(feature = \"test-support\")]\nuse std::fmt;\npub struct GTestState;\n",
        );
        assert_eq!(
            shipped_in(source),
            [
                "GTestState",
                "a_for_test",
                "b_for_test",
                "c_for_test",
                "d_for_test",
                "e_for_test",
                "f_for_test"
            ]
        );
    }

    #[test]
    fn a_test_hook_inside_a_module_or_an_impl_block_under_a_cfg_for_tests_is_kept_out() {
        let source = concat!(
            "#[cfg(feature = \"test-support\")]\npub mod hooks {\n",
            "    pub fn a_for_test() {}\n    pub struct AskTestState;\n",
            "    impl super::Service {\n        pub fn b_for_test(&mut self) {}\n    }\n",
            "    pub mod deep {\n        pub const LIMIT_FOR_TEST: u8 = 1;\n    }\n",
            "}\n",
            "#[cfg(any(test, feature = \"test-support\"))]\nimpl Service {\n",
            "    pub fn set_share_timeouts_for_test(&mut self) {}\n    pub fn c_for_tests(&self) -> u8 { 1 }\n",
            "}\n",
            "#[cfg(feature = \"test-support\")]\nimpl Probe for Service {\n    fn state_for_tests(&self) -> u8 { 1 }\n}\n",
            "mod inner {\n    #![cfg(feature = \"test-support\")]\n    pub fn d_for_test() {}\n}\n",
            "#[cfg(feature = \"test-support\")]\nfn seeded() {\n    fn e_for_test() {}\n}\n",
        );
        assert_eq!(shipped_in(source), Vec::<String>::new());

        let outside_them = concat!(
            "#[cfg(feature = \"test-support\")]\npub mod hooks {\n    pub fn a_for_test() {}\n}\n",
            "pub mod live {\n    pub fn b_for_test() {}\n}\n",
            "#[cfg(feature = \"test-support\")]\nimpl Service {\n    pub fn c_for_test(&mut self) {}\n}\n",
            "impl Service {\n    pub fn d_for_test(&mut self) {}\n}\n",
            "mod inner {\n    #![cfg(feature = \"test-support\")]\n    pub fn e_for_test() {}\n}\n",
            "pub fn f_for_test() {}\n",
        );
        assert_eq!(shipped_in(outside_them), ["b_for_test", "d_for_test", "f_for_test"]);
    }

    #[test]
    fn a_test_hook_in_a_file_declared_under_a_cfg_for_tests_is_kept_out() {
        let files = [
            (
                "lever/src/lib.rs",
                concat!(
                    "mod live;\n",
                    "#[cfg(test)]\nmod checks;\n",
                    "#[cfg(feature = \"test-support\")]\npub mod hooks;\n",
                    "#[cfg(any(test, feature = \"test-support\"))]\npub mod support {\n    mod deep;\n}\n",
                    "#[cfg(feature = \"nested\")]\nmod nested;\n",
                    "mod whole;\n",
                ),
            ),
            ("lever/src/live.rs", "pub fn live_for_test() {}\n"),
            ("lever/src/checks.rs", "pub fn checks_for_test() {}\n"),
            (
                "lever/src/hooks.rs",
                "mod inner;\npub fn hooks_for_test() {}\npub struct AskTestState;\n",
            ),
            ("lever/src/hooks/inner.rs", "pub fn inner_for_test() {}\n"),
            ("lever/src/support/deep.rs", "pub fn deep_for_test() {}\n"),
            ("lever/src/nested.rs", "pub fn nested_for_test() {}\n"),
            (
                "lever/src/whole.rs",
                "#![cfg(feature = \"test-support\")]\npub fn whole_for_test() {}\n",
            ),
        ];
        assert_eq!(
            shipped(&files),
            [
                "lever/src/live.rs: live_for_test",
                "lever/src/nested.rs: nested_for_test"
            ]
        );
    }

    #[test]
    fn a_test_hook_still_shipped_is_let_be_until_it_no_longer_is() {
        let files = sources(&[(
            "compositor/src/ask/mod.rs",
            "pub struct AskTestState;\nimpl State {\n    pub fn ask_test_state(&self) {}\n    pub fn file_for_tests(&self) {}\n}\n",
        )]);
        assert_eq!(
            test_hook_errors(&files, &[]),
            [
                "compositor/src/ask/mod.rs: `AskTestState` is for tests, and is compiled into what ships: declare it in test code, or under `#[cfg(test)]` or `#[cfg(feature = \"test-support\")]`, on it or on a module or an `impl` block around it",
                "compositor/src/ask/mod.rs: `file_for_tests` is for tests, and is compiled into what ships: declare it in test code, or under `#[cfg(test)]` or `#[cfg(feature = \"test-support\")]`, on it or on a module or an `impl` block around it",
            ]
        );
        let still = [
            ("compositor/src/ask/mod.rs", "AskTestState"),
            ("compositor/src/ask/mod.rs", "file_for_tests"),
            ("compositor/src/ask/mod.rs", "gone_for_test"),
        ];
        assert_eq!(test_hook_errors(&files, &still[..2]), Vec::<String>::new());
        assert_eq!(test_hook_errors(&files, &still[..1]).len(), 1);
        assert_eq!(
            test_hook_errors(&files, &still),
            [
                "TEST_HOOKS_STILL_SHIPPED lists `gone_for_test` in `compositor/src/ask/mod.rs`, but the file no longer declares it outside test code: remove the entry"
            ]
        );
    }
}
