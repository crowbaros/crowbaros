// SPDX-License-Identifier: MIT
//! Reading a crate's Rust sources: the tokens of its code, and which of
//! them are test code.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token {
    Ident(String),
    PathSep,
    Punct(char),
    Text(String),
}

pub(crate) fn read_rust_sources(src_dir: &Path, dir: &Path, files: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("failed to read directory {}: {err}", dir.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|err| format!("failed to inspect entry in {}: {err}", dir.display()))?
            .path();
        if path.is_dir() {
            read_rust_sources(src_dir, &path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source =
                fs::read_to_string(&path).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
            files.push((path.strip_prefix(src_dir).unwrap_or(&path).to_path_buf(), source));
        }
    }
    Ok(())
}

pub(crate) fn code_tokens(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let at = |index: usize| chars.get(index).copied();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut tokens = Vec::new();
    let mut i = 0;
    while let Some(c) = at(i) {
        match c {
            '/' if at(i + 1) == Some('/') => {
                while at(i).is_some_and(|c| c != '\n') {
                    i += 1;
                }
            }
            '/' if at(i + 1) == Some('*') => {
                let mut depth = 1_usize;
                i += 2;
                while depth > 0 && i < chars.len() {
                    match (at(i), at(i + 1)) {
                        (Some('/'), Some('*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some('*'), Some('/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
            }
            '"' => {
                let end = string_end(&chars, i + 1);
                tokens.push(Token::Text(
                    chars[i + 1..end.saturating_sub(1).max(i + 1)].iter().collect(),
                ));
                i = end;
            }
            '\'' => {
                i = match (at(i + 1), at(i + 2)) {
                    (Some('\\'), _) => {
                        let mut end = i + 3;
                        while at(end).is_some_and(|c| c != '\'') {
                            end += 1;
                        }
                        end + 1
                    }
                    (Some(_), Some('\'')) => i + 3,
                    _ => i + 1,
                };
            }
            ':' if at(i + 1) == Some(':') => {
                tokens.push(Token::PathSep);
                i += 2;
            }
            c if is_word(c) => {
                let start = i;
                while at(i).is_some_and(is_word) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let hashes = chars[i..].iter().take_while(|&&c| c == '#').count();
                if matches!(word.as_str(), "r" | "br" | "cr") && at(i + hashes) == Some('"') {
                    let start = i + hashes + 1;
                    let end = raw_string_end(&chars, start, hashes);
                    tokens.push(Token::Text(
                        chars[start..end.saturating_sub(hashes + 1).max(start)].iter().collect(),
                    ));
                    i = end;
                } else {
                    tokens.push(Token::Ident(word));
                }
            }
            c if c.is_whitespace() => i += 1,
            c => {
                tokens.push(Token::Punct(c));
                i += 1;
            }
        }
    }
    tokens
}

fn string_end(chars: &[char], mut i: usize) -> usize {
    while let Some(&c) = chars.get(i) {
        match c {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

fn raw_string_end(chars: &[char], mut i: usize, hashes: usize) -> usize {
    while let Some(&c) = chars.get(i) {
        i += 1;
        if c == '"' && chars[i..].iter().take_while(|&&c| c == '#').count() >= hashes {
            return i + hashes;
        }
    }
    chars.len()
}

pub(crate) fn spells(tokens: &[Token], spelling: &[&str]) -> bool {
    tokens.len() >= spelling.len()
        && tokens.iter().zip(spelling).all(|(token, &text)| match token {
            Token::Ident(word) => word == text,
            Token::PathSep => text == "::",
            Token::Punct(c) => text.chars().eq([*c]),
            Token::Text(_) => false,
        })
}

pub(crate) fn without_test_items(tokens: &[Token]) -> (Vec<Token>, Vec<String>) {
    let mut kept = Vec::new();
    let mut test_modules = Vec::new();
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        if !spells(&tokens[i..], &["#", "[", "cfg", "(", "test", ")", "]"]) {
            kept.push(token.clone());
            i += 1;
            continue;
        }
        let end = item_end(tokens, i + 7);
        if let [.., Token::Ident(keyword), Token::Ident(name), Token::Punct(';')] = &tokens[i..end]
            && keyword == "mod"
        {
            test_modules.push(name.clone());
        }
        i = end;
    }
    (kept, test_modules)
}

fn item_end(tokens: &[Token], mut start: usize) -> usize {
    while spells(&tokens[start..], &["#", "["]) {
        start = group_end(tokens, start + 1);
    }
    if spells(&tokens[start..], &["pub", "("]) {
        start = group_end(tokens, start + 1);
    } else if spells(&tokens[start..], &["pub"]) {
        start += 1;
    }
    let word = |index: usize| match tokens.get(index) {
        Some(Token::Ident(word)) => word.as_str(),
        _ => "",
    };
    let ends_at_semicolon = matches!(word(start), "use" | "static" | "type" | "let")
        || (word(start) == "const" && !matches!(word(start + 1), "fn" | "unsafe" | "async" | "extern"));
    let is_item = ends_at_semicolon
        || matches!(
            word(start),
            "fn" | "mod"
                | "impl"
                | "struct"
                | "enum"
                | "trait"
                | "union"
                | "unsafe"
                | "async"
                | "extern"
                | "const"
                | "macro_rules"
        );
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(close @ (')' | ']' | '}')) => {
                if depth == 0 {
                    return index;
                }
                depth -= 1;
                if depth == 0 && *close == '}' && !ends_at_semicolon {
                    return index + 1;
                }
            }
            Token::Punct(';') if depth == 0 => return index + 1,
            Token::Punct(',') if depth == 0 && !is_item => return index + 1,
            _ => {}
        }
    }
    tokens.len()
}

pub(crate) fn group_end(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}
