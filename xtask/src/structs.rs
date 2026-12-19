// SPDX-License-Identifier: MIT
//! Types that the modules of one directory extend with `impl` blocks: the
//! calls of the methods those blocks define, which no path shows, and how
//! many modules reach into each field of a struct built that way.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use crate::{
    Ratchet,
    field_users::FIELD_USERS,
    modules::{ModuleGraph, cycle_text, module_cycles, use_tree_imports},
    source::{Token, group_end, module_folder, read_code, read_rust_sources, spells},
    struct_knots::SHARED_STRUCT_KNOTS,
};

/// Each directory and struct whose fields [`FIELD_USERS`] counts the users
/// of: a struct with many fields that the modules directly inside the
/// directory extend. A struct with `impl` blocks in [`WIDELY_EXTENDED`] or
/// more of the modules directly inside one directory must be here at that
/// directory, whether or not a directory above it is here too: the rows at
/// a directory name the modules directly inside it, so a listing above
/// tells one folder from the next and nothing of the files inside either.
const FIELD_REACH: &[(&str, &str)] = &[
    ("apps/lever-settings/src/state", "LeverSettingsState"),
    ("apps/shell/src/agent/controller", "AgentController"),
    ("apps/shell/src/agent/controller/shares", "Shares"),
    ("apps/shell/src/agent/state", "AgentState"),
    ("apps/shell/src/drawer", "AgentSurface"),
    ("apps/shell/src/drawer/render", "AgentSurface"),
    ("compositor/src", "State"),
    ("compositor/src/agent_input", "State"),
    ("compositor/src/ask", "State"),
    ("compositor/src/capture", "State"),
    ("compositor/src/dispatch", "State"),
    ("compositor/src/state", "State"),
    ("compositor/src/surface", "State"),
    ("lever/src/acp", "AcpHarness"),
    ("lever/src/service", "Service"),
    ("lever/src/service/instances", "Service"),
    ("lever/src/store", "Store"),
];

/// The row ceiling in [`FIELD_USERS`] for each large shared struct tracked
/// by a stated count: more rows than the ceiling fails, and fewer rows fails
/// too until the ceiling is lowered to the new count, so the number here is
/// always the true one.
const FIELD_REACH_CEILINGS: &[(&str, &str, usize)] =
    &[("compositor/src", "State", 213), ("lever/src/service", "Service", 109)];

/// How many of the modules directly inside one directory hold `impl` blocks
/// of a struct before [`FIELD_REACH`] must name it.
const WIDELY_EXTENDED: usize = 4;

const KNOTS_FILE: &str = "xtask/src/struct_knots.rs";
const FIELDS_FILE: &str = "xtask/src/field_users.rs";

/// A directory, a struct, one of its fields, and a module directly inside
/// the directory.
type FieldRows = BTreeSet<(String, String, String, String)>;

/// Source files, each as its path from the repository root and its text.
type Sources = Vec<(String, String)>;

/// A directory, a type, and a module directly inside the directory.
type KnotRows = BTreeSet<(String, String, String)>;

pub(crate) fn check_shared_structs(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    match crate_sources(repo_root, member_manifests) {
        Ok(crates) => {
            let crates = read_crates(&crates);
            let shared: Vec<SharedType> = crates.iter().flat_map(shared_among).collect();
            errors.extend(struct_knot_errors(&shared, SHARED_STRUCT_KNOTS));
            errors.extend(unlisted_reach_errors(&crates, FIELD_REACH));
            let (users, missing) = field_users(&crates, FIELD_REACH);
            errors.extend(missing);
            errors.extend(field_reach_errors(&users, FIELD_USERS));
            errors.extend(field_ceiling_errors(FIELD_USERS, FIELD_REACH_CEILINGS));
        }
        Err(err) => errors.push(err),
    }
}

/// One line for each type the modules of a directory share: where it is, how
/// many modules hold `impl` blocks of it, and how many modules are on a
/// cycle of calls of its methods.
pub(crate) fn shared_type_lines(repo_root: &Path, member_manifests: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for (src_dir, files) in crate_sources(repo_root, member_manifests)? {
        for found in shared_types(&src_dir, &files) {
            let on_a_cycle: BTreeSet<String> = module_cycles(&struct_call_graph(&found.modules))
                .into_iter()
                .flatten()
                .collect();
            lines.push(format!(
                "{} {}: {} modules, {} on a cycle",
                found.dir,
                found.type_name,
                found.extended_by(),
                on_a_cycle.len()
            ));
        }
    }
    lines.sort();
    Ok(lines)
}

/// The path of the file that holds `ratchet` and the source it would have:
/// with every row the code gives now, or, pruned, with the rows it has that
/// the code still gives.
pub(crate) fn ratchet_source(
    repo_root: &Path,
    member_manifests: &[PathBuf],
    ratchet: Ratchet,
    pruned: bool,
) -> Result<(&'static str, String), String> {
    match ratchet {
        Ratchet::StructKnots => {
            let mut rows = KnotRows::new();
            for (src_dir, files) in crate_sources(repo_root, member_manifests)? {
                rows.extend(knot_rows(&shared_types(&src_dir, &files)));
            }
            if pruned {
                rows.retain(|(dir, type_name, module)| {
                    SHARED_STRUCT_KNOTS.contains(&(dir.as_str(), type_name.as_str(), module.as_str()))
                });
            }
            Ok((KNOTS_FILE, knots_source(&rows)))
        }
        Ratchet::FieldUsers => {
            let crates = read_crates(&crate_sources(repo_root, member_manifests)?);
            let (mut rows, _) = field_users(&crates, FIELD_REACH);
            if pruned {
                rows.retain(|(dir, type_name, field, module)| {
                    FIELD_USERS.contains(&(dir.as_str(), type_name.as_str(), field.as_str(), module.as_str()))
                });
            }
            Ok((FIELDS_FILE, fields_source(&rows)))
        }
    }
}

fn knots_source(rows: &KnotRows) -> String {
    let mut source = concat!(
        "// SPDX-License-Identifier: MIT\n",
        "//! The modules on a cycle of calls of the methods of a type they share.\n",
        "//! `cargo run -p xtask -- knots` prints this file from the code.\n",
        "\n",
        "/// A module directory of a workspace crate, a type with `impl` blocks in two\n",
        "/// or more of the modules directly inside it, and one of those modules that\n",
        "/// is on a cycle of calls with another: each calls, outside tests, a method\n",
        "/// the next defines in an `impl` block of the type. A call is spelled\n",
        "/// `value.method(…)`, `Self::method(…)`, or `Type::method(…)`, where the\n",
        "/// value is `self` in an `impl` block of the type, or a parameter or a\n",
        "/// `let` written with the type. A module not here may not join such a\n",
        "/// cycle, and one that has left every cycle must leave, which\n",
        "/// `cargo run -p xtask -- knots --prune` does. The directory's own file is\n",
        "/// a module of its own, named as the file is: `mod`, `lib`, `main`, or, for\n",
        "/// a file beside its directory, the name the two share.\n",
        "#[rustfmt::skip]\n",
        "pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = ",
    )
    .to_owned();
    if rows.is_empty() {
        source.push_str("&[];\n");
        return source;
    }
    source.push_str("&[\n");
    for (dir, type_name, module) in rows {
        let _ = writeln!(source, "    (\"{dir}\", \"{type_name}\", \"{module}\"),");
    }
    source.push_str("];\n");
    source
}

fn fields_source(rows: &FieldRows) -> String {
    let mut source = concat!(
        "// SPDX-License-Identifier: MIT\n",
        "//! The modules that reach into each field of a struct they share.\n",
        "//! `cargo run -p xtask -- fields` prints this file from the code.\n",
        "\n",
        "/// A directory and a struct `FIELD_REACH` names, a field of the struct, and\n",
        "/// a module directly inside the directory that names the field outside\n",
        "/// tests: as `self.<field>` in an `impl` block of the struct, or as\n",
        "/// `<name>.<field>` where the name is a parameter or a `let` written with\n",
        "/// the struct's type. A module not here for a field may not start naming\n",
        "/// it, and one that no longer names it must leave, which\n",
        "/// `cargo run -p xtask -- fields --prune` does. The directory's own file\n",
        "/// is a module of its own, named as the file is: `mod`, `lib`, `main`, or,\n",
        "/// for a file beside its directory, the name the two share.\n",
        "#[rustfmt::skip]\n",
        "pub(crate) const FIELD_USERS: &[(&str, &str, &str, &str)] = ",
    )
    .to_owned();
    if rows.is_empty() {
        source.push_str("&[];\n");
        return source;
    }
    source.push_str("&[\n");
    for (dir, type_name, field, module) in rows {
        let _ = writeln!(source, "    (\"{dir}\", \"{type_name}\", \"{field}\", \"{module}\"),");
    }
    source.push_str("];\n");
    source
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The `src` directory of each workspace crate with the sources under it,
/// every path from the repository root.
fn crate_sources(repo_root: &Path, member_manifests: &[PathBuf]) -> Result<Vec<(String, Sources)>, String> {
    let mut crates = Vec::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path
            .parent()
            .map(|dir| dir.join("src"))
            .filter(|src| src.is_dir())
        else {
            continue;
        };
        let mut files = Vec::new();
        read_rust_sources(repo_root, &src, &mut files)?;
        crates.push((
            slashed(src.strip_prefix(repo_root).unwrap_or(&src)),
            files
                .into_iter()
                .map(|(path, source)| (slashed(&path), source))
                .collect(),
        ));
    }
    Ok(crates)
}

/// The module directly inside `dir` that the file at `path`, somewhere under
/// `dir`, is part of. The directory's own file (`mod.rs`, or `lib.rs` or
/// `main.rs` where the directory is a crate's sources) is a module of its
/// own, named as its file is.
fn module_inside<'a>(dir: &str, path: &'a str) -> Option<&'a str> {
    let inside = path.strip_prefix(dir)?.strip_prefix('/')?;
    match inside.split_once('/') {
        Some((module, _)) => Some(module),
        None => inside.strip_suffix(".rs"),
    }
}

/// `dir` and every directory between it and the file at `path`.
fn directories_above<'a>(dir: &'a str, path: &'a str) -> Vec<&'a str> {
    let Some(inside) = path.strip_prefix(dir).and_then(|inside| inside.strip_prefix('/')) else {
        return Vec::new();
    };
    std::iter::once(dir)
        .chain(
            inside
                .match_indices('/')
                .map(|(index, _)| &path[..dir.len() + 1 + index]),
        )
        .collect()
}

/// The directory the file at `path` is the own file of from beside it: the
/// one named as the file is, where `files` has a file inside it. The file
/// is a module of that directory too, named as the file is.
fn directory_beside<'a>(path: &'a str, files: &[(String, String)]) -> Option<(&'a str, &'a str)> {
    let dir = path.strip_suffix(".rs")?;
    let module = dir.rsplit('/').next()?;
    files
        .iter()
        .any(|(other, _)| other.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')))
        .then_some((dir, module))
}

/// Each directory from `src_dir` down that the file at `path` is part of a
/// module directly inside, with the name of that module.
fn modules_of<'a>(src_dir: &'a str, path: &'a str, files: &[(String, String)]) -> Vec<(&'a str, &'a str)> {
    directories_above(src_dir, path)
        .into_iter()
        .filter_map(|dir| Some((dir, module_inside(dir, path)?)))
        .chain(directory_beside(path, files))
        .collect()
}

