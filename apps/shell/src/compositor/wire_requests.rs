// SPDX-License-Identifier: MIT
//! Every request the shell sends over its control channel is a
//! `ControlRequest`, read from the shell's own source: no code under
//! `src/compositor/`, outside its tests, builds a request from a `json!`
//! literal with an `op` key.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Word(&'a str),
    Text(&'a str),
    Mark(u8),
}

const CFG_TEST: [Token<'static>; 7] = [
    Token::Mark(b'#'),
    Token::Mark(b'['),
    Token::Word("cfg"),
    Token::Mark(b'('),
    Token::Word("test"),
    Token::Mark(b')'),
    Token::Mark(b']'),
];

fn block_comment_len(rest: &[u8]) -> usize {
    let mut depth = 0usize;
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if rest[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    rest.len()
}

fn raw_string_hashes(rest: &[u8]) -> Option<(usize, usize)> {
    let prefix = match rest {
        [b'b', b'r', ..] => 2,
        [b'r', ..] => 1,
        _ => return None,
    };
    let hashes = rest[prefix..].iter().take_while(|byte| **byte == b'#').count();
    (rest.get(prefix + hashes) == Some(&b'"')).then_some((prefix + hashes + 1, hashes))
}

fn char_literal_len(rest: &str) -> usize {
    let mut after = rest[1..].chars();
    match after.next() {
        Some('\\') => rest[3..].find('\'').map_or(rest.len(), |close| 3 + close + 1),
        Some(only) if after.next() == Some('\'') => 1 + only.len_utf8() + 1,
        _ => 1,
    }
}

fn tokens(source: &str) -> Vec<Token<'_>> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if rest.starts_with(b"//") {
            at += rest.iter().position(|byte| *byte == b'\n').unwrap_or(rest.len());
        } else if rest.starts_with(b"/*") {
            at += block_comment_len(rest);
        } else if let Some((opened, hashes)) = raw_string_hashes(rest) {
            let start = at + opened;
            let close = format!("\"{}", "#".repeat(hashes));
            let len = source[start..].find(&close).unwrap_or(source.len() - start);
            found.push(Token::Text(&source[start..start + len]));
            at = start + len + close.len();
        } else if rest[0] == b'"' {
            let start = at + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(bytes.len());
            found.push(Token::Text(&source[start..end]));
            at = end + 1;
        } else if rest[0] == b'\'' {
            at += char_literal_len(&source[at..]);
        } else if rest[0].is_ascii_alphabetic() || rest[0] == b'_' {
            let len = rest
                .iter()
                .position(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
                .unwrap_or(rest.len());
            found.push(Token::Word(&source[at..at + len]));
            at += len;
        } else {
            if rest[0].is_ascii_punctuation() {
                found.push(Token::Mark(rest[0]));
            }
            at += 1;
        }
    }
    found
}

fn past_group(tokens: &[Token<'_>], open: usize) -> usize {
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Mark(b'(' | b'[' | b'{') => depth += 1,
            Token::Mark(b')' | b']' | b'}') => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
    }
    panic!("the group that opens at token {open} never closes");
}

fn without_tests<'a>(tokens: &[Token<'a>]) -> (Vec<Token<'a>>, Vec<&'a str>) {
    let mut kept = Vec::new();
    let mut test_modules = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if !tokens[at..].starts_with(&CFG_TEST) {
            kept.push(tokens[at]);
            at += 1;
            continue;
        }
        let item = at + CFG_TEST.len();
        at = item;
        while at < tokens.len() && !matches!(tokens[at], Token::Mark(b';' | b'{')) {
            at += 1;
        }
        match tokens.get(at) {
            Some(Token::Mark(b'{')) => at = past_group(tokens, at),
            _ => {
                if let [.., Token::Word("mod"), Token::Word(name)] = &tokens[item..at] {
                    test_modules.push(*name);
                }
                at = (at + 1).min(tokens.len());
            }
        }
    }
    (kept, test_modules)
}

