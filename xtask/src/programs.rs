// SPDX-License-Identifier: MIT
//! The programs a crate's sources start, read from the code: the string
//! that names each, and the starts no string names.
//!
//! A program is started where `Command::new` is given its name, and where a
//! function that hands a parameter on to such a start is called. What is
//! given is read as the name where it is:
//!
//! - a string, alone or inside `Path::new`, `PathBuf::from`, `OsStr::new`,
//!   `OsString::from`, or `String::from`, with or without a borrow before
//!   it and a conversion after it (`.into()`, `.to_owned()`, `.as_ref()`,
//!   and the like);
//! - a constant or a static, found in its file, in the module its path or
//!   its `use` names, in its crate, or, failing those, anywhere in the
//!   sources read, whose value is read the same way;
//! - a `let` of the same function, whose value is read the same way, with
//!   each branch of an `if` and `else` read on its own;
//! - a parameter of the function the start is in, which makes that function
//!   one that starts what it is given: each call of it is read as a start.
//!   A call is matched by the function's name: in the file that declares
//!   it, in the other files of its crate that declare none of that name,
//!   and, where it is `pub`, in the other crates' files that name it in a
//!   `use` or call it by a path;
//! - `current_exe()`, which is the program itself and no other.
//!
//! A string that is the whole path of a file in one of the system's program
//! folders names a program wherever it is written, since such a path is
//! written to be run: this is how a program kept in a constant that a
//! closure or a table hands to a start is found.
//!
//! Anything else given to a start is a name made as the program runs: a
//! setting, a recipe's step, an argument. Such a start is reported with the
//! function it is in, and names no program here. A program named only among
//! the arguments of another, as `timeout` and `sh -c` are given theirs, is
//! not found.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use crate::{
    modules::use_tree_imports,
    source::{Token, group_end, read_code, spells},
    test_hooks::kept_out_of_what_ships,
};

/// The folders a string names a program by its whole path in.
const PROGRAM_FOLDERS: [&str; 7] = [
    "/bin/",
    "/sbin/",
    "/usr/bin/",
    "/usr/sbin/",
    "/usr/local/bin/",
    "/usr/local/sbin/",
    "/usr/libexec/",
];

/// The types whose constructor, given a string, is that string as a path or
/// a name.
const NAME_TYPES: [(&str, &str); 5] = [
    ("Path", "new"),
    ("PathBuf", "from"),
    ("OsStr", "new"),
    ("OsString", "from"),
    ("String", "from"),
];

/// The methods that give a name back as another type and change nothing of
/// it.
const CONVERSIONS: [&str; 9] = [
    "into",
    "to_owned",
    "to_string",
    "as_ref",
    "as_str",
    "as_os_str",
    "as_path",
    "to_path_buf",
    "clone",
];

/// How far a name is followed through constants and `let`s.
const FOLLOWED: usize = 8;

/// What the sources say of the programs they start, outside tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Programs {
    /// Each string that names a program where one is started, as the file
    /// that writes it and the string as the source has it.
    pub(crate) named: BTreeSet<(String, String)>,
    /// Each start no string names, as its file and the function it is in.
    pub(crate) unnamed: BTreeSet<(String, String)>,
}

/// The program a string names: what follows its last `/`.
pub(crate) fn program_of(literal: &str) -> &str {
    literal.rsplit('/').next().unwrap_or(literal)
}

/// Whether `text` is the whole path of a file in one of
/// [`PROGRAM_FOLDERS`].
fn is_program_path(text: &str) -> bool {
    PROGRAM_FOLDERS.iter().any(|folder| {
        text.strip_prefix(folder).is_some_and(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        })
    })
}

/// A function, as a start inside it and a call of it are read.
struct Function {
    name: String,
    /// Whether it is declared `pub`, for every crate.
    public: bool,
    /// Whether its first parameter is `self`.
    receiver: bool,
    /// Its parameters after `self`, each by its name where it is one name.
    parameters: Vec<Option<String>>,
    body: Range<usize>,
}

/// A constant or a static, with the tokens of its value.
struct Constant {
    name: String,
    value: Range<usize>,
}

/// One file's code outside tests.
struct File<'a> {
    path: &'a str,
    /// The path of its crate: what is before `/src/`.
    krate: &'a str,
    /// The name of the module it is the file of.
    module: String,
    tokens: Vec<Token>,
    functions: Vec<Function>,
    constants: Vec<Constant>,
    imports: Vec<(Vec<String>, String)>,
}

/// What a start is given, once read.
enum Value {
    /// A string, and the file that writes it.
    Literal(usize, String),
    /// The parameter at this place of the function the start is in.
    Parameter(usize),
    /// The program itself.
    Own,
    /// A name made as the program runs.
    Unnamed,
}

/// How a call is written before the function's name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    /// `name(…)`.
    Bare,
    /// `path::name(…)`.
    Path,
    /// `value.name(…)`.
    Method,
}

/// A function that starts the program some of its parameters name: its
/// file and its name, with the places of those parameters.
type Starters = BTreeMap<(usize, String), BTreeSet<usize>>;

/// Something a start is given: its file, and where its tokens there start
/// and end.
type Site = (usize, usize, usize);