/// What the code of one module holds of one type, outside tests.
#[derive(Debug, Default, Clone)]
struct ModuleUse {
    /// Whether the module holds an `impl` block of the type.
    extends: bool,
    defines: BTreeSet<String>,
    calls: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl ModuleUse {
    fn take(&mut self, other: &Self) {
        self.extends |= other.extends;
        self.defines.extend(other.defines.iter().cloned());
        self.calls.extend(other.calls.iter().cloned());
        self.names.extend(other.names.iter().cloned());
    }
}

/// Whether the `impl` at `index` opens an item, and is not a type written
/// `impl Trait`.
fn opens_an_item(tokens: &[Token], index: usize) -> bool {
    match index.checked_sub(1).and_then(|before| tokens.get(before)) {
        None | Some(Token::Punct('{' | '}' | ';' | ']')) => true,
        Some(Token::Ident(word)) => word == "unsafe" || word == "default",
        Some(_) => false,
    }
}

/// The name of the type an `impl` block is of, from the tokens between
/// `impl` and the block: the type after `for` where the block is of a
/// trait, without its path and its generics. A block of a tuple, a slice,
/// or one of its own generic parameters is of no type with a name.
fn implemented_type(header: &[Token]) -> Option<&str> {
    let mut depth = 0_usize;
    let mut parameters = BTreeSet::new();
    let mut in_parameters = header.first() == Some(&Token::Punct('<'));
    let mut named = None;
    for (index, token) in header.iter().enumerate() {
        match token {
            Token::Punct('<' | '(' | '[') => depth += 1,
            Token::Punct('>') if index > 0 && header[index - 1] == Token::Punct('-') => {}
            Token::Punct('>' | ')' | ']') => {
                depth = depth.saturating_sub(1);
                in_parameters &= depth > 0;
            }
            Token::Ident(word)
                if in_parameters && depth == 1 && matches!(header[index - 1], Token::Punct('<' | ',')) =>
            {
                parameters.insert(word.as_str());
            }
            Token::Ident(word) if depth == 0 && word == "where" => break,
            Token::Ident(word) if depth == 0 && word == "for" => named = None,
            Token::Ident(word) if depth == 0 => named = Some(word.as_str()),
            _ => {}
        }
    }
    named.filter(|name| !parameters.contains(name))
}

/// For each token that opens a group, the index after the token that closes
/// it.
fn group_ends(tokens: &[Token]) -> Vec<usize> {
    let mut ends = vec![tokens.len(); tokens.len()];
    let mut open = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('(' | '[' | '{') => open.push(index),
            Token::Punct(')' | ']' | '}') => {
                if let Some(opened) = open.pop() {
                    ends[opened] = index + 1;
                }
            }
            _ => {}
        }
    }
    ends
}

/// The index after the generics that open at `at`, or `at` where none do.
fn after_generics(tokens: &[Token], ends: &[usize], at: usize) -> usize {
    if tokens.get(at) != Some(&Token::Punct('<')) {
        return at;
    }
    let mut depth = 0_usize;
    let mut index = at;
    while let Some(token) = tokens.get(index) {
        match token {
            Token::Punct('<') => depth += 1,
            Token::Punct('>') if tokens[index - 1] == Token::Punct('-') => {}
            Token::Punct('>') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            Token::Punct('(' | '[' | '{') => {
                index = ends[index];
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    tokens.len()
}

/// The parts of `tokens` between the commas that are in no group and no
/// generics.
fn comma_separated(tokens: &[Token]) -> Vec<&[Token]> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('(' | '[' | '{' | '<') => depth += 1,
            Token::Punct('>') if index > 0 && tokens[index - 1] == Token::Punct('-') => {}
            Token::Punct(')' | ']' | '}' | '>') => depth = depth.saturating_sub(1),
            Token::Punct(',') if depth == 0 => {
                parts.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}

/// Whether the `|` at `index` opens a closure's parameters, and is not an
/// operator between two values or two patterns.
fn opens_a_closure(tokens: &[Token], index: usize) -> bool {
    match index.checked_sub(1).and_then(|before| tokens.get(before)) {
        None | Some(Token::Punct('(' | ',' | '=' | '{' | ';' | '[' | ':')) => true,
        Some(Token::Punct('>')) => index >= 2 && tokens[index - 2] == Token::Punct('='),
        Some(Token::Ident(word)) => {
            matches!(
                word.as_str(),
                "move" | "return" | "break" | "in" | "else" | "static" | "async"
            )
        }
        Some(_) => false,
    }
}

/// Whether what follows a name makes it a call: its arguments, or the types
/// it is called with.
fn is_called(after: &[Token]) -> bool {
    matches!(after, [Token::Punct('('), ..] | [Token::PathSep, Token::Punct('<'), ..])
}

/// The name a `let` gives another name to: what is written after its `=` is
/// that name alone, borrowed or borrowed again or not.
fn aliased(mut value: &[Token]) -> Option<&str> {
    if let [Token::Punct('&'), rest @ ..] = value {
        value = rest;
        if let [Token::Ident(word), rest @ ..] = value
            && word == "mut"
        {
            value = rest;
        }
    }
    while let [Token::Punct('*'), rest @ ..] = value {
        value = rest;
    }
    match value {
        [Token::Ident(name)] => Some(name),
        _ => None,
    }
}

/// A type as a file names it: its name and the file that declares it.
type Named<'a> = (&'a str, &'a str);

/// A name the code that follows may write, to `end`, and the type its value
/// is of where that is a type the crate declares and the name was bound to
/// it in so many words.
struct Bound<'a> {
    name: &'a str,
    of: Option<Named<'a>>,
    end: usize,
}

/// The type the name bound last as `name` is of.
fn bound_type<'a>(bound: &[Bound<'a>], name: &str) -> Option<Named<'a>> {
    bound.iter().rev().find(|entry| entry.name == name)?.of
}

/// One file's code outside tests, read for what it holds of each type its
/// crate declares.
struct FileReader<'a> {
    path: &'a str,
    here: Vec<String>,
    tokens: &'a [Token],
    ends: Vec<usize>,
    imports: Vec<(Vec<String>, String)>,
    declarations: &'a BTreeMap<&'a str, Vec<Declaration<'a>>>,
}

impl<'a> FileReader<'a> {
    fn new(
        src_dir: &str,
        path: &'a str,
        tokens: &'a [Token],
        declarations: &'a BTreeMap<&'a str, Vec<Declaration<'a>>>,
    ) -> Self {
        Self {
            path,
            here: module_path(src_dir, path),
            tokens,
            ends: group_ends(tokens),
            imports: file_imports(tokens),
            declarations,
        }
    }

