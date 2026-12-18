// SPDX-License-Identifier: MIT
//! Reading a crate's Rust sources: the tokens of its code, and which of
//! them are test code.

use std::{
    collections::BTreeSet,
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

/// Every Rust file at or under `path`, each with its path from `repo_root`
/// spelled with `/` between its parts, in the order of those paths.
pub(crate) fn read_sources(repo_root: &Path, path: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    if path.is_dir() {
        read_rust_sources(repo_root, path, &mut files)?;
    } else if path.extension().is_some_and(|extension| extension == "rs") && path.is_file() {
        let source = fs::read_to_string(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        files.push((path.strip_prefix(repo_root).unwrap_or(path).to_path_buf(), source));
    }
    let mut files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect();
    files.sort();
    Ok(files)
}

/// One source file as the checks read it.
pub(crate) struct SourceFile<'a, P> {
    pub(crate) path: &'a P,
    /// Its tokens outside the items under `#[cfg(test)]`.
    pub(crate) code: Vec<Token>,
    /// Whether the whole file is test code, as [`test_only_files`] decides.
    pub(crate) test_only: bool,
    /// Whether the whole file is compiled for tests alone: the `mod` that
    /// declares it, or a module around that, is under a `cfg` that
    /// [`cfg_requires_tests`].
    pub(crate) for_tests: bool,
    /// The modules it declares with a file of their own, tests included.
    pub(crate) declares: Vec<DeclaredModule>,
}

/// Reads each file's tokens and decides which are test code: the one
/// definition every check of the sources uses.
pub(crate) fn read_code<P: AsRef<Path>>(files: &[(P, String)]) -> Vec<SourceFile<'_, P>> {
    let tokens: Vec<Vec<Token>> = files.iter().map(|(_, source)| code_tokens(source)).collect();
    let declared: Vec<(&Path, Vec<DeclaredModule>)> = files
        .iter()
        .zip(&tokens)
        .map(|((path, _), tokens)| (path.as_ref(), declared_modules(tokens)))
        .collect();
    let test_only = test_only_files(&declared);
    let for_tests = files_declared(&declared, |module| module.for_tests);
    files
        .iter()
        .zip(&tokens)
        .zip(declared)
        .zip(test_only.into_iter().zip(for_tests))
        .map(
            |((((path, _), tokens), (_, declares)), (test_only, for_tests))| SourceFile {
                path,
                code: without_test_items(tokens),
                test_only,
                for_tests,
                declares,
            },
        )
        .collect()
}

/// For each file, whether it holds only test code: the `mod` that declares
/// it is under `#[cfg(test)]`, or it is inside such a module. What a file is
/// called decides nothing. The paths share one base, and each crate's
/// sources are under a directory named `src` or at that base.
pub(crate) fn test_only_files(files: &[(&Path, Vec<DeclaredModule>)]) -> Vec<bool> {
    files_declared(files, |module| module.test_only)
}

/// For each file, whether a `mod` that `picked` holds of declares it, or it
/// is inside such a module.
fn files_declared(files: &[(&Path, Vec<DeclaredModule>)], picked: fn(&DeclaredModule) -> bool) -> Vec<bool> {
    let mut named = BTreeSet::new();
    let mut inside = Vec::new();
    for (path, declares) in files {
        let beside = path.parent().unwrap_or(Path::new(""));
        let own = module_folder(path);
        for module in declares.iter().filter(|module| picked(module)) {
            let within = module.inside.iter().fold(own.clone(), |folder, name| folder.join(name));
            match &module.file {
                Some(file) if module.inside.is_empty() => {
                    named.insert(beside.join(file));
                }
                Some(file) => {
                    named.insert(within.join(file));
                }
                None => {
                    named.insert(within.join(format!("{}.rs", module.name)));
                    inside.push(within.join(&module.name));
                }
            }
        }
    }
    files
        .iter()
        .map(|(path, _)| named.contains(*path) || inside.iter().any(|folder| path.starts_with(folder)))
        .collect()
}