/// Reads the programs `files` start. Each path is from the repository root,
/// and a file that is test code, or is compiled for tests alone, is not
/// read.
pub(crate) fn program_starts(files: &[(String, String)]) -> Programs {
    let read = Sources::new(files);
    let mut sites: BTreeSet<Site> = read.direct_starts();
    let mut starters = Starters::new();
    loop {
        let before = (sites.len(), starters.values().map(BTreeSet::len).sum::<usize>());
        for &(file, start, end) in &sites {
            let Some(function) = read.function_around(file, start) else {
                continue;
            };
            for value in read.values_at(file, start..end) {
                if let Value::Parameter(place) = value {
                    starters.entry((file, function.name.clone())).or_default().insert(place);
                }
            }
        }
        sites.extend(read.calls_of(&starters));
        if before == (sites.len(), starters.values().map(BTreeSet::len).sum::<usize>()) {
            break;
        }
    }

    let mut programs = Programs::default();
    for &(file, start, end) in &sites {
        let function = read.function_around(file, start);
        for value in read.values_at(file, start..end) {
            match value {
                Value::Literal(written_in, text) => {
                    programs.named.insert((read.files[written_in].path.to_owned(), text));
                }
                Value::Unnamed => {
                    programs.unnamed.insert((
                        read.files[file].path.to_owned(),
                        function.map(|function| function.name.clone()).unwrap_or_default(),
                    ));
                }
                Value::Parameter(_) | Value::Own => {}
            }
        }
    }
    for file in &read.files {
        for token in &file.tokens {
            if let Token::Text(text) = token
                && is_program_path(text)
            {
                programs.named.insert((file.path.to_owned(), text.clone()));
            }
        }
    }
    programs
}

struct Sources<'a> {
    files: Vec<File<'a>>,
}

impl<'a> Sources<'a> {
    fn new(files: &'a [(String, String)]) -> Self {
        let files = read_code(files)
            .into_iter()
            .filter(|file| !file.test_only && !file.for_tests)
            .map(|file| {
                let kept_out = kept_out_of_what_ships(&file.code);
                let tokens: Vec<Token> = file
                    .code
                    .into_iter()
                    .enumerate()
                    .filter(|(at, _)| !kept_out.iter().any(|&(from, to)| from <= *at && *at < to))
                    .map(|(_, token)| token)
                    .collect();
                let path = file.path.as_str();
                let krate = path.split_once("/src/").map_or(path, |(krate, _)| krate);
                File {
                    path,
                    krate,
                    module: module_name(path),
                    functions: functions(&tokens),
                    constants: constants(&tokens),
                    imports: imports(&tokens),
                    tokens,
                }
            })
            .collect();
        Self { files }
    }

    /// What each `Command::new` is given.
    fn direct_starts(&self) -> BTreeSet<Site> {
        let mut sites = BTreeSet::new();
        for (index, file) in self.files.iter().enumerate() {
            for at in 0..file.tokens.len() {
                if spells(&file.tokens[at..], &["Command", "::", "new", "("]) {
                    let close = group_end(&file.tokens, at + 3);
                    sites.insert((index, at + 4, close.saturating_sub(1).max(at + 4)));
                }
            }
        }
        sites
    }

    /// What each call of a function of `starters` gives the parameters that
    /// name a program.
    fn calls_of(&self, starters: &Starters) -> BTreeSet<Site> {
        let names: BTreeSet<&str> = starters.keys().map(|(_, name)| name.as_str()).collect();
        let mut sites = BTreeSet::new();
        for (index, file) in self.files.iter().enumerate() {
            let tokens = &file.tokens;
            for at in 0..tokens.len() {
                let [Token::Ident(name), Token::Punct('('), ..] = &tokens[at..] else {
                    continue;
                };
                let before = at.checked_sub(1).map(|before| &tokens[before]);
                if !names.contains(name.as_str()) || matches!(before, Some(Token::Ident(word)) if word == "fn") {
                    continue;
                }
                let call = match before {
                    Some(Token::Punct('.')) => Call::Method,
                    Some(Token::PathSep) => Call::Path,
                    _ => Call::Bare,
                };
                let (places, with_self) = self.places_started(starters, index, name, call);
                if places.is_empty() {
                    continue;
                }
                let close = group_end(tokens, at + 1).saturating_sub(1).max(at + 2);
                let given = arguments(tokens, at + 2..close);
                let self_given = call == Call::Path && with_self.is_some_and(|after| after + 1 == given.len());
                for (place, given) in given.into_iter().skip(usize::from(self_given)).enumerate() {
                    if places.contains(&place) && !given.is_empty() {
                        sites.insert((index, given.start, given.end));
                    }
                }
            }
        }
        sites
    }

    /// The parameters that name a program of the function a file calls as
    /// `name`: the one it declares, or one of its crate where it declares
    /// none of that name, or a `pub` one of another crate that it names in
    /// a `use` or calls by a path. With them, how many parameters follow
    /// `self` where the function is a method, which a call by a path may
    /// give `self` to.
    fn places_started(
        &self,
        starters: &Starters,
        file: usize,
        name: &str,
        call: Call,
    ) -> (BTreeSet<usize>, Option<usize>) {
        let called_so = |function: &&Function| match call {
            Call::Bare => !function.receiver,
            Call::Method => function.receiver,
            Call::Path => true,
        };
        let declared = |in_file: usize| {
            self.files[in_file]
                .functions
                .iter()
                .filter(move |function| function.name == name)
        };
        let started_in = |in_file: usize| {
            let function = declared(in_file).find(called_so)?;
            let places = starters.get(&(in_file, name.to_owned()))?;
            Some((places, function.receiver.then_some(function.parameters.len())))
        };
        let here = &self.files[file];
        let others = || {
            starters
                .keys()
                .filter(|(_, starter)| starter == name)
                .map(|(other, _)| *other)
        };
        let named_here = call == Call::Path || here.imports.iter().any(|(_, imported)| imported == name);
        let found: Vec<_> = if declared(file).next().is_some() {
            started_in(file).into_iter().collect()
        } else {
            let in_crate: Vec<_> = others()
                .filter(|other| self.files[*other].krate == here.krate)
                .filter_map(started_in)
                .collect();
            if in_crate.is_empty() && named_here {
                others()
                    .filter(|other| declared(*other).any(|function| function.public))
                    .filter_map(started_in)
                    .collect()
            } else {
                in_crate
            }
        };
        (
            found.iter().flat_map(|(places, _)| places.iter().copied()).collect(),
            found.iter().find_map(|(_, with_self)| *with_self),
        )
    }