    /// The type the file means by `name`, written after the path
    /// `qualifier`: a type of that name the file declares, or the one
    /// [`declaring_file`] or the path leads to. A type from another crate,
    /// or one no file can be found for, is none.
    fn named(&self, qualifier: &[&str], name: &str) -> Option<Named<'a>> {
        let (&type_name, declared) = self.declarations.get_key_value(name)?;
        let declared_in = if qualifier.is_empty() {
            declared
                .iter()
                .find(|(_, path)| *path == self.path)
                .map(|&(_, path)| path)
                .or_else(|| declaring_file(&self.here, &self.imports, type_name, declared))
        } else {
            file_at_path(&self.here, &self.imports, qualifier, declared)
        }?;
        Some((type_name, declared_in))
    }

    /// The path written before the name at `at`, without that name.
    fn qualifier(&self, at: usize) -> Vec<&'a str> {
        let mut path = Vec::new();
        let mut index = at;
        while index >= 2
            && self.tokens[index - 1] == Token::PathSep
            && let Token::Ident(word) = &self.tokens[index - 2]
        {
            path.push(word.as_str());
            index -= 2;
        }
        path.reverse();
        path
    }

    /// The type a parameter or a `let` is written with, where that is a
    /// type the crate declares: `Type`, `&Type`, or `&mut Type`, with or
    /// without a path, a lifetime, and generics. `Self` is `self_type`.
    fn written_type(&self, written: &[Token], self_type: Option<Named<'a>>) -> Option<Named<'a>> {
        let mut rest = written;
        while let [Token::Punct('&'), after @ ..] = rest {
            rest = after;
            if let [Token::Ident(lifetime), Token::Ident(_), ..] = rest
                && !matches!(lifetime.as_str(), "mut" | "dyn" | "impl")
            {
                rest = &rest[1..];
            }
            if let [Token::Ident(word), after @ ..] = rest
                && word == "mut"
            {
                rest = after;
            }
        }
        let mut path = Vec::new();
        let mut index = 0;
        loop {
            let Some(Token::Ident(word)) = rest.get(index) else {
                return None;
            };
            path.push(word.as_str());
            index += 1;
            if rest.get(index) != Some(&Token::PathSep) {
                break;
            }
            index += 1;
        }
        let (name, qualifier) = path.split_last()?;
        if *name == "Self" && qualifier.is_empty() {
            return self_type;
        }
        self.named(qualifier, name)
    }

    /// The index of the first token from `index` that is one of `stops`, or
    /// that closes a group `index` is inside, with every group and every
    /// list of types a call is given stepped over.
    fn until(&self, mut index: usize, stops: &[char]) -> usize {
        while let Some(token) = self.tokens.get(index) {
            match token {
                Token::Punct('(' | '[' | '{') => index = self.ends[index],
                Token::Punct(')' | ']' | '}') => return index,
                Token::Punct(stop) if stops.contains(stop) => return index,
                Token::PathSep if self.tokens.get(index + 1) == Some(&Token::Punct('<')) => {
                    index = after_generics(self.tokens, &self.ends, index + 1);
                }
                _ => index += 1,
            }
        }
        self.tokens.len()
    }

    /// The `{` of the block that follows a signature from `index`, where a
    /// block does.
    fn block_after(&self, mut index: usize) -> Option<usize> {
        while let Some(token) = self.tokens.get(index) {
            match token {
                Token::Punct('{') => return Some(index),
                Token::Punct('(' | '[') => index = self.ends[index],
                Token::Punct(';' | ')' | ']' | '}') => return None,
                _ => index += 1,
            }
        }
        None
    }

    /// The parameters and the `{` of the body of the function whose name
    /// ends before `at`. One declared with no body has none.
    fn signature(&self, at: usize) -> Option<(&'a [Token], usize)> {
        let open = after_generics(self.tokens, &self.ends, at);
        if self.tokens.get(open) != Some(&Token::Punct('(')) {
            return None;
        }
        let close = self.ends[open];
        let body = self.block_after(close)?;
        Some((&self.tokens[open + 1..close.saturating_sub(1).max(open + 1)], body))
    }

    /// The `|` that closes the closure parameters that start at `from`.
    fn closing_pipe(&self, from: usize) -> Option<usize> {
        let close = self.until(from, &['|', ';', '=']);
        (self.tokens.get(close) == Some(&Token::Punct('|'))).then_some(close)
    }

    /// The index the body of the closure whose parameters end before `at`
    /// ends at: after the block of one written with what it returns, and
    /// for any other at what ends the expression it is.
    fn closure_end(&self, at: usize) -> usize {
        let tokens = self.tokens;
        if tokens.get(at..).is_some_and(|rest| spells(rest, &["-", ">"])) {
            return self.block_after(at + 2).map_or(tokens.len(), |body| self.ends[body]);
        }
        self.until(at, &[',', ';'])
    }

    /// The names the parameters of a function or a closure bind, to `end`.
    /// A parameter that is one name is of the type it is written with; a
    /// name inside a pattern is of none. `self` is never bound to none,
    /// since a receiver written any way still reaches the type's fields.
    fn parameters(&self, tokens: &'a [Token], self_type: Option<Named<'a>>, end: usize) -> Vec<Bound<'a>> {
        let mut bound = Vec::new();
        for parameter in comma_separated(tokens) {
            let colon = parameter
                .iter()
                .position(|token| *token == Token::Punct(':'))
                .unwrap_or(parameter.len());
            let pattern = &parameter[..colon];
            let written = parameter.get(colon + 1..).unwrap_or_default();
            let one_name = pattern.iter().all(|token| matches!(token, Token::Ident(_)));
            let of = self.written_type(written, self_type).filter(|_| one_name);
            for token in pattern {
                if let Token::Ident(name) = token
                    && name != "mut"
                    && name != "ref"
                    && (of.is_some() || name != "self")
                {
                    bound.push(Bound { name, of, end });
                }
            }
        }
        bound
    }

    /// What the file holds of each type: the `impl` blocks of it, the
    /// methods they define, and every method called and field named on a
    /// value of it. A value of a type is `self` in an `impl` block of the
    /// type; a parameter of a function, a method, or a closure, or a `let`,
    /// written with the type; and a `let` that gives such a name another
    /// name. It is that from where it is bound to where its function, its
    /// closure, or its block ends, or until a `let` binds the name again. A
    /// call is spelled `value.method(…)`, `Self::method(…)`, or
    /// `Type::method(…)`, with or without the types it is called with.
    fn read(&self) -> BTreeMap<Named<'a>, ModuleUse> {
        let tokens = self.tokens;
        let mut found: BTreeMap<Named<'a>, ModuleUse> = BTreeMap::new();
        let mut bound: Vec<Bound<'a>> = Vec::new();
        let mut later: Vec<(usize, Bound<'a>)> = Vec::new();
        let mut impls: Vec<(Option<Named<'a>>, usize, usize)> = Vec::new();
        let mut blocks: Vec<usize> = Vec::new();
        let mut i = 0;
        while let Some(token) = tokens.get(i) {
            bound.retain(|name| name.end > i);
            impls.retain(|&(_, _, end)| end > i);
            blocks.retain(|&end| end > i);
            while let Some(due) = later.iter().position(|(from, _)| *from <= i) {
                let (_, name) = later.remove(due);
                if name.end > i {
                    bound.push(name);
                }
            }
            let self_type = impls.last().and_then(|&(of, _, _)| of);
            let before = i.checked_sub(1).and_then(|before| tokens.get(before));
            match token {
                Token::Punct('{') => blocks.push(self.ends[i]),
                Token::Punct('|') if opens_a_closure(tokens, i) => {
                    if let Some(close) = self.closing_pipe(i + 1) {
                        let end = self.closure_end(close + 1);
                        bound.extend(self.parameters(&tokens[i + 1..close], self_type, end));
                        i = close + 1;
                        continue;
                    }
                }
                Token::Ident(word) if word == "impl" && opens_an_item(tokens, i) => {
                    let open = tokens[i..]
                        .iter()
                        .position(|token| matches!(token, Token::Punct('{' | ';')))
                        .map(|offset| i + offset);
                    if let Some(open) = open
                        && tokens[open] == Token::Punct('{')
                    {
                        let of = implemented_type(&tokens[i + 1..open]).and_then(|name| self.named(&[], name));
                        if let Some(of) = of {
                            found.entry(of).or_default().extends = true;
                        }
                        impls.push((of, blocks.len() + 1, self.ends[open]));
                        bound.push(Bound {
                            name: "self",
                            of,
                            end: self.ends[open],
                        });
                        i = open;
                        continue;
                    }
                }
                Token::Ident(word) if word == "fn" => {
                    if let Some(Token::Ident(name)) = tokens.get(i + 1) {
                        if let Some(&(Some(of), depth, _)) = impls.last()
                            && depth == blocks.len()
                        {
                            found.entry(of).or_default().defines.insert(name.clone());
                        }
                        if let Some((parameters, body)) = self.signature(i + 2) {
                            bound.extend(self.parameters(parameters, self_type, self.ends[body]));
                        }
                    }
                }
                Token::Ident(word) if word == "let" => {
                    let at = if spells(&tokens[i + 1..], &["mut"]) {
                        i + 2
                    } else {
                        i + 1
                    };
                    if let Some([Token::Ident(name), Token::Punct(then @ (':' | '=')), ..]) = tokens.get(at..) {
                        let of = if *then == ':' {
                            self.written_type(&tokens[at + 2..self.until(at + 2, &['=', ';'])], self_type)
                        } else {
                            aliased(&tokens[at + 2..self.until(at + 2, &[';'])])
                                .and_then(|aliased| bound_type(&bound, aliased))
                        };
                        later.push((
                            self.until(at + 2, &[';']) + 1,
                            Bound {
                                name,
                                of,
                                end: blocks.last().copied().unwrap_or(tokens.len()),
                            },
                        ));
                    }
                }
                Token::Ident(word) => {
                    let after_a_dot =
                        before == Some(&Token::Punct('.')) && (i < 2 || tokens[i - 2] != Token::Punct('.'));
                    match &tokens[i + 1..] {
                        [Token::Punct('.'), Token::Ident(member), after @ ..] if !after_a_dot => {
                            if let Some(of) = bound_type(&bound, word) {
                                let used = found.entry(of).or_default();
                                if is_called(after) {
                                    used.calls.insert(member.clone());
                                } else {
                                    used.names.insert(member.clone());
                                }
                            }
                        }
                        [Token::PathSep, Token::Ident(member), after @ ..] if is_called(after) => {
                            let of = if word == "Self" {
                                self_type
                            } else {
                                self.named(&self.qualifier(i), word)
                            };
                            if let Some(of) = of {
                                found.entry(of).or_default().calls.insert(member.clone());
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            i += 1;
        }
        found
    }
}

/// The names of the structs, enums, and unions the tokens declare.
fn declared_types(tokens: &[Token]) -> BTreeSet<&str> {
    tokens
        .windows(3)
        .filter_map(|window| match window {
            [Token::Ident(keyword), Token::Ident(name), after]
                if matches!(keyword.as_str(), "struct" | "enum")
                    || (keyword == "union" && matches!(after, Token::Punct('{' | '<'))) =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect()
}

/// The path of the module a file is the file of, from its crate's `src`.
fn module_path(src_dir: &str, path: &str) -> Vec<String> {
    let inside = path
        .strip_prefix(src_dir)
        .map_or(path, |inside| inside.trim_start_matches('/'));
    module_folder(Path::new(inside))
        .components()
        .filter_map(|part| part.as_os_str().to_str().map(str::to_owned))
        .collect()
}

/// A file that declares a type, as the path of its module and its own path.
type Declaration<'a> = (Vec<String>, &'a str);

/// Every name the `use` items among `code` bring into scope, each with the
/// full path it stands for.
fn file_imports(code: &[Token]) -> Vec<(Vec<String>, String)> {
    let mut imports = Vec::new();
    for (index, _) in code
        .iter()
        .enumerate()
        .filter(|&(index, _)| spells(&code[index..], &["use"]))
    {
        let end = code[index..]
            .iter()
            .position(|token| *token == Token::Punct(';'))
            .map_or(code.len(), |offset| index + offset);
        use_tree_imports(&code[index + 1..end], &[], &mut imports);
    }
    imports
}

/// The file that declares the type a file names as `type_name` and declares
/// none of that name itself, among the files of its crate that declare one:
/// the one its `use` of the name leads to, or, where it has none, the only
/// one there is. `here` is the path of the file's module, and `imports`
/// what its `use` items bring into scope.
fn declaring_file<'a>(
    here: &[String],
    imports: &[(Vec<String>, String)],
    type_name: &str,
    declarations: &[Declaration<'a>],
) -> Option<&'a str> {
    let Some((path, _)) = imports.iter().find(|(_, name)| name == type_name) else {
        return match declarations {
            [(_, only)] => Some(only),
            _ => None,
        };
    };
    let (named, module) = path.split_last()?;
    if named != type_name {
        return None;
    }
    declared_under(here, module, declarations)
}

/// The file that declares the type a file names after the path `qualifier`,
/// among the files of its crate that declare one of that name. A path that
/// starts with a name the file imports goes on from what that name stands
/// for. A path inside the crate that leads to no declaration is of the
/// only one there is.
fn file_at_path<'a>(
    here: &[String],
    imports: &[(Vec<String>, String)],
    qualifier: &[&str],
    declarations: &[Declaration<'a>],
) -> Option<&'a str> {
    let in_this_crate = |module: &[String]| {
        module
            .first()
            .is_some_and(|first| matches!(first.as_str(), "crate" | "self" | "super"))
    };
    let mut module: Vec<String> = qualifier.iter().map(|&part| part.to_owned()).collect();
    if !in_this_crate(&module)
        && let Some((path, _)) = imports.iter().find(|(_, name)| module.first() == Some(name))
    {
        module.splice(..1, path.iter().cloned());
    }
    declared_under(here, &module, declarations).or_else(|| match declarations {
        [(_, only)] if in_this_crate(&module) => Some(only),
        _ => None,
    })
}

/// The file among `declarations` that declares its type in the module the
/// path `module` leads to from the module `here`, or the only one that
/// declares it in a module under that one.
fn declared_under<'a>(here: &[String], module: &[String], declarations: &[Declaration<'a>]) -> Option<&'a str> {
    let supers = module.iter().take_while(|part| *part == "super").count();
    let module: Vec<String> = match module.first().map(String::as_str) {
        Some("crate") => module[1..].to_vec(),
        Some("self") => [here, &module[1..]].concat(),
        Some("super") => [here.get(..here.len().checked_sub(supers)?)?, &module[supers..]].concat(),
        _ => [here, module].concat(),
    };
    if let Some((_, exact)) = declarations.iter().find(|(declared_in, _)| *declared_in == module) {
        return Some(exact);
    }
    let below: Vec<&Declaration<'a>> = declarations
        .iter()
        .filter(|(declared_in, _)| declared_in.starts_with(&module))
        .collect();
    match below.as_slice() {
        [(_, only)] => Some(only),
        _ => None,
    }
}

/// A directory, the name of a type, and the file that declares the type.
type TypeInDirectory = (String, String, String);

/// What the code of one crate holds of the types it declares.
struct CrateTypes {
    /// For the crate's `src` and each directory under it, and for each
    /// type, what each module directly inside the directory holds of it.
    uses: BTreeMap<TypeInDirectory, BTreeMap<String, ModuleUse>>,
    /// The fields each struct declares with names, by the struct's name and
    /// the file that declares it.
    fields: BTreeMap<(String, String), BTreeSet<String>>,
}

impl CrateTypes {
    /// The fields of the struct `key` is of that `module` names.
    fn named_by<'a>(&'a self, key: &TypeInDirectory, module: &'a ModuleUse) -> impl Iterator<Item = &'a String> {
        let (_, type_name, declared_in) = key;
        self.fields
            .get(&(type_name.clone(), declared_in.clone()))
            .into_iter()
            .flat_map(|fields| fields.intersection(&module.names))
    }
}

/// Each crate's `src` directory with what its code holds of its types.
fn read_crates(crates: &[(String, Sources)]) -> Vec<(String, CrateTypes)> {
    crates
        .iter()
        .map(|(src_dir, files)| (src_dir.clone(), read_types(src_dir, files)))
        .collect()
}

/// For `src_dir` and each directory under it, and for each type the crate
/// declares, what each module directly inside the directory holds of the
/// type, as [`FileReader::read`] finds it. Two types of one name are told
/// apart by the file that declares each: a name in a file that declares it
/// is of that file's type, and any other is of the type [`declaring_file`]
/// finds. A type from another crate, or one no file can be found for, is
/// left out.
fn read_types(src_dir: &str, files: &[(String, String)]) -> CrateTypes {
    let sources = files;
    let files = read_code(files);
    let mut declarations: BTreeMap<&str, Vec<Declaration<'_>>> = BTreeMap::new();
    let mut fields = BTreeMap::new();
    for file in files.iter().filter(|file| !file.test_only) {
        for type_name in declared_types(&file.code) {
            declarations
                .entry(type_name)
                .or_default()
                .push((module_path(src_dir, file.path), file.path.as_str()));
            let declared: BTreeSet<String> = struct_fields(&file.code, type_name).into_iter().collect();
            if !declared.is_empty() {
                fields.insert((type_name.to_owned(), file.path.clone()), declared);
            }
        }
    }
    let mut found: BTreeMap<TypeInDirectory, BTreeMap<String, ModuleUse>> = BTreeMap::new();
    for file in files.iter().filter(|file| !file.test_only) {
        let used = FileReader::new(src_dir, file.path, &file.code, &declarations).read();
        for ((type_name, declared_in), used) in &used {
            for (dir, module) in modules_of(src_dir, file.path, sources) {
                found
                    .entry((dir.to_owned(), (*type_name).to_owned(), (*declared_in).to_owned()))
                    .or_default()
                    .entry(module.to_owned())
                    .or_default()
                    .take(used);
            }
        }
    }
    CrateTypes { uses: found, fields }
}

/// A type with `impl` blocks, its own or a trait's, in two or more of the
/// modules directly inside one directory, with every module there that
/// holds something of it. A method one module defines in such a block and
/// another calls on the type is a dependency between the two that the check
/// of module cycles cannot see, so it is found here.
struct SharedType {
    dir: String,
    type_name: String,
    modules: BTreeMap<String, ModuleUse>,
}

impl SharedType {
    fn extended_by(&self) -> usize {
        self.modules.values().filter(|used| used.extends).count()
    }
}

/// Every type the modules of one crate share, at each directory of its
/// sources.
fn shared_types(src_dir: &str, files: &[(String, String)]) -> Vec<SharedType> {
    shared_among(&(src_dir.to_owned(), read_types(src_dir, files)))
}

fn shared_among((_, types): &(String, CrateTypes)) -> Vec<SharedType> {
    types
        .uses
        .iter()
        .map(|((dir, type_name, _), modules)| SharedType {
            dir: dir.clone(),
            type_name: type_name.clone(),
            modules: modules.clone(),
        })
        .filter(|found| found.extended_by() > 1)
        .collect()
}

/// An edge from a module to another whose method it calls. A name two
/// modules define is no edge.
fn struct_call_graph(blocks: &BTreeMap<String, ModuleUse>) -> ModuleGraph {
    let mut definers: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (module, found) in blocks {
        for name in &found.defines {
            definers.entry(name).or_default().insert(module);
        }
    }
    let mut graph = ModuleGraph::new();
    for (module, found) in blocks {
        let edges = graph.entry(module.clone()).or_default();
        for name in &found.calls {
            if let Some(defined_in) = definers.get(name.as_str())
                && let [definer] = defined_in.iter().collect::<Vec<_>>().as_slice()
                && **definer != module.as_str()
            {
                edges.insert((**definer).to_owned());
            }
        }
    }
    graph
}

/// The row of each module on a cycle of calls through a shared type.
fn knot_rows(shared: &[SharedType]) -> KnotRows {
    let mut rows = KnotRows::new();
    for found in shared {
        for module in module_cycles(&struct_call_graph(&found.modules)).into_iter().flatten() {
            rows.insert((found.dir.clone(), found.type_name.clone(), module));
        }
    }
    rows
}

fn struct_knot_errors(shared: &[SharedType], knots: &[(&str, &str, &str)]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut cyclic = KnotRows::new();
    for found in shared {
        let (dir, type_name) = (found.dir.as_str(), found.type_name.as_str());
        let cycles = module_cycles(&struct_call_graph(&found.modules));
        let on_a_cycle: BTreeSet<&String> = cycles.iter().flatten().collect();
        for module in on_a_cycle {
            cyclic.insert((found.dir.clone(), found.type_name.clone(), module.clone()));
            if knots.contains(&(dir, type_name, module.as_str())) {
                continue;
            }
            let mut through: Vec<&Vec<String>> = cycles
                .iter()
                .filter(|cycle| cycle.iter().any(|on_cycle| on_cycle == module))
                .collect();
            through.sort_by_key(|cycle| cycle.len());
            let Some(shortest) = through.first() else {
                continue;
            };
            let more = match through.len() - 1 {
                0 => String::new(),
                1 => ", and 1 more cycle".to_owned(),
                more => format!(", and {more} more cycles"),
            };
            errors.push(format!(
                "{dir}: `{module}` may not join a cycle of calls of `{type_name}`'s methods: {}{more}",
                cycle_text(shortest)
            ));
        }
    }
    let gone: Vec<_> = knots
        .iter()
        .filter(|&&(dir, type_name, module)| {
            !cyclic.contains(&(dir.to_owned(), type_name.to_owned(), module.to_owned()))
        })
        .collect();
    for (dir, type_name, module) in &gone {
        errors.push(format!(
            "{KNOTS_FILE}: remove `(\"{dir}\", \"{type_name}\", \"{module}\"),`: `{dir}/{module}` is on no cycle of calls of `{type_name}`'s methods now"
        ));
    }
    if !gone.is_empty() {
        errors.push(format!(
            "{KNOTS_FILE}: `cargo run -p xtask -- knots --prune` removes the {} it no longer needs",
            rows_text(gone.len())
        ));
    }
    errors
}

fn rows_text(count: usize) -> String {
    if count == 1 {
        "row".to_owned()
    } else {
        format!("{count} rows")
    }
}

/// For each directory and struct in `reach`, each field the struct declares
/// with each module directly inside the directory that names the field on a
/// value of the struct, as [`FileReader::read`] finds it; and an error for
/// each entry of `reach` no module directly inside its directory names a
/// field of.
fn field_users(crates: &[(String, CrateTypes)], reach: &[(&str, &str)]) -> (FieldRows, Vec<String>) {
    let mut users = FieldRows::new();
    let mut missing = Vec::new();
    for &(dir, type_name) in reach {
        let before = users.len();
        for (_, types) in crates.iter().filter(|(src_dir, _)| is_at_or_under(dir, src_dir)) {
            for (key, blocks) in &types.uses {
                if key.0 != dir || key.1 != type_name {
                    continue;
                }
                for (module, found) in blocks {
                    for field in types.named_by(key, found) {
                        users.insert((dir.to_owned(), type_name.to_owned(), field.clone(), module.clone()));
                    }
                }
            }
        }
        if users.len() == before {
            missing.push(format!(
                "FIELD_REACH names `{type_name}` in `{dir}`, but no module directly inside it names a field of a struct of that name: remove the entry"
            ));
        }
    }
    (users, missing)
}

/// Whether `dir` is `above` or a directory under it.
fn is_at_or_under(dir: &str, above: &str) -> bool {
    dir.strip_prefix(above)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// An error for each struct with `impl` blocks in [`WIDELY_EXTENDED`] or
/// more of the modules directly inside one directory, and a field one of
/// them names, that `reach` does not name at that directory. A struct
/// extended that widely in several directories, one under another, is
/// named at each.
fn unlisted_reach_errors(crates: &[(String, CrateTypes)], reach: &[(&str, &str)]) -> Vec<String> {
    let mut errors = Vec::new();
    for (_, types) in crates {
        for (key, modules) in &types.uses {
            let (dir, type_name, _) = key;
            let extended_by = modules.values().filter(|used| used.extends).count();
            if extended_by >= WIDELY_EXTENDED
                && !reach.contains(&(dir.as_str(), type_name.as_str()))
                && modules.values().any(|used| types.named_by(key, used).next().is_some())
            {
                errors.push(format!(
                    "{dir}: `{type_name}` has `impl` blocks in {extended_by} of the modules directly inside, and FIELD_REACH does not name it there: add `(\"{dir}\", \"{type_name}\")` to FIELD_REACH in xtask/src/structs.rs, then print {FIELDS_FILE} again with `cargo run -p xtask -- fields`"
                ));
            }
        }
    }
    errors
}

/// The `{` of the fields of the struct whose name ends before `at`: after
/// its generics and its `where` clause. A struct written with no named
/// fields has none.
fn struct_body(tokens: &[Token], at: usize) -> Option<usize> {
    let mut index = after_generics(tokens, &group_ends(tokens), at);
    if tokens.get(index) == Some(&Token::Punct('(')) {
        return None;
    }
    while let Some(token) = tokens.get(index) {
        match token {
            Token::Punct('{') => return Some(index),
            Token::Punct('(' | '[') => index = group_end(tokens, index).max(index + 1),
            Token::Punct(';' | ')' | ']' | '}') => return None,
            _ => index += 1,
        }
    }
    None
}

fn struct_fields(tokens: &[Token], type_name: &str) -> Vec<String> {
    let Some(open) = (0..tokens.len())
        .filter(|&index| spells(&tokens[index..], &["struct", type_name]))
        .find_map(|index| struct_body(tokens, index + 2))
    else {
        return Vec::new();
    };
    let body = &tokens[open + 1..group_end(tokens, open).saturating_sub(1).max(open + 1)];
    let mut fields = Vec::new();
    let mut depth = 0_usize;
    for (index, token) in body.iter().enumerate() {
        match token {
            Token::Punct('(' | '[' | '{') => depth += 1,
            Token::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            Token::Ident(name) if depth == 0 && body.get(index + 1) == Some(&Token::Punct(':')) => {
                fields.push(name.clone());
            }
            _ => {}
        }
    }
    fields
}

fn field_reach_errors(users: &FieldRows, listed: &[(&str, &str, &str, &str)]) -> Vec<String> {
    let listed: BTreeSet<(&str, &str, &str, &str)> = listed.iter().copied().collect();
    let users: BTreeSet<(&str, &str, &str, &str)> = users
        .iter()
        .map(|(dir, type_name, field, module)| (dir.as_str(), type_name.as_str(), field.as_str(), module.as_str()))
        .collect();
    let mut errors = Vec::new();
    for (dir, type_name, field, module) in users.difference(&listed) {
        errors.push(format!(
            "{dir}/{module}: names `{field}` of `{type_name}`, and FIELD_USERS has no `(\"{dir}\", \"{type_name}\", \"{field}\", \"{module}\")`: a module may not start reaching into a field of `{type_name}`; call a method of a module that keeps `{field}`"
        ));
    }
    let gone: Vec<_> = listed.difference(&users).collect();
    for (dir, type_name, field, module) in &gone {
        errors.push(format!(
            "{FIELDS_FILE}: remove `(\"{dir}\", \"{type_name}\", \"{field}\", \"{module}\"),`: `{dir}/{module}` no longer names `{field}` of `{type_name}`"
        ));
    }
    if !gone.is_empty() {
        errors.push(format!(
            "{FIELDS_FILE}: `cargo run -p xtask -- fields --prune` removes the {} it no longer needs",
            rows_text(gone.len())
        ));
    }
    errors
}

fn field_ceiling_errors(listed: &[(&str, &str, &str, &str)], ceilings: &[(&str, &str, usize)]) -> Vec<String> {
    let mut errors = Vec::new();
    for &(dir, type_name, ceiling) in ceilings {
        let count = listed
            .iter()
            .filter(|&&(row_dir, row_type, _, _)| row_dir == dir && row_type == type_name)
            .count();
        match count.cmp(&ceiling) {
            Ordering::Greater => errors.push(format!(
                "{FIELDS_FILE}: `{type_name}` in `{dir}` has {count} rows, above its FIELD_REACH_CEILINGS ceiling of {ceiling}"
            )),
            Ordering::Less => errors.push(format!(
                "FIELD_REACH_CEILINGS sets `{type_name}` in `{dir}` to {ceiling}, but {FIELDS_FILE} has only {count} rows now: lower the ceiling in xtask/src/structs.rs to {count}"
            )),
            Ordering::Equal => {}
        }
    }
    errors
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

    fn knots(files: &[(&str, &str)], listed: &[&str]) -> Vec<String> {
        let listed: Vec<(&str, &str, &str)> = listed
            .iter()
            .map(|&module| ("lever/src/service", "Service", module))
            .collect();
        struct_knot_errors(&shared_types("lever/src", &sources(files)), &listed)
    }

    fn shared(files: &[(&str, &str)]) -> Vec<String> {
        shared_types("lever/src", &sources(files))
            .iter()
            .map(|found| {
                let modules: Vec<&str> = found
                    .modules
                    .iter()
                    .filter(|(_, used)| used.extends)
                    .map(|(module, _)| module.as_str())
                    .collect();
                format!("{} {}: {}", found.dir, found.type_name, modules.join(" "))
            })
            .collect()
    }

    const DECLARED: (&str, &str) = (
        "lever/src/service/mod.rs",
        concat!(
            "mod queue;\nmod turns;\nmod titles;\nmod shares;\n#[cfg(test)]\nmod checks;\n",
            "pub struct Service {\n",
            "    store: Store,\n",
            "    /// What each thread is doing.\n",
            "    pub(crate) turns: BTreeMap<String, Turn>,\n",
            "    titles: titles::Titles,\n",
            "    wake: Box<dyn Fn(u8) -> bool>,\n",
            "}\n",
            "impl Service {\n",
            "    pub fn new() -> Self { let service = Self::empty(); service.store.open(); service }\n",
            "    fn wake(&mut self) { self.next_turn(); self.turns.clear(); }\n",
            "}\n",
        ),
    );

    #[test]
    fn two_modules_that_call_each_others_methods_are_on_a_cycle() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    pub(super) fn enqueue(&mut self) { self.next_turn(); }\n    fn drain(&mut self) {}\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    pub(super) fn next_turn(&mut self) { if self.ready() { self.drain(); } }\n    fn ready(&self) -> bool { true }\n}\n",
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    fn retitle(&mut self) { self.enqueue(); self.wake(); }\n}\n",
            ),
        ];
        assert_eq!(
            knots(&files, &[]),
            [
                "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
                "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
            ]
        );
        assert_eq!(
            knots(&files, &["queue"]),
            [
                "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue"
            ]
        );
        assert_eq!(knots(&files, &["queue", "turns"]), Vec::<String>::new());
        assert_eq!(
            knots(&files, &["queue", "titles", "turns"]),
            [
                "xtask/src/struct_knots.rs: remove `(\"lever/src/service\", \"Service\", \"titles\"),`: `lever/src/service/titles` is on no cycle of calls of `Service`'s methods now",
                "xtask/src/struct_knots.rs: `cargo run -p xtask -- knots --prune` removes the row it no longer needs",
            ]
        );
    }

    #[test]
    fn a_type_with_impl_blocks_in_two_modules_of_a_directory_is_found() {
        let files = [
            (
                "lever/src/store/mod.rs",
                "mod threads;\nmod turns;\nmod rows;\npub struct Store;\nimpl Store {\n    fn open(&self) {}\n}\n",
            ),
            (
                "lever/src/store/threads.rs",
                concat!(
                    "impl Store {\n    fn thread(&self) { self.turn(); }\n}\n",
                    "struct Row;\nimpl Row {\n    fn read(&self) {}\n}\nimpl fmt::Display for Row {\n    fn fmt(&self) {}\n}\n",
                ),
            ),
            (
                "lever/src/store/turns.rs",
                "impl<'a> super::Store {\n    fn turn(&self) { self.thread(); }\n}\nfn rows() -> impl Iterator<Item = Row> { empty() }\n",
            ),
            (
                "lever/src/store/rows.rs",
                "fn each(row: impl Fn(Row)) -> Row { row }\n#[cfg(test)]\nimpl Row {\n    fn seeded() {}\n}\n",
            ),
            ("lever/src/lib.rs", "mod store;\nmod queue;\n"),
            (
                "lever/src/queue.rs",
                "struct Queue;\nimpl Queue {\n    fn next(&self) {}\n}\n",
            ),
        ];
        assert_eq!(shared(&files), ["lever/src/store Store: mod threads turns"]);
        assert_eq!(
            struct_knot_errors(&shared_types("lever/src", &sources(&files)), &[]),
            [
                "lever/src/store: `threads` may not join a cycle of calls of `Store`'s methods: threads -> turns -> threads",
                "lever/src/store: `turns` may not join a cycle of calls of `Store`'s methods: threads -> turns -> threads",
            ]
        );
    }

    #[test]
    fn a_type_is_shared_at_each_directory_whose_modules_extend_it() {
        let files = [
            ("lever/src/lib.rs", "mod service;\nmod store;\npub struct Service;\n"),
            (
                "lever/src/store.rs",
                "impl crate::Service {\n    fn save(&self) {}\n}\n",
            ),
            ("lever/src/service/mod.rs", "mod queue;\nmod shares;\n"),
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn next(&self) {}\n}\n",
            ),
            ("lever/src/service/shares/mod.rs", "mod attach;\nmod audit;\n"),
            (
                "lever/src/service/shares/attach.rs",
                "impl<T: Sink> Attach<T> for Service where T: Send {\n    fn attach(&self) {}\n}\n",
            ),
            (
                "lever/src/service/shares/audit.rs",
                "impl Audit for &mut crate::Service {\n    fn audit(&self) {}\n}\nimpl<T> Audit for T {\n    fn audit(&self) {}\n}\n",
            ),
        ];
        assert_eq!(
            shared(&files),
            [
                "lever/src Service: service store",
                "lever/src/service Service: queue shares",
                "lever/src/service/shares Service: attach audit",
            ]
        );
    }

    #[test]
    fn two_types_of_one_name_are_told_apart_by_the_file_that_declares_each() {
        let files = [
            ("lever/src/lib.rs", "mod channel;\nmod service;\nmod probe;\n"),
            (
                "lever/src/channel.rs",
                "pub struct Effects;\nimpl Effects {\n    fn send(&self) { self.extend(); }\n}\n",
            ),
            (
                "lever/src/service/mod.rs",
                "mod socket;\nmod wire;\nmod queue;\nmod later;\n",
            ),
            (
                "lever/src/service/socket.rs",
                "pub struct Effects;\nimpl From<wire::Effects> for Effects {\n    fn from(effects: wire::Effects) -> Self { effects.send() }\n}\n",
            ),
            (
                "lever/src/service/wire.rs",
                "pub(super) use crate::channel::{Broadcast, Effects};\nimpl Effects {\n    fn extend(&self) { self.send(); }\n}\n",
            ),
            (
                "lever/src/service/queue.rs",
                "use super::socket::Effects;\nimpl Effects {\n    fn flush(&self) {}\n}\n",
            ),
            (
                "lever/src/service/later.rs",
                "use super::*;\nimpl Effects {\n    fn later(&self) {}\n}\nimpl From<u8> for String {\n    fn from(byte: u8) -> Self { byte.to_string() }\n}\n",
            ),
            (
                "lever/src/probe.rs",
                "use serde_json::Effects;\nimpl Sink for Effects {\n    fn sink(&self) {}\n}\nimpl Sink for String {\n    fn sink(&self) {}\n}\n",
            ),
        ];
        assert_eq!(
            shared(&files),
            [
                "lever/src Effects: channel service",
                "lever/src/service Effects: queue socket"
            ]
        );
        assert_eq!(
            struct_knot_errors(&shared_types("lever/src", &sources(&files)), &[]),
            [
                "lever/src: `channel` may not join a cycle of calls of `Effects`'s methods: channel -> service -> channel",
                "lever/src: `service` may not join a cycle of calls of `Effects`'s methods: channel -> service -> channel",
            ]
        );
    }

    #[test]
    fn two_types_in_one_directory_are_tracked_apart() {
        let files = [
            (
                "lever/src/lib.rs",
                "mod a;\nmod b;\nmod c;\npub struct Store;\npub enum Queue {}\n",
            ),
            (
                "lever/src/a.rs",
                concat!(
                    "impl Store {\n    fn open(&self) { self.read(); }\n}\n",
                    "impl Queue {\n    fn push(&self) { self.drain(); }\n}\n",
                ),
            ),
            (
                "lever/src/b.rs",
                concat!(
                    "impl Store {\n    fn read(&self) {}\n    fn close(&self) { self.push(); }\n}\n",
                    "impl Queue {\n    fn pop(&self) { self.open(); }\n}\n",
                ),
            ),
            (
                "lever/src/c.rs",
                "impl Queue {\n    fn drain(&self) { self.push(); }\n}\n",
            ),
        ];
        assert_eq!(shared(&files), ["lever/src Queue: a b c", "lever/src Store: a b"]);
        let found = shared_types("lever/src", &sources(&files));
        assert_eq!(
            struct_knot_errors(&found, &[("lever/src", "Queue", "a"), ("lever/src", "Store", "a")]),
            [
                "lever/src: `c` may not join a cycle of calls of `Queue`'s methods: a -> c -> a",
                "xtask/src/struct_knots.rs: remove `(\"lever/src\", \"Store\", \"a\"),`: `lever/src/a` is on no cycle of calls of `Store`'s methods now",
                "xtask/src/struct_knots.rs: `cargo run -p xtask -- knots --prune` removes the row it no longer needs",
            ]
        );
    }

    #[test]
    fn a_call_one_way_is_no_cycle() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); self.enqueue(); }\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "impl Service {\n    fn next_turn(&mut self) { other.enqueue(); self.store.enqueue(); Other::enqueue(self); }\n}\n",
                    "impl Turn {\n    fn end(&mut self) { self.enqueue(); }\n}\n",
                    "fn free(service: &mut Service) { let _ = \"self.enqueue()\"; }\n",
                ),
            ),
        ];
        assert_eq!(knots(&files, &[]), Vec::<String>::new());
    }

    #[test]
    fn a_call_spelled_with_self_as_the_type_is_a_call() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); }\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    fn next_turn(&mut self) { Self::enqueue(self); let _ = Self::Idle(1); }\n}\n",
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    fn retitle() -> Self { Self::seeded() }\n}\n",
            ),
            (
                "lever/src/service/shares.rs",
                "impl Default for Service {\n    fn default() -> Self { Self::retitle() }\n}\nimpl Service {\n    fn seeded() -> Self { Self::default() }\n}\n",
            ),
        ];
        assert_eq!(
            knots(&files, &[]),
            [
                "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
                "lever/src/service: `shares` may not join a cycle of calls of `Service`'s methods: shares -> titles -> shares",
                "lever/src/service: `titles` may not join a cycle of calls of `Service`'s methods: shares -> titles -> shares",
                "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
            ]
        );
    }

    #[test]
    fn a_call_spelled_with_the_name_of_the_type_is_a_call() {
        const NEXT_TURN: &str = "impl Service {\n    fn next_turn(&mut self) { super::Service::enqueue(self); }\n}\n";
        let files = |turns: &'static str| {
            [
                DECLARED,
                (
                    "lever/src/service/queue.rs",
                    "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); }\n}\n",
                ),
                ("lever/src/service/turns.rs", turns),
                (
                    "lever/src/service/titles.rs",
                    "impl Service {\n    fn retitle(&mut self) { Service::next_turn(self); Turn::end(self); }\n}\n",
                ),
            ]
        };
        let titles_on_no_cycle = [
            "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
            "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
            "xtask/src/struct_knots.rs: remove `(\"lever/src/service\", \"Service\", \"titles\"),`: `lever/src/service/titles` is on no cycle of calls of `Service`'s methods now",
            "xtask/src/struct_knots.rs: `cargo run -p xtask -- knots --prune` removes the row it no longer needs",
        ];
        assert_eq!(knots(&files(NEXT_TURN), &["titles"]), titles_on_no_cycle);

        let of_another_type = concat!(
            "impl Service {\n    fn next_turn(&mut self) { super::Service::enqueue(self); }\n}\n",
            "fn free() { wire::Service::retitle(); Other::retitle(); let _ = \"Service::retitle()\"; }\n",
        );
        assert_eq!(knots(&files(of_another_type), &["titles"]), titles_on_no_cycle);

        for outside_the_types_blocks in [
            concat!(
                "impl Service {\n    fn next_turn(&mut self) { super::Service::enqueue(self); }\n}\n",
                "impl Turn {\n    fn end(&mut self, service: &mut Service) { Service::retitle(service); }\n}\n",
            ),
            concat!(
                "impl Service {\n    fn next_turn(&mut self) { super::Service::enqueue(self); }\n}\n",
                "fn free(service: &mut Service) { crate::service::Service::retitle::<u8>(service); }\n",
            ),
        ] {
            assert_eq!(
                knots(&files(outside_the_types_blocks), &["titles"]),
                [
                    "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
                    "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue, and 1 more cycle",
                ],
                "{outside_the_types_blocks}"
            );
        }
    }

    #[test]
    fn a_call_through_a_parameter_written_with_the_type_is_a_call() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                concat!(
                    "impl Service {\n    fn enqueue(&mut self) { wake(self); }\n    fn drain(&mut self) {}\n}\n",
                    "fn wake(service: &mut Service) { service.next_turn(); }\n",
                ),
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "impl Service {\n",
                    "    fn next_turn(&mut self) {\n",
                    "        let finish = move |service: &mut Service, reason: u32| { service.drain(); };\n",
                    "        finish(self, 1);\n",
                    "    }\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/titles.rs",
                "pub(super) fn retitle(service: &mut Service) { service.enqueue(); service.next_turn(); }\n",
            ),
        ];
        assert_eq!(shared(&files), ["lever/src/service Service: mod queue turns"]);
        assert_eq!(shared(&[files[0], files[3]]), Vec::<String>::new());
        assert_eq!(
            knots(&files, &[]),
            [
                "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
                "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
            ]
        );

        let through_another_types_method = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                concat!(
                    "impl Service {\n    fn enqueue(&mut self) {}\n    fn drain(&mut self) { self.next_turn(); }\n}\n",
                    "struct Queue;\n",
                    "impl Queue {\n    fn push(&mut self, service: &mut Service) { self.next_turn(); service.retitle(); }\n}\n",
                ),
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    fn next_turn(&mut self) {}\n}\n",
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    fn retitle(&mut self) { let refuse = |this: &mut Self| this.enqueue(); refuse(self); }\n}\n",
            ),
        ];
        assert_eq!(
            knots(&through_another_types_method, &[]),
            [
                "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> titles -> queue",
                "lever/src/service: `titles` may not join a cycle of calls of `Service`'s methods: queue -> titles -> queue",
            ]
        );
    }

    #[test]
    fn a_call_given_its_types_is_a_call_and_no_field() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                concat!(
                    "impl Service {\n",
                    "    fn enqueue(&mut self) { self.turns::<u8>(); self.store.get::<Turn>(); self.next_turn::<Vec<u8>>(1); }\n",
                    "    fn turns<T>(&self) {}\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    fn next_turn<T>(&mut self, turn: T) { Self::enqueue::<T>(self); }\n}\n",
            ),
        ];
        assert_eq!(named(&files), ["store in queue", "turns in mod"]);
        assert_eq!(
            knots(&files, &[]),
            [
                "lever/src/service: `queue` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
                "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: queue -> turns -> queue",
            ]
        );
    }

    #[test]
    fn a_method_two_modules_define_is_no_edge() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); }\n    #[cfg(unix)]\n    fn flush(&mut self) {}\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    fn next_turn(&mut self) { self.flush(); }\n}\n",
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    #[cfg(not(unix))]\n    fn flush(&mut self) {}\n}\n",
            ),
        ];
        assert_eq!(knots(&files, &[]), Vec::<String>::new());

        let defined_once: Vec<(&str, &str)> = files[..3].to_vec();
        assert_eq!(knots(&defined_once, &["queue"]).len(), 1);
    }

    #[test]
    fn a_call_in_test_code_is_no_edge() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); }\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "impl Service {\n    fn next_turn(&mut self) {}\n    #[cfg(test)]\n    fn seeded(&mut self) { self.enqueue(); }\n}\n",
                    "#[cfg(test)]\nimpl Service {\n    fn refill(&mut self) { self.enqueue(); }\n}\n",
                    "#[cfg(test)]\nmod tests {\n    impl super::Service {\n        fn again(&mut self) { self.enqueue(); }\n    }\n}\n",
                ),
            ),
            (
                "lever/src/service/checks.rs",
                "impl Service {\n    fn next_turn_twice(&mut self) { self.enqueue(); }\n    fn enqueue_checked(&mut self) { self.next_turn(); }\n}\n",
            ),
        ];
        assert_eq!(knots(&files, &[]), Vec::<String>::new());
    }

    #[test]
    fn a_module_is_the_one_directly_inside_the_directory_and_a_trait_for_the_struct_counts() {
        let files = [
            DECLARED,
            ("lever/src/service/shares/mod.rs", "mod attach;\nmod audit;\n"),
            (
                "lever/src/service/shares/attach.rs",
                "impl Service {\n    fn attach(&mut self) { self.audit(); self.dispatch(); }\n}\n",
            ),
            (
                "lever/src/service/shares/audit.rs",
                "impl Service {\n    fn audit(&mut self) {}\n}\n",
            ),
            (
                "lever/src/service/queue.rs",
                "impl Dispatcher for Service {\n    fn dispatch(&mut self) { self.attach(); }\n}\nimpl Service for Other {\n    fn audit(&mut self) {}\n}\n",
            ),
        ];
        assert_eq!(
            knots(&files, &["queue"]),
            [
                "lever/src/service: `shares` may not join a cycle of calls of `Service`'s methods: queue -> shares -> queue"
            ]
        );
    }

    #[test]
    fn a_module_that_joins_is_told_the_shortest_cycle_it_is_on() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); }\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    fn next_turn(&mut self) { self.retitle(); }\n}\n",
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    fn retitle(&mut self) { self.enqueue(); self.attach(); }\n}\n",
            ),
            (
                "lever/src/service/shares.rs",
                "impl Service {\n    fn attach(&mut self) { self.retitle(); self.next_turn(); }\n}\n",
            ),
        ];
        assert_eq!(
            knots(&files, &["queue", "shares", "titles", "turns"]),
            Vec::<String>::new()
        );
        assert_eq!(
            knots(&files, &["queue", "titles", "turns"]),
            [
                "lever/src/service: `shares` may not join a cycle of calls of `Service`'s methods: shares -> titles -> shares, and 1 more cycle"
            ]
        );
    }

    #[test]
    fn the_directorys_own_file_is_a_module_on_the_cycles_it_closes() {
        let files = [
            (
                "lever/src/service/mod.rs",
                concat!(
                    "mod queue;\nmod turns;\nmod titles;\n",
                    "pub struct Service {\n    store: Store,\n    turns: u8,\n}\n",
                    "impl Service {\n",
                    "    pub fn dispatch(&mut self) { self.enqueue(); }\n",
                    "    pub(super) fn settle(&mut self) { self.next_turn(); }\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    pub(super) fn enqueue(&mut self) {}\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    pub(super) fn next_turn(&mut self) { self.retitle(); }\n}\n",
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    pub(super) fn retitle(&mut self) { self.settle(); }\n}\n",
            ),
        ];
        assert_eq!(shared(&files), ["lever/src/service Service: mod queue titles turns"]);
        assert_eq!(
            knots(&files, &[]),
            [
                "lever/src/service: `mod` may not join a cycle of calls of `Service`'s methods: mod -> turns -> titles -> mod",
                "lever/src/service: `titles` may not join a cycle of calls of `Service`'s methods: mod -> turns -> titles -> mod",
                "lever/src/service: `turns` may not join a cycle of calls of `Service`'s methods: mod -> turns -> titles -> mod",
            ]
        );
        assert_eq!(knots(&files, &["mod", "titles", "turns"]), Vec::<String>::new());

        let one_way: Vec<(&str, &str)> = files[..3].to_vec();
        assert_eq!(knots(&one_way, &[]), Vec::<String>::new());
    }

    #[test]
    fn a_crates_root_file_is_a_module_of_its_sources() {
        for root in ["lib", "main"] {
            let root_file = format!("lever/src/{root}.rs");
            let files = [
                (
                    root_file.as_str(),
                    "mod queue;\npub struct Service {\n    turns: u8,\n}\nimpl Service {\n    fn run(&mut self) { self.enqueue(); self.turns += 1; }\n}\n",
                ),
                (
                    "lever/src/queue.rs",
                    "impl crate::Service {\n    pub(crate) fn enqueue(&mut self) { self.run(); }\n}\n",
                ),
            ];
            assert_eq!(shared(&files), [format!("lever/src Service: {root} queue")]);
            assert_eq!(
                struct_knot_errors(&shared_types("lever/src", &sources(&files)), &[]),
                [
                    format!(
                        "lever/src: `{root}` may not join a cycle of calls of `Service`'s methods: {root} -> queue -> {root}"
                    ),
                    format!(
                        "lever/src: `queue` may not join a cycle of calls of `Service`'s methods: {root} -> queue -> {root}"
                    ),
                ]
            );
            let crates = read_crates(&[("lever/src".to_owned(), sources(&files))]);
            let (users, missing) = field_users(&crates, &[("lever/src", "Service")]);
            assert_eq!(missing, Vec::<String>::new());
            assert_eq!(
                users.into_iter().collect::<Vec<_>>(),
                [(
                    "lever/src".to_owned(),
                    "Service".to_owned(),
                    "turns".to_owned(),
                    root.to_owned()
                )]
            );
        }
    }

    #[test]
    fn a_file_beside_the_directory_it_declares_is_that_directorys_own_file() {
        let files = [
            ("lever/src/lib.rs", "mod service;\n"),
            (
                "lever/src/service.rs",
                concat!(
                    "mod queue;\nmod turns;\n",
                    "pub struct Service {\n    turns: u8,\n}\n",
                    "impl Service {\n    pub(super) fn settle(&mut self) { self.next_turn(); self.turns += 1; }\n}\n",
                ),
            ),
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    pub(super) fn enqueue(&mut self) { self.settle(); }\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                "impl Service {\n    pub(super) fn next_turn(&mut self) { self.enqueue(); }\n}\n",
            ),
            (
                "lever/src/store.rs",
                "pub struct Store;\nimpl Store {\n    fn open(&self) {}\n}\n",
            ),
        ];
        assert_eq!(shared(&files), ["lever/src/service Service: queue service turns"]);
        assert_eq!(
            knots(&files, &["queue", "turns"]),
            [
                "lever/src/service: `service` may not join a cycle of calls of `Service`'s methods: queue -> service -> turns -> queue"
            ]
        );
        assert_eq!(named(&files), ["turns in service"]);
    }

    #[test]
    fn a_struct_extended_by_four_modules_of_a_directory_must_have_its_field_users_listed() {
        const OWN: &str = concat!(
            "mod queue;\nmod turns;\nmod titles;\nmod shares;\n",
            "pub struct Service {\n    store: Store,\n    turns: u8,\n}\n",
            "pub enum Phase {\n    Idle,\n    Busy { turns: u8 },\n}\n",
            "pub struct Sealed {\n    turns: u8,\n}\n",
            "pub struct Handle(u8);\n",
        );
        const EXTENDS: &str = concat!(
            "impl Service {\n    fn NAME(&mut self) { self.turns += 1; }\n}\n",
            "impl Phase {\n    fn NAME(&self) { self.turns; }\n}\n",
            "impl Sealed {\n    fn NAME(&self) {}\n}\n",
            "impl Handle {\n    fn NAME(&self) { self.turns; }\n}\n",
        );
        let extends = |name: &str| EXTENDS.replace("NAME", name);
        let (queue, turns, titles, shares) = (
            extends("enqueue"),
            extends("next"),
            extends("retitle"),
            extends("attach"),
        );
        let files = [
            ("lever/src/lib.rs", "mod service;\n"),
            ("lever/src/service/mod.rs", OWN),
            ("lever/src/service/queue.rs", queue.as_str()),
            ("lever/src/service/turns.rs", turns.as_str()),
            ("lever/src/service/titles.rs", titles.as_str()),
            ("lever/src/service/shares.rs", shares.as_str()),
        ];
        let unlisted = |files: &[(&str, &str)], reach: &[(&str, &str)]| {
            unlisted_reach_errors(&read_crates(&[("lever/src".to_owned(), sources(files))]), reach)
        };
        assert_eq!(
            unlisted(&files, &[]),
            [
                "lever/src/service: `Service` has `impl` blocks in 4 of the modules directly inside, and FIELD_REACH does not name it there: add `(\"lever/src/service\", \"Service\")` to FIELD_REACH in xtask/src/structs.rs, then print xtask/src/field_users.rs again with `cargo run -p xtask -- fields`"
            ]
        );
        assert_eq!(
            unlisted(&files, &[("lever/src/service", "Service")]),
            Vec::<String>::new()
        );
        assert_eq!(unlisted(&files, &[("lever/src", "Service")]).len(), 1);
        assert_eq!(unlisted(&files, &[("lever/src/serv", "Service")]).len(), 1);
        assert_eq!(unlisted(&files, &[("lever/src/service/queue", "Service")]).len(), 1);
        assert_eq!(unlisted(&files, &[("lever/src/service", "Sealed")]).len(), 1);
        assert_eq!(unlisted(&files[..5], &[]), Vec::<String>::new());

        let nested = [
            (
                "lever/src/lib.rs",
                "mod service;\npub struct Service {\n    turns: u8,\n}\n",
            ),
            (
                "lever/src/service/mod.rs",
                "mod queue;\nmod turns;\nmod titles;\nmod shares;\nmod deep;\n",
            ),
            files[2],
            files[3],
            files[4],
            files[5],
            ("lever/src/service/deep/mod.rs", "mod a;\nmod b;\nmod c;\nmod d;\n"),
            ("lever/src/service/deep/a.rs", queue.as_str()),
            ("lever/src/service/deep/b.rs", turns.as_str()),
            ("lever/src/service/deep/c.rs", titles.as_str()),
            ("lever/src/service/deep/d.rs", shares.as_str()),
        ];
        let named = |reach: &[(&str, &str)]| -> Vec<String> {
            unlisted(&nested, reach)
                .iter()
                .map(|error| error.split(" directly inside").next().unwrap().to_owned())
                .collect()
        };
        const OUTER: &str = "lever/src/service: `Service` has `impl` blocks in 5 of the modules";
        const INNER: &str = "lever/src/service/deep: `Service` has `impl` blocks in 4 of the modules";
        assert_eq!(named(&[]), [OUTER, INNER]);
        assert_eq!(named(&[("lever/src", "Service")]), [OUTER, INNER]);
        assert_eq!(named(&[("lever/src/service", "Service")]), [INNER]);
        assert_eq!(named(&[("lever/src/service/deep", "Service")]), [OUTER]);
        assert_eq!(
            named(&[("lever/src/service", "Service"), ("lever/src/service/deep", "Service")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_file_of_a_nested_directory_may_not_start_naming_a_field_another_file_there_names() {
        let extends = |name: &str, field: &str| {
            format!("impl State {{\n    fn {name}(&mut self) {{ self.{field}.clear(); }}\n}}\n")
        };
        let (answer, prompt, queue, timer) = (
            extends("answer", "asks"),
            extends("prompt", "asks"),
            extends("queue", "seat"),
            extends("timer", "seat"),
        );
        let files = [
            (
                "compositor/src/main.rs",
                "mod ask;\nmod state;\npub struct State {\n    asks: Vec<Ask>,\n    seat: Seat,\n}\n",
            ),
            (
                "compositor/src/state.rs",
                "impl State {\n    fn new() -> Self { Self::empty() }\n}\n",
            ),
            (
                "compositor/src/ask/mod.rs",
                "mod answer;\nmod prompt;\nmod queue;\nmod timer;\n",
            ),
            ("compositor/src/ask/answer.rs", answer.as_str()),
            ("compositor/src/ask/prompt.rs", prompt.as_str()),
            ("compositor/src/ask/queue.rs", queue.as_str()),
            ("compositor/src/ask/timer.rs", timer.as_str()),
        ];
        let rows = |files: &[(&str, &str)], reach: &[(&str, &str)]| -> Vec<(String, String, String, String)> {
            let crates = read_crates(&[("compositor/src".to_owned(), sources(files))]);
            let (users, missing) = field_users(&crates, reach);
            assert_eq!(missing, Vec::<String>::new());
            users.into_iter().collect()
        };
        let row = |dir: &str, field: &str, module: &str| {
            (dir.to_owned(), "State".to_owned(), field.to_owned(), module.to_owned())
        };
        let outer = [("compositor/src", "State")];
        let both = [("compositor/src", "State"), ("compositor/src/ask", "State")];
        assert_eq!(
            rows(&files, &outer),
            [
                row("compositor/src", "asks", "ask"),
                row("compositor/src", "seat", "ask")
            ]
        );

        let mut reaches = files;
        let reaching = format!("{}{}", timer, extends("expire", "asks"));
        reaches[6].1 = reaching.as_str();
        assert_eq!(
            rows(&reaches, &outer),
            rows(&files, &outer),
            "the rows of the directory above name the folder, and stay as they were"
        );

        let listed = rows(&files, &both);
        assert_eq!(
            listed,
            [
                row("compositor/src", "asks", "ask"),
                row("compositor/src", "seat", "ask"),
                row("compositor/src/ask", "asks", "answer"),
                row("compositor/src/ask", "asks", "prompt"),
                row("compositor/src/ask", "seat", "queue"),
                row("compositor/src/ask", "seat", "timer"),
            ]
        );
        let listed: Vec<(&str, &str, &str, &str)> = listed
            .iter()
            .map(|(dir, type_name, field, module)| (dir.as_str(), type_name.as_str(), field.as_str(), module.as_str()))
            .collect();
        let crates = read_crates(&[("compositor/src".to_owned(), sources(&reaches))]);
        assert_eq!(
            unlisted_reach_errors(&crates, &outer),
            [
                "compositor/src/ask: `State` has `impl` blocks in 4 of the modules directly inside, and FIELD_REACH does not name it there: add `(\"compositor/src/ask\", \"State\")` to FIELD_REACH in xtask/src/structs.rs, then print xtask/src/field_users.rs again with `cargo run -p xtask -- fields`"
            ]
        );
        assert_eq!(unlisted_reach_errors(&crates, &both), Vec::<String>::new());
        let (users, _) = field_users(&crates, &both);
        assert_eq!(
            field_reach_errors(&users, &listed),
            [
                "compositor/src/ask/timer: names `asks` of `State`, and FIELD_USERS has no `(\"compositor/src/ask\", \"State\", \"asks\", \"timer\")`: a module may not start reaching into a field of `State`; call a method of a module that keeps `asks`"
            ]
        );
    }

    #[test]
    fn a_struct_written_with_generics_or_a_where_clause_has_its_fields_read() {
        let fields = |source: &str, name: &str| struct_fields(&crate::source::code_tokens(source), name);
        assert_eq!(fields("struct Queue {\n    items: Vec<u8>,\n}\n", "Queue"), ["items"]);
        assert_eq!(
            fields(
                "pub struct Queue<'a, T: Into<Vec<u8>>, const N: usize = 4> {\n    items: &'a [T; N],\n    pub(crate) wake: Box<dyn Fn(u8) -> bool>,\n}\n",
                "Queue"
            ),
            ["items", "wake"]
        );
        assert_eq!(
            fields(
                "struct Queue<T, F = fn(u8) -> u8>\nwhere\n    T: Iterator<Item = (u8, u8)>,\n    F: Fn(&T) -> Option<[u8; 2]>,\n{\n    items: T,\n    each: F,\n}\n",
                "Queue"
            ),
            ["items", "each"]
        );
        assert_eq!(
            fields(
                "struct Queue<T>(Vec<T>) where T: Send;\nstruct Other { items: u8 }\n",
                "Queue"
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            fields("struct Queue;\nstruct Other { items: u8 }\n", "Queue"),
            Vec::<String>::new()
        );
        assert_eq!(
            fields("struct QueueOf<T> { items: T }\n", "Queue"),
            Vec::<String>::new()
        );
        assert_eq!(
            fields(
                "fn hold(queue: &dyn Any) { struct Queue; }\nstruct Queue<T> { items: T }\n",
                "Queue"
            ),
            ["items"]
        );

        let extends =
            |name: &str| format!("impl<T: Send> Queue<T> {{\n    fn {name}(&mut self) {{ self.items.clear(); }}\n}}\n");
        let (push, pop, drain, wake) = (extends("push"), extends("pop"), extends("drain"), extends("wake"));
        let files = [
            (
                "lever/src/queue/mod.rs",
                "mod push;\nmod pop;\nmod drain;\nmod wake;\npub struct Queue<T: Send>\nwhere\n    T: Clone,\n{\n    items: Vec<T>,\n    wake: u8,\n}\n",
            ),
            ("lever/src/queue/push.rs", push.as_str()),
            ("lever/src/queue/pop.rs", pop.as_str()),
            ("lever/src/queue/drain.rs", drain.as_str()),
            ("lever/src/queue/wake.rs", wake.as_str()),
        ];
        let crates = read_crates(&[("lever/src".to_owned(), sources(&files))]);
        let errors = unlisted_reach_errors(&crates, &[]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("lever/src/queue: `Queue` has `impl` blocks in 4 of the modules directly inside"),
            "{errors:?}"
        );
        let (users, missing) = field_users(&crates, &[("lever/src/queue", "Queue")]);
        assert_eq!(missing, Vec::<String>::new());
        let users: Vec<String> = users
            .iter()
            .map(|(_, _, field, module)| format!("{field} {module}"))
            .collect();
        assert_eq!(users, ["items drain", "items pop", "items push", "items wake"]);
    }

    fn reach(files: &[(&str, &str)], listed: &[(&str, &str)]) -> Vec<String> {
        let listed: Vec<(&str, &str, &str, &str)> = listed
            .iter()
            .map(|&(field, module)| ("lever/src/service", "Service", field, module))
            .collect();
        let crates = read_crates(&[("lever/src".to_owned(), sources(files))]);
        let (users, missing) = field_users(&crates, &[("lever/src/service", "Service")]);
        assert_eq!(missing, Vec::<String>::new());
        field_reach_errors(&users, &listed)
    }

    #[test]
    fn a_module_may_not_start_naming_a_field_of_the_struct() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                concat!(
                    "impl Service {\n",
                    "    fn enqueue(&mut self) { self.turns.insert(key, turn); let store = &self.store; self.titles(); self.wake.call(); }\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "impl Service {\n    fn next_turn(&mut self) { self.unknown = 1; service.store.open(); }\n",
                    "    #[cfg(test)]\n    fn seeded(&mut self) { self.store.seed(); }\n}\n",
                    "impl Turn {\n    fn end(&mut self) { self.store.close(); }\n}\n",
                    "#[cfg(test)]\nmod tests {\n    impl super::Service {\n        fn again(&mut self) { self.turns.clear(); }\n    }\n}\n",
                ),
            ),
            (
                "lever/src/service/checks.rs",
                "impl Service {\n    fn check(&mut self) { self.store.close(); self.titles.clear(); }\n}\n",
            ),
        ];
        let listed = [
            ("turns", "mod"),
            ("store", "queue"),
            ("turns", "queue"),
            ("wake", "queue"),
        ];
        assert_eq!(reach(&files, &listed), Vec::<String>::new());

        assert_eq!(
            reach(&files, &listed[..3]),
            [
                "lever/src/service/queue: names `wake` of `Service`, and FIELD_USERS has no `(\"lever/src/service\", \"Service\", \"wake\", \"queue\")`: a module may not start reaching into a field of `Service`; call a method of a module that keeps `wake`"
            ]
        );
    }

    fn named(files: &[(&str, &str)]) -> Vec<String> {
        let crates = read_crates(&[("lever/src".to_owned(), sources(files))]);
        let (users, _) = field_users(&crates, &[("lever/src/service", "Service")]);
        users
            .into_iter()
            .map(|(_, _, field, module)| format!("{field} in {module}"))
            .collect()
    }

    #[test]
    fn a_parameter_written_with_the_struct_names_its_fields_as_self_does() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                concat!(
                    "use super::Service;\n",
                    "pub(super) fn drain(service: &mut Service, limit: usize) { service.turns.clear(); other.store.open(); other.service.wake.call(); }\n",
                    "fn owned<'a, T: Into<u8>>(mut service: Service, extra: &'a T) -> Store { service.store }\n",
                ),
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "struct Turn;\n",
                    "impl Turn {\n",
                    "    fn end(&mut self, service: &mut super::Service) { self.store.close(); service.titles.clear(); }\n",
                    "}\n",
                    "trait Draw {\n",
                    "    fn draw<'a>(&self, service: &'a crate::service::Service) -> bool { service.wake.is_some() }\n",
                    "    fn drawn(&self, service: &Service) -> bool;\n",
                    "}\n",
                    "fn stray(found: Option<&Other>) { if let Some(service) = found { service.turns.len(); } }\n",
                ),
            ),
            (
                "lever/src/service/titles.rs",
                concat!(
                    "fn later(run: impl FnOnce(Box<dyn Fn(&mut Service, u32)>)) {\n",
                    "    run(Box::new(move |service: &mut Service, reason: u32| {\n",
                    "        service.store.close(reason);\n",
                    "        if let Some(turn) = service.turns.get(&reason) { turn.titles.len(); }\n",
                    "    }));\n",
                    "}\n",
                ),
            ),
            ("lever/src/service/shares/mod.rs", "mod attach;\n"),
            (
                "lever/src/service/shares/attach.rs",
                concat!(
                    "use crate::service;\n",
                    "pub(super) fn attach(known: &service::Service) -> usize { each(|turn| turn.store); known.titles.len() }\n",
                ),
            ),
            (
                "lever/src/service/waits.rs",
                concat!(
                    "impl Service {\n",
                    "    fn refuse(&mut self) { let refuse = |this: &mut Self, why: &str| this.wake.call(why); refuse(self, \"no\"); }\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/checks.rs",
                "fn seeded(service: &mut Service) { service.store.seed(); service.titles.clear(); }\n",
            ),
            (
                "lever/src/service/slots.rs",
                concat!(
                    "struct Holder {\n    service: Service,\n}\n",
                    "impl Holder {\n",
                    "    fn hold(&self, service: &Other, turns: &serde_json::Service) { service.store; self.service.wake; turns.turns; }\n",
                    "}\n",
                    "fn loose(service: &dyn Any, store: impl Fn(&Service), titles: Option<&Service>) { service.store; titles.titles; }\n",
                    "fn each_one() { each(|service| service.titles); let _ = \"service: &Service| service.wake\"; }\n",
                    "fn split(Service { store, turns, .. }: &Service) -> usize { store.titles.len() + turns.wake }\n",
                    "#[cfg(test)]\nmod tests {\n    fn seeded(service: &Service) { service.wake.call(); }\n}\n",
                ),
            ),
        ];
        assert_eq!(
            named(&files),
            [
                "store in queue",
                "store in titles",
                "titles in shares",
                "titles in turns",
                "turns in mod",
                "turns in queue",
                "turns in titles",
                "wake in turns",
                "wake in waits",
            ]
        );
    }

    #[test]
    fn a_name_is_the_struct_from_where_it_is_bound_to_the_end_of_what_binds_it() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                concat!(
                    "impl Service {\n",
                    "    fn enqueue(&mut self) {\n",
                    "        let service = self;\n",
                    "        service.store.open();\n",
                    "        let mut again = &mut *service;\n",
                    "        again.turns.clear();\n",
                    "        let service = Other::new();\n",
                    "        service.titles.clear();\n",
                    "    }\n",
                    "    fn typed(&self) { let known: &Service = pick(); known.wake.call(); }\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "fn first(service: &Service) { for at in 0..service.turns.len() { skip(at); } }\n",
                    "fn second(service: &Other) -> usize { service.store.len() }\n",
                    "fn third(service: &Service) -> usize {\n",
                    "    let service = service.titles.len();\n",
                    "    service.wake + each(|service| service.store)\n",
                    "}\n",
                    "fn fourth(service: &Service) -> usize {\n",
                    "    let count = each(|service: &Other| service.store, service.wake.len());\n",
                    "    { let service = count; service.store; }\n",
                    "    if let Some(found) = find(|turn| service.store.is(turn)) { found.titles; }\n",
                    "    count\n",
                    "}\n",
                ),
            ),
            (
                "lever/src/service/slots.rs",
                concat!(
                    "fn fifth(matched: char, service: &Service) -> bool {\n",
                    "    matches!(matched, 'a' | 'b')\n",
                    "        || match matched { 'c' | 'd' => service.wake.is(), 'e' | 'f' => service.store.is_empty(), _ => false }\n",
                    "}\n",
                    "fn sized() -> usize { each(|service: &Service| -> usize { service.titles.len() }) }\n",
                    "fn paired() { each(|service: &Service| pair::<u8, u16>(service.turns.len()), 1); }\n",
                ),
            ),
            (
                "lever/src/service/titles.rs",
                concat!(
                    "fn bits(service: &Service) -> u8 { service.store.bits() | service.turns.bits() | service.wake.bits() }\n",
                    "fn loose(found: Option<&Other>) { if let Some(service) = found { service.titles.len(); } }\n",
                ),
            ),
            (
                "lever/src/service/shares.rs",
                "fn more(service: &Service, mask: u8) -> u8 { mask | service.titles | service.wake }\n",
            ),
        ];
        assert_eq!(
            named(&files),
            [
                "store in queue",
                "store in slots",
                "store in titles",
                "store in turns",
                "titles in shares",
                "titles in slots",
                "titles in turns",
                "turns in mod",
                "turns in queue",
                "turns in slots",
                "turns in titles",
                "turns in turns",
                "wake in queue",
                "wake in shares",
                "wake in slots",
                "wake in titles",
                "wake in turns",
            ]
        );
    }

    #[test]
    fn a_module_that_no_longer_names_a_field_leaves_the_list() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.turns.clear(); }\n}\n",
            ),
        ];
        assert_eq!(
            reach(&files, &[("store", "queue"), ("turns", "mod"), ("turns", "queue")]),
            [
                "xtask/src/field_users.rs: remove `(\"lever/src/service\", \"Service\", \"store\", \"queue\"),`: `lever/src/service/queue` no longer names `store` of `Service`",
                "xtask/src/field_users.rs: `cargo run -p xtask -- fields --prune` removes the row it no longer needs",
            ]
        );
        let errors = reach(
            &files,
            &[
                ("store", "queue"),
                ("turns", "mod"),
                ("turns", "queue"),
                ("turns", "titles"),
                ("gone", "queue"),
            ],
        );
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(
            errors[3].ends_with("removes the 3 rows it no longer needs"),
            "{errors:?}"
        );
    }

    #[test]
    fn each_struct_named_for_its_fields_has_rows_of_its_own() {
        let crates = [
            (
                "lever/src".to_owned(),
                sources(&[
                    DECLARED,
                    (
                        "lever/src/service/queue.rs",
                        "impl Service {\n    fn enqueue(&mut self) { self.turns.clear(); }\n}\n",
                    ),
                    (
                        "lever/src/store.rs",
                        "pub struct Store {\n    turns: u8,\n}\nimpl Store {\n    fn open(&self) { self.turns; }\n}\n",
                    ),
                ]),
            ),
            (
                "compositor/src".to_owned(),
                sources(&[
                    ("compositor/src/lib.rs", "mod state;\nmod seat;\nmod queue;\n"),
                    (
                        "compositor/src/state.rs",
                        "pub struct State {\n    pub(crate) clients: Clients,\n    turns: u8,\n}\nimpl State {\n    fn new(&self) { self.clients.len(); }\n}\n",
                    ),
                    (
                        "compositor/src/seat/mod.rs",
                        "mod focus;\nstruct Seat {\n    clients: u8,\n}\nimpl Seat {\n    fn count(&self) { self.clients; }\n}\n",
                    ),
                    (
                        "compositor/src/seat/focus.rs",
                        "impl State {\n    fn focus(&mut self) { self.turns += 1; self.store; }\n}\n",
                    ),
                    (
                        "compositor/src/queue.rs",
                        "fn drain(state: &mut State) { state.clients.clear(); }\n",
                    ),
                ]),
            ),
        ];
        let crates = read_crates(&crates);
        let reach = [("compositor/src", "State"), ("lever/src/service", "Service")];
        let (users, missing) = field_users(&crates, &reach);
        assert_eq!(missing, Vec::<String>::new());
        let rows = [
            ("compositor/src", "State", "clients", "queue"),
            ("compositor/src", "State", "clients", "state"),
            ("compositor/src", "State", "turns", "seat"),
            ("lever/src/service", "Service", "turns", "queue"),
            ("lever/src/service", "Service", "turns", "mod"),
        ];
        assert_eq!(field_reach_errors(&users, &rows), Vec::<String>::new());

        assert_eq!(
            field_reach_errors(
                &users,
                &[
                    rows[0],
                    rows[1],
                    rows[3],
                    rows[4],
                    ("compositor/src", "State", "turns", "queue"),
                    ("lever/src/store", "Store", "turns", "store")
                ]
            ),
            [
                "compositor/src/seat: names `turns` of `State`, and FIELD_USERS has no `(\"compositor/src\", \"State\", \"turns\", \"seat\")`: a module may not start reaching into a field of `State`; call a method of a module that keeps `turns`",
                "xtask/src/field_users.rs: remove `(\"compositor/src\", \"State\", \"turns\", \"queue\"),`: `compositor/src/queue` no longer names `turns` of `State`",
                "xtask/src/field_users.rs: remove `(\"lever/src/store\", \"Store\", \"turns\", \"store\"),`: `lever/src/store/store` no longer names `turns` of `Store`",
                "xtask/src/field_users.rs: `cargo run -p xtask -- fields --prune` removes the 2 rows it no longer needs",
            ]
        );

        let (users, missing) = field_users(
            &crates,
            &[("compositor/src", "Output"), ("lever/src/service", "Service")],
        );
        assert_eq!(
            missing,
            [
                "FIELD_REACH names `Output` in `compositor/src`, but no module directly inside it names a field of a struct of that name: remove the entry"
            ]
        );
        assert_eq!(users.len(), 2, "{users:?}");
    }

    #[test]
    fn a_table_is_printed_as_the_file_that_holds_it() {
        let rows: FieldRows = [
            ("lever/src/service", "Service", "turns", "queue"),
            ("lever/src/service", "Service", "store", "turns"),
            ("compositor/src", "State", "clients", "seat"),
            (
                "apps/shell/src/agent/controller",
                "AgentController",
                "stop_unconfirmed",
                "reconcile",
            ),
        ]
        .iter()
        .map(|&(dir, type_name, field, module)| {
            (
                dir.to_owned(),
                type_name.to_owned(),
                field.to_owned(),
                module.to_owned(),
            )
        })
        .collect();
        let source = fields_source(&rows);
        assert!(source.starts_with("// SPDX-License-Identifier: MIT\n//! "), "{source}");
        assert!(
            source.ends_with(concat!(
                "#[rustfmt::skip]\n",
                "pub(crate) const FIELD_USERS: &[(&str, &str, &str, &str)] = &[\n",
                "    (\"apps/shell/src/agent/controller\", \"AgentController\", \"stop_unconfirmed\", \"reconcile\"),\n",
                "    (\"compositor/src\", \"State\", \"clients\", \"seat\"),\n",
                "    (\"lever/src/service\", \"Service\", \"store\", \"turns\"),\n",
                "    (\"lever/src/service\", \"Service\", \"turns\", \"queue\"),\n",
                "];\n",
            )),
            "{source}"
        );
        assert!(
            fields_source(&FieldRows::new())
                .ends_with("pub(crate) const FIELD_USERS: &[(&str, &str, &str, &str)] = &[];\n"),
            "{}",
            fields_source(&FieldRows::new())
        );
        assert!(
            knots_source(&KnotRows::new())
                .ends_with("#[rustfmt::skip]\npub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = &[];\n"),
            "{}",
            knots_source(&KnotRows::new())
        );
        let knots: KnotRows = [
            ("lever/src/store", "Store", "turns"),
            ("lever/src/service", "Service", "queue"),
        ]
        .iter()
        .map(|&(dir, type_name, module)| (dir.to_owned(), type_name.to_owned(), module.to_owned()))
        .collect();
        assert!(
            knots_source(&knots).ends_with(
                "= &[\n    (\"lever/src/service\", \"Service\", \"queue\"),\n    (\"lever/src/store\", \"Store\", \"turns\"),\n];\n"
            ),
            "{}",
            knots_source(&knots)
        );
    }

    #[test]
    fn a_stated_field_user_ceiling_holds_at_the_exact_row_count() {
        let rows = [
            ("compositor/src", "State", "clients", "queue"),
            ("compositor/src", "State", "clients", "state"),
            ("compositor/src", "State", "turns", "seat"),
            ("lever/src/service", "Service", "turns", "mod"),
            ("lever/src/service", "Service", "turns", "queue"),
        ];
        assert_eq!(
            field_ceiling_errors(
                &rows,
                &[("compositor/src", "State", 3), ("lever/src/service", "Service", 2)]
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            field_ceiling_errors(
                &rows,
                &[("compositor/src", "State", 2), ("lever/src/service", "Service", 4)]
            ),
            [
                "xtask/src/field_users.rs: `State` in `compositor/src` has 3 rows, above its FIELD_REACH_CEILINGS ceiling of 2",
                "FIELD_REACH_CEILINGS sets `Service` in `lever/src/service` to 4, but xtask/src/field_users.rs has only 2 rows now: lower the ceiling in xtask/src/structs.rs to 2",
            ]
        );
    }
}