/// The directory the modules a file declares are kept in.
pub(crate) fn module_folder(path: &Path) -> PathBuf {
    let stem = path.with_extension("");
    let is_root_file = is_binary_root(path)
        || stem
            .file_name()
            .is_some_and(|name| name == "mod" || name == "lib" || name == "main");
    match stem.parent() {
        Some(parent) if is_root_file => parent.to_path_buf(),
        _ => stem,
    }
}

/// For each file, the path its module's name gives it: its own, or, for a
/// module declared with `#[path]`, where a module of the declared name is
/// kept, as that directory's `mod.rs`. What is inside such a module moves
/// with it: the files of the directory a `mod.rs` so named is in, and the
/// modules any other file so named declares, which are kept beside it. A
/// check that reads a module's name from its path reads it from these, so
/// it names the module as the code does.
pub(crate) fn declared_places<P: AsRef<Path>>(files: &[SourceFile<'_, P>]) -> Vec<PathBuf> {
    let kept: Vec<&Path> = files.iter().map(|file| file.path.as_ref()).collect();
    let mut places: Vec<PathBuf> = kept.iter().map(|path| path.to_path_buf()).collect();
    for _ in 0..files.len() {
        let mut moved_files: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut moved_folders: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (file, place) in files.iter().zip(&places) {
            let path = file.path.as_ref();
            for module in &file.declares {
                let Some(named) = &module.file else {
                    continue;
                };
                let beside = if module.inside.is_empty() {
                    path.parent().unwrap_or(Path::new("")).to_path_buf()
                } else {
                    module
                        .inside
                        .iter()
                        .fold(module_folder(path), |folder, name| folder.join(name))
                };
                let named = without_dots(&beside.join(named));
                let home = module
                    .inside
                    .iter()
                    .fold(modules_home(place), |folder, name| folder.join(name))
                    .join(&module.name);
                let folder = named.parent().unwrap_or(Path::new("")).to_path_buf();
                if named.file_stem().is_some_and(|stem| stem == "mod") {
                    moved_folders.push((folder, home.clone()));
                } else if let Some(at) = kept.iter().position(|path| *path == named) {
                    for inner in files[at].declares.iter().filter(|inner| inner.file.is_none()) {
                        let (from, to) = inner
                            .inside
                            .iter()
                            .fold((folder.clone(), home.clone()), |(from, to), name| {
                                (from.join(name), to.join(name))
                            });
                        let file_name = format!("{}.rs", inner.name);
                        moved_files.push((from.join(&file_name), to.join(&file_name)));
                        moved_folders.push((from.join(&inner.name), to.join(&inner.name)));
                    }
                }
                moved_files.push((named, home.join("mod.rs")));
            }
        }
        let placed: Vec<PathBuf> = kept
            .iter()
            .map(|path| {
                if let Some((_, to)) = moved_files.iter().rev().find(|(from, _)| from == path) {
                    return to.clone();
                }
                moved_folders
                    .iter()
                    .filter_map(|(from, to)| Some((from, to.join(path.strip_prefix(from).ok()?))))
                    .max_by_key(|(from, _)| from.components().count())
                    .map_or_else(|| path.to_path_buf(), |(_, to)| to)
            })
            .collect();
        if placed == places {
            break;
        }
        places = placed;
    }
    places
}

/// The directory the modules a file declares are named in: its
/// [`module_folder`], or, for a binary's root file found by its place, the
/// directory of the binary's name beside it.
fn modules_home(path: &Path) -> PathBuf {
    if is_binary_root(path) {
        path.with_extension("")
    } else {
        module_folder(path)
    }
}

/// `path` with each `.` left out and each `..` taken with the directory
/// before it.
fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir if plain.file_name().is_some_and(|name| name != "..") => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

/// Whether `path` is the root file of a binary Cargo finds by its place: a
/// file directly inside the `bin` directory of a crate's sources.
pub(crate) fn is_binary_root(path: &Path) -> bool {
    path.parent().is_some_and(|folder| {
        folder.file_name().is_some_and(|name| name == "bin")
            && folder
                .parent()
                .is_none_or(|src| src.as_os_str().is_empty() || src.ends_with("src"))
    })
}

/// A module declared with a file of its own: `mod name;`.
pub(crate) struct DeclaredModule {
    /// The modules written around the declaration in the same file.
    pub(crate) inside: Vec<String>,
    pub(crate) name: String,
    /// The file a `#[path]` gives it.
    pub(crate) file: Option<String>,
    /// Whether it, or a module around it, is under `#[cfg(test)]`.
    pub(crate) test_only: bool,
    /// Whether it, or a module around it, is under a `cfg` that
    /// [`cfg_requires_tests`].
    pub(crate) for_tests: bool,
}

/// Whether an attribute, as the tokens between its brackets, is a `cfg`
/// that holds in tests alone: one that requires `test` or the
/// `test-support` feature, which tests turn on and what ships does not.
/// `all(…)` requires it where one of its parts does, `any(…)` where every
/// part does, and `not(…)` never does.
pub(crate) fn cfg_requires_tests(attribute: &[Token]) -> bool {
    match attribute {
        [Token::Ident(cfg), Token::Punct('('), predicate @ .., Token::Punct(')')] if cfg == "cfg" => {
            predicate_requires_tests(predicate)
        }
        _ => false,
    }
}

fn predicate_requires_tests(predicate: &[Token]) -> bool {
    match predicate {
        [Token::Ident(word)] => word == "test" || word == "kani",
        [Token::Ident(key), Token::Punct('='), Token::Text(value)] => key == "feature" && value == "test-support",
        [Token::Ident(word), Token::Punct('('), inside @ .., Token::Punct(')')] => {
            let mut parts = Vec::new();
            let mut start = 0;
            let mut depth = 0_usize;
            for (index, token) in inside.iter().enumerate() {
                match token {
                    Token::Punct('(') => depth += 1,
                    Token::Punct(')') => depth = depth.saturating_sub(1),
                    Token::Punct(',') if depth == 0 => {
                        parts.push(&inside[start..index]);
                        start = index + 1;
                    }
                    _ => {}
                }
            }
            parts.push(&inside[start..]);
            parts.retain(|part| !part.is_empty());
            match word.as_str() {
                "all" => parts.iter().any(|part| predicate_requires_tests(part)),
                "any" => !parts.is_empty() && parts.iter().all(|part| predicate_requires_tests(part)),
                _ => false,
            }
        }
        _ => false,
    }
}

fn declared_modules(tokens: &[Token]) -> Vec<DeclaredModule> {
    let mut declared = Vec::new();
    let mut open: Vec<(usize, String, bool, bool)> = Vec::new();
    let mut braces = 0_usize;
    let mut under_test = false;
    let mut for_tests = false;
    let mut file = None;
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        if spells(&tokens[i..], &["#", "["]) {
            let end = group_end(tokens, i + 1);
            let attribute = tokens.get(i + 2..end.saturating_sub(1)).unwrap_or_default();
            under_test |= attribute.len() == 4
                && (spells(attribute, &["cfg", "(", "test", ")"]) || spells(attribute, &["cfg", "(", "kani", ")"]));
            for_tests |= cfg_requires_tests(attribute);
            if let [Token::Ident(key), Token::Punct('='), Token::Text(path)] = attribute
                && key == "path"
            {
                file = Some(path.clone());
            }
            i = end;
            continue;
        }
        if spells(&tokens[i..], &["pub", "("]) {
            i = group_end(tokens, i + 1);
            continue;
        }
        if spells(&tokens[i..], &["pub"]) {
            i += 1;
            continue;
        }
        if let [
            Token::Ident(keyword),
            Token::Ident(name),
            Token::Punct(after @ (';' | '{')),
            ..,
        ] = &tokens[i..]
            && keyword == "mod"
        {
            let test_only = under_test || open.iter().any(|(_, _, test_only, _)| *test_only);
            let for_tests = for_tests || open.iter().any(|(_, _, _, for_tests)| *for_tests);
            if *after == ';' {
                declared.push(DeclaredModule {
                    inside: open.iter().map(|(_, name, ..)| name.clone()).collect(),
                    name: name.clone(),
                    file: file.take(),
                    test_only,
                    for_tests,
                });
            } else {
                open.push((braces, name.clone(), test_only, for_tests));
                braces += 1;
            }
            i += 3;
        } else {
            match token {
                Token::Punct('{') => braces += 1,
                Token::Punct('}') => {
                    braces = braces.saturating_sub(1);
                    if open.last().is_some_and(|(depth, ..)| *depth == braces) {
                        open.pop();
                    }
                }
                _ => {}
            }
            i += 1;
        }
        under_test = false;
        for_tests = false;
        file = None;
    }
    declared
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

pub(crate) fn without_test_items(tokens: &[Token]) -> Vec<Token> {
    let mut kept = Vec::new();
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        if !spells(&tokens[i..], &["#", "[", "cfg", "(", "test", ")", "]"])
            && !spells(&tokens[i..], &["#", "[", "cfg", "(", "kani", ")", "]"])
        {
            kept.push(token.clone());
            i += 1;
            continue;
        }
        i = item_end(tokens, i + 7);
    }
    kept
}