    /// The innermost function whose body holds the token at `at`.
    fn function_around(&self, file: usize, at: usize) -> Option<&Function> {
        self.files[file]
            .functions
            .iter()
            .filter(|function| function.body.contains(&at))
            .min_by_key(|function| function.body.len())
    }

    fn values_at(&self, file: usize, given: Range<usize>) -> Vec<Value> {
        let mut values = Vec::new();
        self.values(file, given.start, given, FOLLOWED, &mut values);
        values
    }

    /// Reads the tokens `given` of a file as the name of a program, where
    /// a `let` counts that is written before the token at `before`.
    fn values(&self, file: usize, before: usize, given: Range<usize>, follow: usize, values: &mut Vec<Value>) {
        let tokens = &self.files[file].tokens;
        let given = bare(tokens, given);
        let expression = &tokens[given.clone()];
        let Some(follow) = follow.checked_sub(1) else {
            values.push(Value::Unnamed);
            return;
        };
        match expression {
            [Token::Text(text)] => values.push(Value::Literal(file, text.clone())),
            [Token::Ident(word), ..] if word == "if" => {
                for branch in branches(tokens, given) {
                    match branch {
                        Some(branch) => self.values(file, before, branch, follow, values),
                        None => values.push(Value::Unnamed),
                    }
                }
            }
            [Token::Ident(name)] if !is_constant_name(name) => {
                let function = self.function_around(file, before);
                if let Some((at, value)) = function.and_then(|function| bound_before(tokens, function, name, before)) {
                    self.values(file, at, value, follow, values);
                } else if let Some(place) = function.and_then(|function| {
                    function
                        .parameters
                        .iter()
                        .position(|parameter| parameter.as_deref() == Some(name.as_str()))
                }) {
                    values.push(Value::Parameter(place));
                } else {
                    values.push(Value::Unnamed);
                }
            }
            _ if is_own_program(expression) => values.push(Value::Own),
            _ => match constant_path(expression) {
                Some(path) => {
                    let found = self.constants_named(file, &path);
                    if found.is_empty() {
                        values.push(Value::Unnamed);
                    }
                    for (in_file, constant) in found {
                        let value = self.files[in_file].constants[constant].value.clone();
                        self.values(in_file, value.start, value, follow, values);
                    }
                }
                None => values.push(Value::Unnamed),
            },
        }
    }