fn json_literals<'t, 'a>(tokens: &'t [Token<'a>]) -> Vec<(&'a str, &'t [Token<'a>])> {
    let mut found = Vec::new();
    let mut function = "";
    let mut at = 0;
    while at < tokens.len() {
        match &tokens[at..] {
            [Token::Word("fn"), Token::Word(name), ..] => {
                function = name;
                at += 2;
            }
            [
                Token::Word("json"),
                Token::Mark(b'!'),
                Token::Mark(b'(' | b'[' | b'{'),
                ..,
            ] => {
                let end = past_group(tokens, at + 2);
                found.push((function, &tokens[at + 2..end]));
                at = end;
            }
            _ => at += 1,
        }
    }
    found
}

fn has_an_op_key(literal: &[Token<'_>]) -> bool {
    (0..literal.len()).any(|at| {
        matches!(
            &literal[at..],
            [Token::Text("op") | Token::Word("OP_KEY"), Token::Mark(b':'), ..]
                | [Token::Word("OP_KEY"), Token::Mark(b')'), Token::Mark(b':'), ..]
        )
    })
}

fn functions_that_build_a_request_from_json(source: &str) -> Vec<&str> {
    let (production, _) = without_tests(&tokens(source));
    json_literals(&production)
        .into_iter()
        .filter(|(_, literal)| has_an_op_key(literal))
        .map(|(function, _)| function)
        .collect()
}

fn production_files(dir: &Path, declared_in: &[PathBuf]) -> Vec<PathBuf> {
    let mut test_modules = Vec::new();
    for file in declared_in {
        if let Ok(source) = fs::read_to_string(file) {
            let (_, names) = without_tests(&tokens(&source));
            test_modules.extend(names.into_iter().map(str::to_string));
        }
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let module = path.file_stem().unwrap().to_str().unwrap();
        if test_modules.iter().any(|name| name == module) {
            continue;
        }
        if path.is_dir() {
            files.extend(production_files(
                &path,
                &[path.join("mod.rs"), path.with_extension("rs")],
            ));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

const SAMPLE: &str = r###"
fn first() -> Value {
    json!({ "op": ")" })
}

#[cfg(test)]
mod tests;

fn second<'a>(open: char) -> &'a str {
    let quote = '"';
    let brace = '{';
    // json!({ "op": "in a comment" })
    /* json!({ "op": "in a /* nested */ comment" }) */
    let named_in_text = r#"json!({ "op": "in text" })"#;
    let v = serde_json::json! { "a": (1, 2), "reply": "op", "ops": [] };
    let w = json!({ "reply": { "event": [1, 2] } });
}

#[cfg(test)]
pub(crate) mod more {
    fn third() { json!({ "op": "}" }); }
}

#[cfg(test)]
use support::{framed, read_frame};

fn fourth(name: &str) {
    send(json!([{ (OP_KEY): name }]));
    send(serde_json::json!({ "thread": "t-1", "op" : name }));
}

#[cfg(any(test, feature = "gallery"))]
fn fifth() -> Value {
    json!({ "request": { "op": "nested" } })
}
"###;

#[test]
fn the_shell_builds_no_control_request_from_a_json_literal() {
    let (production, test_modules) = without_tests(&tokens(SAMPLE));
    assert_eq!(test_modules, ["tests"], "a module declared for its tests alone");
    assert_eq!(
        json_literals(&production)
            .into_iter()
            .map(|(function, _)| function)
            .collect::<Vec<_>>(),
        ["first", "second", "second", "fourth", "fourth", "fifth"],
        "tests, comments, and text hold no literal, and a delimiter in a string or a character closes nothing"
    );
    assert_eq!(
        functions_that_build_a_request_from_json(SAMPLE),
        ["first", "fourth", "fourth", "fifth"],
        "an op key is a request's, wherever it stands and however it is named, and an op that is a value is not"
    );

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let dir = src.join("compositor");
    let files = production_files(&dir, &[dir.join("mod.rs")]);
    let read: Vec<&str> = files
        .iter()
        .map(|file| file.strip_prefix(&dir).unwrap().to_str().unwrap())
        .collect();
    assert!(
        read.contains(&"fulcrum.rs") && read.contains(&"protocol.rs"),
        "the channel's own files are not among {read:?}"
    );
    assert!(
        !read.contains(&"tests.rs") && !read.contains(&"wire_requests.rs"),
        "a test's file is among {read:?}"
    );

    let mut built = Vec::new();
    for file in &files {
        let source = fs::read_to_string(file).unwrap();
        let name = file.strip_prefix(&src).unwrap().display();
        for function in functions_that_build_a_request_from_json(&source) {
            built.push(format!(
                "src/{name}: `{function}` has a json! literal with an \"op\" key"
            ));
        }
    }
    assert!(
        built.is_empty(),
        "a request of the control channel is built from a JSON literal, not as a ControlRequest:\n{}",
        built.join("\n")
    );
}