/// The index after the item, the field, or the statement that starts at
/// `start`, with the attributes written before it there.
pub(crate) fn item_end(tokens: &[Token], mut start: usize) -> usize {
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

/// The index after the list of types that opens at `at`, or `at` where none
/// does.
pub(crate) fn after_types(tokens: &[Token], at: usize) -> usize {
    if tokens.get(at) != Some(&Token::Punct('<')) {
        return at;
    }
    let mut depth = 0_usize;
    let mut index = at;
    while let Some(token) = tokens.get(index) {
        match token {
            Token::Punct('(' | '[' | '{') => {
                index = group_end(tokens, index).max(index + 1);
                continue;
            }
            Token::Punct('<') => depth += 1,
            Token::Punct('>') if tokens[index - 1] == Token::Punct('-') => {}
            Token::Punct('>') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    tokens.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_only(files: &[(&str, &str)]) -> Vec<&'static str> {
        let listed: Vec<(&Path, Vec<DeclaredModule>)> = files
            .iter()
            .map(|&(path, source)| (Path::new(path), declared_modules(&code_tokens(source))))
            .collect();
        let paths: Vec<&'static str> = files
            .iter()
            .map(|&(path, _)| -> &'static str { Box::leak(path.to_owned().into_boxed_str()) })
            .collect();
        paths
            .into_iter()
            .zip(test_only_files(&listed))
            .filter_map(|(path, test_only)| test_only.then_some(path))
            .collect()
    }

    #[test]
    fn a_file_declared_under_cfg_test_is_test_code_whatever_it_is_called() {
        let files = [
            (
                "lib.rs",
                "mod agent;\n#[cfg(test)]\nmod tree_tests;\n#[cfg(test)]\npub(crate) mod contract;\nmod tests;\n",
            ),
            ("tree_tests.rs", ""),
            ("contract.rs", "mod wire;\n"),
            ("contract/wire.rs", ""),
            ("tests.rs", ""),
            ("tests/deep.rs", ""),
            ("agent.rs", "mod tests;\n#[cfg(test)]\nmod controller_tests;\n"),
            ("agent/tests.rs", ""),
            ("agent/controller_tests/mod.rs", ""),
            ("agent/controller_tests/fixtures.rs", ""),
            ("controller_tests.rs", ""),
        ];
        assert_eq!(
            test_only(&files),
            [
                "tree_tests.rs",
                "contract.rs",
                "contract/wire.rs",
                "agent/controller_tests/mod.rs",
                "agent/controller_tests/fixtures.rs",
            ]
        );
    }

    #[test]
    fn a_module_written_inside_a_test_module_is_test_code_too() {
        let files = [
            (
                "a/mod.rs",
                "#[cfg(test)]\nmod tests {\n    mod helpers;\n}\nmod live {\n    #[cfg(test)]\n    mod checks;\n    mod code;\n}\nmod after;\n",
            ),
            ("a/tests/helpers.rs", ""),
            ("a/live/checks.rs", ""),
            ("a/live/code.rs", ""),
            ("a/after.rs", ""),
            ("a/helpers.rs", ""),
        ];
        assert_eq!(test_only(&files), ["a/tests/helpers.rs", "a/live/checks.rs"]);
    }

    fn places(files: &[(&str, &str)]) -> Vec<String> {
        let files: Vec<(PathBuf, String)> = files
            .iter()
            .map(|&(path, source)| (PathBuf::from(path), source.to_owned()))
            .collect();
        declared_places(&read_code(&files))
            .iter()
            .map(|place| place.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_module_declared_with_a_path_is_placed_by_its_name() {
        assert_eq!(
            places(&[
                (
                    "lib.rs",
                    "#[path = \"first.rs\"]\nmod a;\n#[path = \"parts/mod.rs\"]\npub(crate) mod b;\nmod c;\n"
                ),
                ("first.rs", "mod x;\nmod wide {\n    mod y;\n}\n"),
                ("x.rs", ""),
                ("x/deep.rs", ""),
                ("wide/y.rs", ""),
                ("first/stray.rs", ""),
                ("parts/mod.rs", "#[path = \"../far/third.rs\"]\nmod d;\n"),
                ("parts/inner.rs", ""),
                ("parts/inner/deep.rs", ""),
                ("far/third.rs", ""),
                ("c.rs", "mod inline {\n    #[path = \"fourth.rs\"]\n    mod e;\n}\n"),
                ("c/inline/fourth.rs", ""),
                ("c/plain.rs", ""),
            ]),
            [
                "lib.rs",
                "a/mod.rs",
                "a/x.rs",
                "a/x/deep.rs",
                "a/wide/y.rs",
                "first/stray.rs",
                "b/mod.rs",
                "b/inner.rs",
                "b/inner/deep.rs",
                "b/d/mod.rs",
                "c.rs",
                "c/inline/e/mod.rs",
                "c/plain.rs",
            ]
        );
        assert_eq!(
            places(&[
                ("bin/tool.rs", "#[path = \"tool/parts.rs\"]\nmod pieces;\n"),
                ("bin/tool/parts.rs", ""),
                ("bin/other/main.rs", "#[path = \"cli.rs\"]\nmod run;\n"),
                ("bin/other/cli.rs", ""),
            ]),
            [
                "bin/tool.rs",
                "bin/tool/pieces/mod.rs",
                "bin/other/main.rs",
                "bin/other/run/mod.rs"
            ]
        );
    }

    #[test]
    fn a_cfg_is_for_tests_where_it_requires_test_or_the_test_support_feature() {
        let attribute = |text: &str| cfg_requires_tests(&code_tokens(text));
        for requires in [
            "cfg(test)",
            "cfg(feature = \"test-support\")",
            "cfg(any(test, feature = \"test-support\"))",
            "cfg(any(test, feature = \"test-support\",))",
            "cfg(all(test, unix))",
            "cfg(all(target_os = \"linux\", feature = \"test-support\"))",
            "cfg(all(unix, any(test, feature = \"test-support\")))",
            "cfg(any(all(test, unix), all(feature = \"test-support\", not(unix))))",
        ] {
            assert!(attribute(requires), "{requires}");
        }
        for holds_in_what_ships in [
            "cfg(not(test))",
            "cfg(any(test, unix))",
            "cfg(any())",
            "cfg(all())",
            "cfg(feature = \"nested\")",
            "cfg(feature = \"test-support-extra\")",
            "cfg(all(unix, not(feature = \"test-support\")))",
            "cfg(any(test, all(unix, feature = \"nested\")))",
            "cfg_attr(test, allow(dead_code))",
            "doc(cfg(test))",
            "test",
        ] {
            assert!(!attribute(holds_in_what_ships), "{holds_in_what_ships}");
        }
    }

    #[test]
    fn a_file_declared_under_a_cfg_for_tests_is_for_tests() {
        let files: Vec<(PathBuf, String)> = [
            (
                "lib.rs",
                concat!(
                    "mod live;\n",
                    "#[cfg(test)]\nmod checks;\n",
                    "#[cfg(feature = \"test-support\")]\npub mod hooks;\n",
                    "#[cfg(any(test, feature = \"test-support\"))]\npub mod support {\n    mod deep;\n}\n",
                    "#[cfg(feature = \"nested\")]\nmod nested;\n",
                    "#[cfg(feature = \"test-support\")]\n#[path = \"far.rs\"]\nmod near;\n",
                ),
            ),
            ("live.rs", ""),
            ("checks.rs", ""),
            ("hooks.rs", "mod inner;\n"),
            ("hooks/inner.rs", ""),
            ("support/deep.rs", ""),
            ("nested.rs", ""),
            ("far.rs", ""),
        ]
        .iter()
        .map(|&(path, source)| (PathBuf::from(path), source.to_owned()))
        .collect();
        let read: Vec<(String, bool, bool)> = read_code(&files)
            .iter()
            .map(|file| (file.path.to_string_lossy().into_owned(), file.test_only, file.for_tests))
            .collect();
        let expected = [
            ("lib.rs", false, false),
            ("live.rs", false, false),
            ("checks.rs", true, true),
            ("hooks.rs", false, true),
            ("hooks/inner.rs", false, true),
            ("support/deep.rs", false, true),
            ("nested.rs", false, false),
            ("far.rs", false, true),
        ]
        .map(|(path, test_only, for_tests)| (path.to_owned(), test_only, for_tests));
        assert_eq!(read, expected);
    }

    #[test]
    fn a_test_module_is_found_where_its_declaration_puts_it() {
        let files = [
            (
                "crates/tool/src/bin/tool.rs",
                "#[cfg(test)]\nmod checks;\n#[cfg(test)]\n#[path = \"tool/cases.rs\"]\nmod cases;\n",
            ),
            ("crates/tool/src/bin/checks.rs", ""),
            ("crates/tool/src/bin/tool/checks.rs", ""),
            ("crates/tool/src/bin/tool/cases.rs", ""),
            ("crates/tool/src/part.rs", "#[cfg(test)]\nmod checks;\n"),
            ("crates/tool/src/part/checks.rs", ""),
            ("crates/tool/src/checks.rs", ""),
        ];
        assert_eq!(
            test_only(&files),
            [
                "crates/tool/src/bin/checks.rs",
                "crates/tool/src/bin/tool/cases.rs",
                "crates/tool/src/part/checks.rs",
            ]
        );
    }

    #[test]
    fn kani_verification_items_and_modules_are_excluded_from_shipped_code() {
        let tokens = code_tokens("pub fn live() {}\n#[cfg(kani)]\nmod proofs { fn check() {} }\npub fn after() {}\n");
        let kept = without_test_items(&tokens);
        assert!(kept.iter().any(|t| matches!(t, Token::Ident(word) if word == "live")));
        assert!(kept.iter().any(|t| matches!(t, Token::Ident(word) if word == "after")));
        assert!(!kept.iter().any(|t| matches!(t, Token::Ident(word) if word == "proofs")));

        let files = [
            ("lib.rs", "mod live;\n#[cfg(kani)]\nmod proofs;\n"),
            ("live.rs", ""),
            ("proofs.rs", ""),
        ];
        assert_eq!(test_only(&files), ["proofs.rs"]);
        assert!(cfg_requires_tests(&code_tokens("cfg(kani)")));
        assert!(!cfg_requires_tests(&code_tokens("cfg(not(kani))")));
        assert!(!cfg_requires_tests(&code_tokens("cfg(any(kani, unix))")));
    }
}