    /// The constants a file means by `path`, each as its file and its place
    /// among that file's constants: the ones of that name in the file, or
    /// in the module the path or a `use` names, or in the file's crate, or
    /// anywhere.
    fn constants_named(&self, file: usize, path: &[String]) -> Vec<(usize, usize)> {
        let Some((name, qualifier)) = path.split_last() else {
            return Vec::new();
        };
        let here = &self.files[file];
        let mut name = name.as_str();
        let mut module = qualifier.last().map(String::as_str);
        let named = |name: &str, keep: &dyn Fn(usize) -> bool| -> Vec<(usize, usize)> {
            self.files
                .iter()
                .enumerate()
                .filter(|(index, _)| keep(*index))
                .flat_map(|(index, in_file)| {
                    in_file
                        .constants
                        .iter()
                        .enumerate()
                        .filter(|(_, constant)| constant.name == name)
                        .map(move |(place, _)| (index, place))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        if matches!(module, None | Some("Self")) {
            let in_file = named(name, &|index| index == file);
            if !in_file.is_empty() {
                return in_file;
            }
            module = None;
            if let Some((full, _)) = here.imports.iter().find(|(_, imported)| imported == name)
                && let [.., from, real] = full.as_slice()
            {
                name = real;
                module = Some(from);
            }
        } else if let Some((full, _)) = here
            .imports
            .iter()
            .find(|(_, imported)| Some(imported.as_str()) == module)
            && let Some(real) = full.last()
        {
            module = Some(real);
        }
        if let Some(module) = module.filter(|module| !matches!(*module, "self" | "super" | "crate")) {
            let in_module = named(name, &|index| self.files[index].module == module);
            if !in_module.is_empty() {
                return in_module;
            }
        }
        let in_crate = named(name, &|index| self.files[index].krate == here.krate);
        if !in_crate.is_empty() {
            return in_crate;
        }
        named(name, &|_| true)
    }
}

/// The name of the module the file at `path` is the file of: its own name,
/// or its folder's for a `mod.rs`, or its crate's for the root file.
fn module_name(path: &str) -> String {
    let mut parts: Vec<&str> = path.trim_end_matches(".rs").split('/').collect();
    if matches!(parts.last(), Some(&("mod" | "lib" | "main"))) {
        parts.pop();
    }
    if parts.last() == Some(&"src") {
        parts.pop();
    }
    parts.last().copied().unwrap_or_default().replace('-', "_")
}

fn is_constant_name(name: &str) -> bool {
    name.chars().any(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// The path of the constant `expression` is, where it is one and nothing
/// else.
fn constant_path(expression: &[Token]) -> Option<Vec<String>> {
    let mut path = Vec::new();
    for (index, token) in expression.iter().enumerate() {
        match token {
            Token::Ident(word) if index % 2 == 0 => path.push(word.clone()),
            Token::PathSep if index % 2 == 1 => {}
            _ => return None,
        }
    }
    (expression.len() % 2 == 1 && path.last().is_some_and(|name| is_constant_name(name))).then_some(path)
}

/// Whether `expression` is a call of `current_exe`, by any path.
fn is_own_program(expression: &[Token]) -> bool {
    let Some(call) = expression.len().checked_sub(3) else {
        return false;
    };
    spells(&expression[call..], &["current_exe", "(", ")"])
        && expression[..call]
            .iter()
            .all(|token| matches!(token, Token::Ident(_) | Token::PathSep))
}

/// `given` without what leaves the name it holds as it is: a borrow or a
/// dereference before it, parentheses around it, a `?` or a conversion of
/// [`CONVERSIONS`] after it, and a constructor of [`NAME_TYPES`] around it.
fn bare(tokens: &[Token], mut given: Range<usize>) -> Range<usize> {
    loop {
        let expression = &tokens[given.clone()];
        let (start, end) = (given.start, given.end);
        given = match expression {
            [Token::Punct('&' | '*'), ..] => start + 1..end,
            [Token::Ident(word), _, ..] if word == "mut" => start + 1..end,
            [.., Token::Punct('?')] => start..end - 1,
            [
                ..,
                Token::Punct('.'),
                Token::Ident(method),
                Token::Punct('('),
                Token::Punct(')'),
            ] if CONVERSIONS.contains(&method.as_str()) => start..end - 4,
            [Token::Punct('('), .., Token::Punct(')')] if group_end(tokens, start) == end => start + 1..end - 1,
            _ => match constructed_from(expression) {
                Some(inside) => start + inside.start..start + inside.end,
                None => return given,
            },
        };
    }
}

/// What a constructor of [`NAME_TYPES`] is given, where `expression` is
/// such a call and nothing else.
fn constructed_from(expression: &[Token]) -> Option<Range<usize>> {
    let open = expression
        .iter()
        .position(|token| !matches!(token, Token::Ident(_) | Token::PathSep))?;
    let [.., Token::Ident(type_name), Token::PathSep, Token::Ident(constructor)] = &expression[..open] else {
        return None;
    };
    let is_one = NAME_TYPES.contains(&(type_name.as_str(), constructor.as_str()));
    let inside = open + 1..expression.len().checked_sub(1)?;
    (is_one
        && expression[open] == Token::Punct('(')
        && group_end(expression, open) == expression.len()
        && arguments(expression, inside.clone()).len() == 1)
        .then_some(inside)
}

/// The value each branch of the `if` that `given` is ends with, or none
/// where a branch ends with no value or the `if` has no `else`.
fn branches(tokens: &[Token], given: Range<usize>) -> Vec<Option<Range<usize>>> {
    let mut found = Vec::new();
    let mut at = given.start;
    loop {
        let Some(open) = block_start(tokens, at + 1..given.end) else {
            found.push(None);
            return found;
        };
        let close = group_end(tokens, open).min(given.end);
        found.push(last_value(tokens, open + 1..close.saturating_sub(1).max(open + 1)));
        match &tokens[close..given.end] {
            [Token::Ident(otherwise), Token::Ident(again), ..] if otherwise == "else" && again == "if" => {
                at = close + 1;
            }
            [Token::Ident(otherwise), Token::Punct('{'), ..]
                if otherwise == "else" && group_end(tokens, close + 1) == given.end =>
            {
                found.push(last_value(tokens, close + 2..given.end - 1));
                return found;
            }
            _ => {
                found.push(None);
                return found;
            }
        }
    }
}

/// The first `{` among `within` that is inside no other group.
fn block_start(tokens: &[Token], within: Range<usize>) -> Option<usize> {
    let mut at = within.start;
    while at < within.end {
        match tokens[at] {
            Token::Punct('{') => return Some(at),
            Token::Punct('(' | '[') => at = group_end(tokens, at),
            _ => at += 1,
        }
    }
    None
}

/// What a block's tokens end with after its last statement, where that is
/// something.
fn last_value(tokens: &[Token], block: Range<usize>) -> Option<Range<usize>> {
    let mut start = block.start;
    let mut at = block.start;
    while at < block.end {
        match tokens[at] {
            Token::Punct('(' | '[' | '{') => at = group_end(tokens, at).max(at + 1),
            Token::Punct(';') => {
                at += 1;
                start = at;
            }
            _ => at += 1,
        }
    }
    (start < block.end).then_some(start..block.end)
}

/// The value the last `let` of `name` before the token at `before` gives
/// it in `function`, with where that `let` is.
fn bound_before(tokens: &[Token], function: &Function, name: &str, before: usize) -> Option<(usize, Range<usize>)> {
    let end = before.min(function.body.end);
    (function.body.start..end).rev().find_map(|at| {
        if !spells(&tokens[at..], &["let"]) {
            return None;
        }
        let named = if spells(&tokens[at + 1..], &["mut"]) {
            at + 2
        } else {
            at + 1
        };
        if !matches!(tokens.get(named), Some(Token::Ident(word)) if word == name) {
            return None;
        }
        let value = match tokens.get(named + 1)? {
            Token::Punct('=') => named + 2,
            Token::Punct(':') => assigned_after(tokens, named + 2)? + 1,
            _ => return None,
        };
        Some((at, value..statement_end(tokens, value)))
    })
}

/// The `=` that follows the type written from `at`.
fn assigned_after(tokens: &[Token], mut at: usize) -> Option<usize> {
    let mut depth = 0_usize;
    while let Some(token) = tokens.get(at) {
        match token {
            Token::Punct('(' | '[' | '{') => {
                at = group_end(tokens, at);
                continue;
            }
            Token::Punct('<') => depth += 1,
            Token::Punct('>') if tokens[at - 1] == Token::Punct('-') => {}
            Token::Punct('>') => depth = depth.checked_sub(1)?,
            Token::Punct('=') if depth == 0 => return Some(at),
            Token::Punct(';' | ',' | ')' | ']' | '}') if depth == 0 => return None,
            _ => {}
        }
        at += 1;
    }
    None
}

/// Where the statement that holds the token at `at` ends: its `;`, or the
/// end of the group it is in.
fn statement_end(tokens: &[Token], mut at: usize) -> usize {
    while let Some(token) = tokens.get(at) {
        match token {
            Token::Punct('(' | '[' | '{') => at = group_end(tokens, at).max(at + 1),
            Token::Punct(';' | ')' | ']' | '}') => return at,
            _ => at += 1,
        }
    }
    tokens.len()
}

/// The parts of `within` between the commas that are in no group and in no
/// list of types.
fn arguments(tokens: &[Token], within: Range<usize>) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut start = within.start;
    let mut at = within.start;
    let mut angles = 0_usize;
    while at < within.end {
        match tokens[at] {
            Token::Punct('(' | '[' | '{') => {
                at = group_end(tokens, at).clamp(at + 1, within.end);
                continue;
            }
            Token::Punct('<') if angles > 0 || (at > 0 && tokens[at - 1] == Token::PathSep) => angles += 1,
            Token::Punct('>') if angles > 0 && tokens[at - 1] != Token::Punct('-') => angles -= 1,
            Token::Punct(',') if angles == 0 => {
                parts.push(start..at);
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    if start < within.end {
        parts.push(start..within.end);
    }
    parts
}

/// The index after the list of types that opens at `at`, or `at` where none
/// does.
fn after_types(tokens: &[Token], at: usize) -> usize {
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

/// Every function among `tokens` that has a body.
fn functions(tokens: &[Token]) -> Vec<Function> {
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        let [Token::Ident(keyword), Token::Ident(name), ..] = &tokens[at..] else {
            continue;
        };
        let open = after_types(tokens, at + 2);
        if keyword != "fn" || tokens.get(open) != Some(&Token::Punct('(')) {
            continue;
        }
        let close = group_end(tokens, open);
        let Some(body) = body_after(tokens, close) else {
            continue;
        };
        let mut receiver = false;
        let mut parameters = Vec::new();
        for parameter in parameter_list(tokens, open + 1..close.saturating_sub(1).max(open + 1)) {
            let written = &tokens[parameter];
            let pattern = written
                .iter()
                .position(|token| *token == Token::Punct(':'))
                .map_or(written, |colon| &written[..colon]);
            match pattern {
                [.., Token::Ident(word)] if word == "self" => receiver = true,
                [Token::Ident(name)] => parameters.push(Some(name.clone())),
                [Token::Ident(word), Token::Ident(name)] if word == "mut" => parameters.push(Some(name.clone())),
                _ => parameters.push(None),
            }
        }
        found.push(Function {
            name: name.clone(),
            public: is_public(tokens, at),
            receiver,
            parameters,
            body: body..group_end(tokens, body),
        });
    }
    found
}

/// Whether the `fn` at `at` is declared `pub` with nothing after it.
fn is_public(tokens: &[Token], mut at: usize) -> bool {
    while let Some(before) = at.checked_sub(1) {
        match &tokens[before] {
            Token::Ident(word) if matches!(word.as_str(), "const" | "async" | "unsafe" | "extern") => at = before,
            Token::Text(_) => at = before,
            Token::Ident(word) => return word == "pub",
            _ => return false,
        }
    }
    false
}

/// The `{` of the body that follows a signature from `at`, where one does.
fn body_after(tokens: &[Token], mut at: usize) -> Option<usize> {
    while let Some(token) = tokens.get(at) {
        match token {
            Token::Punct('{') => return Some(at),
            Token::Punct('(' | '[') => at = group_end(tokens, at).max(at + 1),
            Token::Punct(';' | ')' | ']' | '}') => return None,
            _ => at += 1,
        }
    }
    None
}

/// The parts of a function's parameters, `within`, between the commas that
/// are in no group and in no list of types.
fn parameter_list(tokens: &[Token], within: Range<usize>) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut start = within.start;
    let mut at = within.start;
    let mut angles = 0_usize;
    while at < within.end {
        match tokens[at] {
            Token::Punct('(' | '[' | '{') => {
                at = group_end(tokens, at).clamp(at + 1, within.end);
                continue;
            }
            Token::Punct('<') => angles += 1,
            Token::Punct('>') if tokens[at - 1] != Token::Punct('-') => angles = angles.saturating_sub(1),
            Token::Punct(',') if angles == 0 => {
                parts.push(start..at);
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    if start < within.end {
        parts.push(start..within.end);
    }
    parts
}

/// Every constant and static among `tokens` that is written with its type.
fn constants(tokens: &[Token]) -> Vec<Constant> {
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        let [Token::Ident(keyword), rest @ ..] = &tokens[at..] else {
            continue;
        };
        if keyword != "const" && keyword != "static" {
            continue;
        }
        let named = at + 1 + usize::from(spells(rest, &["mut"]));
        let (Some(Token::Ident(name)), Some(Token::Punct(':'))) = (tokens.get(named), tokens.get(named + 1)) else {
            continue;
        };
        if let Some(assigned) = assigned_after(tokens, named + 2) {
            found.push(Constant {
                name: name.clone(),
                value: assigned + 1..statement_end(tokens, assigned + 1),
            });
        }
    }
    found
}

/// Every name the `use` items among `tokens` bring into scope, each with
/// the full path it stands for.
fn imports(tokens: &[Token]) -> Vec<(Vec<String>, String)> {
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        if spells(&tokens[at..], &["use"]) {
            let end = statement_end(tokens, at + 1);
            use_tree_imports(&tokens[at + 1..end], &[], &mut found);
        }
    }
    found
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

    fn named(files: &[(&str, &str)]) -> Vec<(String, String)> {
        program_starts(&sources(files)).named.into_iter().collect()
    }

    fn unnamed(files: &[(&str, &str)]) -> Vec<(String, String)> {
        program_starts(&sources(files)).unnamed.into_iter().collect()
    }

    fn pairs(found: &[(&str, &str)]) -> Vec<(String, String)> {
        found
            .iter()
            .map(|&(path, text)| (path.to_owned(), text.to_owned()))
            .collect()
    }

    #[test]
    fn a_string_given_to_a_start_names_the_program_however_it_is_wrapped() {
        let file = (
            "apps/files/src/launcher.rs",
            concat!(
                "fn open() { Command::new(\"xdg-open\").spawn(); }\n",
                "fn term() { std::process::Command::new( \"foot\" ).arg(\"-D\").spawn(); }\n",
                "fn path() { Command::new(Path::new(\"/opt/tool/run\")).spawn(); }\n",
                "fn owned() { Command::new(&std::path::PathBuf::from(\"gio\")).spawn(); }\n",
                "fn text() { Command::new(String::from(\"ip\").as_str()).spawn(); }\n",
                "fn turned() { Command::new((\"df\").to_owned()).spawn(); }\n",
                "// Command::new(\"in-a-comment\")\n",
                "const NOTE: &str = \"Command::new(\\\"in-text\\\")\";\n",
                "fn other() { AvailableCommand::new(\"not-a-start\"); Command::other(\"nor-this\"); }\n",
                "#[cfg(test)]\nmod tests { fn t() { Command::new(\"sleep\").spawn(); } }\n",
                "#[cfg(any(test, feature = \"test-support\"))]\nfn stub() { Command::new(\"cat\").spawn(); }\n",
            ),
        );
        assert_eq!(
            named(&[file]),
            pairs(&[
                ("apps/files/src/launcher.rs", "/opt/tool/run"),
                ("apps/files/src/launcher.rs", "df"),
                ("apps/files/src/launcher.rs", "foot"),
                ("apps/files/src/launcher.rs", "gio"),
                ("apps/files/src/launcher.rs", "ip"),
                ("apps/files/src/launcher.rs", "xdg-open"),
            ])
        );
        assert_eq!(unnamed(&[file]), []);
    }

    #[test]
    fn a_file_of_tests_starts_nothing_that_counts() {
        let files = [
            (
                "apps/files/src/main.rs",
                "mod launcher;\n#[cfg(test)]\nmod checks;\n#[cfg(feature = \"test-support\")]\nmod hooks;\n",
            ),
            (
                "apps/files/src/launcher.rs",
                "fn open() { Command::new(\"xdg-open\"); }\n",
            ),
            ("apps/files/src/checks.rs", "fn t() { Command::new(\"sleep\"); }\n"),
            (
                "apps/files/src/hooks.rs",
                "pub fn stub() { Command::new(\"/bin/cat\"); }\n",
            ),
        ];
        assert_eq!(named(&files), pairs(&[("apps/files/src/launcher.rs", "xdg-open")]));
    }

    #[test]
    fn a_constant_given_to_a_start_names_the_program_where_the_constant_is_written() {
        let files = [
            (
                "libs/crowbar-actions/src/wpctl/mod.rs",
                "pub const PROGRAM: &str = \"wpctl\";\npub const PROGRAM_PATH: &str = \"/opt/audio/wpctl\";\n",
            ),
            (
                "libs/crowbar-actions/src/software/mod.rs",
                "mod xbps;\npub use xbps::XBPS_QUERY_NAME;\n",
            ),
            (
                "libs/crowbar-actions/src/software/xbps.rs",
                "pub const XBPS_QUERY_NAME: &str = \"xbps-query\";\npub const PROGRAM: &str = \"xbps-install\";\n",
            ),
            (
                "apps/studio-settings/src/sound.rs",
                concat!(
                    "use crowbar_actions::wpctl;\n",
                    "const MONITOR: &str = \"pw-mon\";\n",
                    "static METER: &str = \"pw-top\";\n",
                    "fn volume() -> Command { Command::new(wpctl::PROGRAM) }\n",
                    "fn watch() -> Command { Command::new(MONITOR) }\n",
                    "fn meter() -> Command { Command::new(METER) }\n",
                ),
            ),
            (
                "base/launcher/src/quick_controls.rs",
                concat!(
                    "use crowbar_actions::wpctl::{self as audio};\n",
                    "const WPCTL: &str = audio::PROGRAM_PATH;\n",
                    "fn volume() -> Command { Command::new(WPCTL) }\n",
                ),
            ),
            (
                "libs/crowbar-vendor-apps/src/void.rs",
                concat!(
                    "use crowbar_actions::software::XBPS_QUERY_NAME;\n",
                    "fn carried() -> Command { Command::new(XBPS_QUERY_NAME) }\n",
                    "fn other() -> Command { Command::new(outside::NOWHERE) }\n",
                ),
            ),
            (
                "base/helpers/src/keyring.rs",
                concat!(
                    "struct Daemon;\n",
                    "impl Daemon {\n",
                    "    const PROGRAM: &str = \"keyring-daemon\";\n",
                    "    fn start() -> Command { Command::new(Self::PROGRAM) }\n",
                    "}\n",
                ),
            ),
        ];
        assert_eq!(
            named(&files),
            pairs(&[
                ("apps/studio-settings/src/sound.rs", "pw-mon"),
                ("apps/studio-settings/src/sound.rs", "pw-top"),
                ("base/helpers/src/keyring.rs", "keyring-daemon"),
                ("libs/crowbar-actions/src/software/xbps.rs", "xbps-query"),
                ("libs/crowbar-actions/src/wpctl/mod.rs", "/opt/audio/wpctl"),
                ("libs/crowbar-actions/src/wpctl/mod.rs", "wpctl"),
            ])
        );
        assert_eq!(
            unnamed(&files),
            pairs(&[("libs/crowbar-vendor-apps/src/void.rs", "other")])
        );
    }

    #[test]
    fn a_function_that_starts_what_it_is_given_makes_each_call_of_it_a_start() {
        let files = [
            (
                "base/person/src/app_environment.rs",
                "pub fn app_command(program: &str, person: &Account, locale: &str) -> Command {\n    let mut command = Command::new(program);\n    command\n}\n",
            ),
            (
                "base/launcher/src/app.rs",
                concat!(
                    "pub(super) use crowbar_person::app_environment::app_command;\n",
                    "pub(super) fn person_tool(program: &str, person: &Account) -> Command { Command::new(program) }\n",
                    "pub(super) fn gio(person: &Account) -> Command { app_command(\"/opt/glib/gio\", person, \"C\") }\n",
                    "pub(super) fn as_app(command: &[String], person: &Account) -> Command {\n",
                    "    let Some((program, args)) = command.split_first() else { panic!() };\n",
                    "    app_command(program, person, \"C\")\n",
                    "}\n",
                ),
            ),
            (
                "base/launcher/src/quick_controls.rs",
                concat!(
                    "use super::app::person_tool;\n",
                    "fn wifi(person: &Account) { person_tool(\"dbus-send\", person).status(); }\n",
                    "fn sound(person: &Account) { super::app::person_tool(\"pactl\", person).status(); }\n",
                    "fn named(person_tool: &str) {}\n",
                ),
            ),
            (
                "base/launcher/src/main.rs",
                "fn open(person: &Account) { app::app_command(\"gdbus\", person, \"C\"); }\n",
            ),
            (
                "base/helpers/src/snapshots.rs",
                concat!(
                    "fn command(program: &str, args: &[&str]) -> Result<String> { run(Command::new(program).args(args)) }\n",
                    "fn list() { command(\"/opt/btrfs-progs/btrfs\", &[\"subvolume\", \"list\"]); }\n",
                    "fn by_setting(tool: &Path) { command(tool.to_str().unwrap(), &[]); }\n",
                ),
            ),
            (
                "base/helpers/src/storage.rs",
                "fn command(name: &str) -> String { name.to_owned() }\nfn label() { command(\"not-a-program\"); }\n",
            ),
            (
                "base/helpers/src/mounts.rs",
                "fn find() { command(\"findmnt\", &[]); }\nfn unrelated(app: &App) { app.app_command(\"nor-this\"); }\n",
            ),
            (
                "apps/monitor/src/system.rs",
                "fn gpu() { app_command(\"no-import-no-path\", 1, 2); person_tool(\"another-crate\", 1); }\n",
            ),
        ];
        assert_eq!(
            named(&files),
            pairs(&[
                ("base/helpers/src/mounts.rs", "findmnt"),
                ("base/helpers/src/snapshots.rs", "/opt/btrfs-progs/btrfs"),
                ("base/launcher/src/app.rs", "/opt/glib/gio"),
                ("base/launcher/src/main.rs", "gdbus"),
                ("base/launcher/src/quick_controls.rs", "dbus-send"),
                ("base/launcher/src/quick_controls.rs", "pactl"),
            ])
        );
        assert_eq!(
            unnamed(&files),
            pairs(&[
                ("base/helpers/src/snapshots.rs", "by_setting"),
                ("base/launcher/src/app.rs", "as_app"),
            ])
        );
    }

    #[test]
    fn a_method_that_starts_what_it_is_given_is_called_on_a_value() {
        let files = [(
            "lever/src/sys/spawn.rs",
            concat!(
                "struct Runner;\n",
                "impl Runner {\n",
                "    fn run(&self, program: &str, args: &[&str]) { Command::new(program).args(args).spawn(); }\n",
                "    fn chained(&self, quiet: bool, tool: &str) { self.run(tool, &[]); }\n",
                "}\n",
                "fn all(runner: &Runner) {\n",
                "    runner.run(\"crowbar\", &[\"apps\"]);\n",
                "    runner.chained(true, \"opencode\");\n",
                "    Runner::chained(runner, false, \"by-its-path\");\n",
                "    run(\"a-free-function-of-that-name\", &[]);\n",
                "}\n",
            ),
        )];
        assert_eq!(
            named(&files),
            pairs(&[
                ("lever/src/sys/spawn.rs", "by-its-path"),
                ("lever/src/sys/spawn.rs", "crowbar"),
                ("lever/src/sys/spawn.rs", "opencode"),
            ])
        );
        assert_eq!(unnamed(&files), []);
    }

    #[test]
    fn a_let_names_the_program_with_each_branch_of_an_if_read_on_its_own() {
        let files = [(
            "lever/client/src/onboarding.rs",
            concat!(
                "fn sign_in(inst: &Instance) -> Command {\n",
                "    let program = if inst.program.trim().is_empty() {\n",
                "        PathBuf::from(\"opencode\")\n",
                "    } else if inst.wrapped {\n",
                "        log(inst);\n",
                "        PathBuf::from(\"wrapper\")\n",
                "    } else {\n",
                "        expand_tilde(&inst.program)\n",
                "    };\n",
                "    Command::new(&program)\n",
                "}\n",
                "fn plain() -> Command {\n",
                "    let tool: &str = \"claude\";\n",
                "    let mut again = tool;\n",
                "    Command::new(again)\n",
                "}\n",
                "fn shadowed(program: &str) -> Command {\n",
                "    let program = \"shadow\";\n",
                "    Command::new(program)\n",
                "}\n",
                "fn later() -> Command {\n",
                "    let command = Command::new(tool);\n",
                "    let tool = \"bound-after-the-start\";\n",
                "    command\n",
                "}\n",
                "fn matched(kind: Kind) -> Command {\n",
                "    let tool = match kind { Kind::A => \"a-match-is-not-read\", Kind::B => \"b\" };\n",
                "    Command::new(tool)\n",
                "}\n",
                "fn own() -> Command { Command::new(std::env::current_exe()?) }\n",
            ),
        )];
        assert_eq!(
            named(&files),
            pairs(&[
                ("lever/client/src/onboarding.rs", "claude"),
                ("lever/client/src/onboarding.rs", "opencode"),
                ("lever/client/src/onboarding.rs", "shadow"),
                ("lever/client/src/onboarding.rs", "wrapper"),
            ])
        );
        assert_eq!(
            unnamed(&files),
            pairs(&[
                ("lever/client/src/onboarding.rs", "later"),
                ("lever/client/src/onboarding.rs", "matched"),
                ("lever/client/src/onboarding.rs", "sign_in"),
            ])
        );
    }

    #[test]
    fn the_whole_path_of_a_file_in_a_program_folder_names_a_program_wherever_it_is_written() {
        for path in [
            "/bin/sh",
            "/sbin/ip",
            "/usr/bin/xbps-query",
            "/usr/sbin/sv",
            "/usr/local/bin/crowbar",
            "/usr/local/sbin/tool",
            "/usr/libexec/at-spi-bus-launcher",
            "/usr/bin/g++",
            "/usr/bin/python3.13",
        ] {
            assert!(is_program_path(path), "{path}");
            assert_eq!(program_of(path), path.rsplit('/').next().unwrap());
        }
        for other in [
            "/usr/bin",
            "/usr/bin/",
            "/usr/bin:/usr/sbin",
            "/usr/bin/env sh",
            "/usr/bin/{name}",
            "/usr/share/crowbaros/recipes",
            "/usr/bin/a/b",
            "usr/bin/sv",
            "{root}/usr/bin/sv",
            "/home/alex/bin/tool",
            "",
        ] {
            assert!(!is_program_path(other), "{other}");
        }
        assert_eq!(program_of("pw-mon"), "pw-mon");

        let files = [(
            "base/helpers/src/root_helper/acts.rs",
            concat!(
                "const DAEMON: &str = \"/usr/bin/gnome-keyring-daemon\";\n",
                "fn spec(act: &Act) -> (&'static str, Vec<String>) {\n",
                "    match act { Act::Restart => (\"/usr/bin/reboot\", Vec::new()), Act::Service => (\"/usr/bin/sv\", args()) }\n",
                "}\n",
                "fn run(act: &Act, as_person: &dyn Fn(&str) -> Command) {\n",
                "    let (program, args) = spec(act);\n",
                "    Command::new(program).args(args).status();\n",
                "    as_person(DAEMON).status();\n",
                "}\n",
                "const PATH: &str = \"/usr/bin:/usr/sbin\";\n",
                "#[cfg(test)]\nmod tests { const SHELL: &str = \"/bin/bash\"; }\n",
            ),
        )];
        assert_eq!(
            named(&files),
            pairs(&[
                ("base/helpers/src/root_helper/acts.rs", "/usr/bin/gnome-keyring-daemon"),
                ("base/helpers/src/root_helper/acts.rs", "/usr/bin/reboot"),
                ("base/helpers/src/root_helper/acts.rs", "/usr/bin/sv"),
            ])
        );
        assert_eq!(
            unnamed(&files),
            pairs(&[("base/helpers/src/root_helper/acts.rs", "run")])
        );
    }
}
