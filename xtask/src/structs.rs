// SPDX-License-Identifier: MIT
//! Types that the modules of one directory extend with `impl` blocks: the
//! calls between those blocks, which no path shows, and how many modules
//! reach into each field of a struct built that way.

use std::{
    collections::{BTreeMap, BTreeSet},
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
/// directory extend.
const FIELD_REACH: &[(&str, &str)] = &[("compositor/src", "State"), ("lever/src/service", "Service")];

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
            let shared: Vec<SharedType> = crates
                .iter()
                .flat_map(|(src_dir, files)| shared_types(src_dir, files))
                .collect();
            errors.extend(struct_knot_errors(&shared, SHARED_STRUCT_KNOTS));
            let (users, missing) = field_users(&crates, FIELD_REACH);
            errors.extend(missing);
            errors.extend(field_reach_errors(&users, FIELD_USERS));
        }
        Err(err) => errors.push(err),
    }
}

/// One line for each type the modules of a directory share: where it is, how
/// many modules hold `impl` blocks of it, and how many of those are on a
/// cycle of calls.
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
                found.modules.len(),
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
            let (mut rows, _) = field_users(&crate_sources(repo_root, member_manifests)?, FIELD_REACH);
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
        "//! The modules on a cycle of calls between the `impl` blocks of a type they\n",
        "//! share. `cargo run -p xtask -- knots` prints this file from the code.\n",
        "\n",
        "/// A module directory of a workspace crate, a type with `impl` blocks in two\n",
        "/// or more of the modules directly inside it, and one of those modules\n",
        "/// whose `impl` blocks of the type are on a cycle of calls with another\n",
        "/// module's, each spelled `self.method(…)`, `Self::method(…)`, or\n",
        "/// `Type::method(…)`. A module not here may not join such a cycle, and one\n",
        "/// that has left every cycle must leave, which\n",
        "/// `cargo run -p xtask -- knots --prune` does.\n",
        "pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = ",
    )
    .to_owned();
    if rows.is_empty() {
        source.push_str("&[];\n");
        return source;
    }
    source.push_str("&[\n");
    for (dir, type_name, module) in rows {
        source.push_str(&format!("    (\"{dir}\", \"{type_name}\", \"{module}\"),\n"));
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
        "/// a module directly inside the directory whose `impl` blocks of the struct\n",
        "/// name the field as `self.<field>` outside tests. A module not here for a\n",
        "/// field may not start naming it, and one that no longer names it must\n",
        "/// leave, which `cargo run -p xtask -- fields --prune` does.\n",
        "pub(crate) const FIELD_USERS: &[(&str, &str, &str, &str)] = ",
    )
    .to_owned();
    if rows.is_empty() {
        source.push_str("&[];\n");
        return source;
    }
    source.push_str("&[\n");
    for (dir, type_name, field, module) in rows {
        source.push_str(&format!(
            "    (\"{dir}\", \"{type_name}\", \"{field}\", \"{module}\"),\n"
        ));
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

/// The module directly inside `dir` that the file at `path` is part of.
/// The directory's own file is part of none.
fn module_inside<'a>(dir: &str, path: &'a str) -> Option<&'a str> {
    let inside = path.strip_prefix(dir)?.strip_prefix('/')?;
    match inside.split_once('/') {
        Some((module, _)) => Some(module),
        None => inside
            .strip_suffix(".rs")
            .filter(|stem| !matches!(*stem, "mod" | "lib" | "main")),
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

/// What the `impl` blocks of one type hold in one module, outside tests.
#[derive(Debug, Default)]
struct ImplBlocks {
    defines: BTreeSet<String>,
    calls: BTreeSet<String>,
    names: BTreeSet<String>,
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

/// Each `impl` block among `tokens`, its own or a trait's, as the name of
/// the type it is of and its body.
fn impl_bodies(tokens: &[Token]) -> Vec<(&str, &[Token])> {
    let mut bodies = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !spells(&tokens[i..], &["impl"]) || !opens_an_item(tokens, i) {
            i += 1;
            continue;
        }
        let Some(open) = tokens[i..]
            .iter()
            .position(|token| matches!(token, Token::Punct('{' | ';')))
            .map(|offset| i + offset)
        else {
            break;
        };
        if tokens[open] == Token::Punct('{')
            && let Some(type_name) = implemented_type(&tokens[i + 1..open])
        {
            let end = group_end(tokens, open);
            bodies.push((type_name, &tokens[open + 1..end.saturating_sub(1).max(open + 1)]));
            i = end;
        } else {
            i = open + 1;
        }
    }
    bodies
}

/// What one `impl` block of `type_name` defines, calls, and names on `self`.
/// A call is spelled `self.method(…)`, `Self::method(…)`, or
/// `type_name::method(…)`.
fn read_impl_body(type_name: &str, body: &[Token], found: &mut ImplBlocks) {
    let mut depth = 0_usize;
    for (index, token) in body.iter().enumerate() {
        match token {
            Token::Punct('{') => depth += 1,
            Token::Punct('}') => depth = depth.saturating_sub(1),
            Token::Ident(word) if word == "fn" && depth == 0 => {
                if let Some(Token::Ident(name)) = body.get(index + 1) {
                    found.defines.insert(name.clone());
                }
            }
            Token::Ident(word) if word == "self" => {
                if let [Token::Punct('.'), Token::Ident(name), after, ..] = &body[index + 1..] {
                    if *after == Token::Punct('(') {
                        found.calls.insert(name.clone());
                    } else {
                        found.names.insert(name.clone());
                    }
                }
            }
            Token::Ident(word) if word == "Self" || word == type_name => {
                if let [Token::PathSep, Token::Ident(name), Token::Punct('('), ..] = &body[index + 1..] {
                    found.calls.insert(name.clone());
                }
            }
            _ => {}
        }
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

/// The file that declares the type a file names as `type_name` and declares
/// none of that name itself, among the files of its crate that declare one:
/// the one its `use` of the name leads to, or, where it has none, the only
/// one there is. `here` is the path of the file's module, and `code` its
/// tokens.
fn declaring_file<'a>(
    here: &[String],
    code: &[Token],
    type_name: &str,
    declarations: &[Declaration<'a>],
) -> Option<&'a str> {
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

/// For `src_dir` and each directory under it, and for each type the crate
/// declares, what the type's `impl` blocks hold in each module directly
/// inside the directory. Two types of one name are told apart by the file
/// that declares each: a block in a file that declares the name is of that
/// file's type, and any other is of the type [`declaring_file`] finds. A
/// block of a type from another crate, or of one no file can be found for,
/// is left out.
fn impls_by_directory(
    src_dir: &str,
    files: &[(String, String)],
) -> BTreeMap<TypeInDirectory, BTreeMap<String, ImplBlocks>> {
    let files = read_code(files);
    let mut declarations: BTreeMap<&str, Vec<Declaration<'_>>> = BTreeMap::new();
    for file in files.iter().filter(|file| !file.test_only) {
        for type_name in declared_types(&file.code) {
            declarations
                .entry(type_name)
                .or_default()
                .push((module_path(src_dir, file.path), file.path.as_str()));
        }
    }
    let mut found: BTreeMap<TypeInDirectory, BTreeMap<String, ImplBlocks>> = BTreeMap::new();
    for file in files.iter().filter(|file| !file.test_only) {
        let here = module_path(src_dir, file.path);
        for (type_name, body) in impl_bodies(&file.code) {
            let Some(declared) = declarations.get(type_name) else {
                continue;
            };
            let own = declared.iter().find(|(_, path)| *path == file.path.as_str());
            let Some(declared_in) = own
                .map(|&(_, path)| path)
                .or_else(|| declaring_file(&here, &file.code, type_name, declared))
            else {
                continue;
            };
            for dir in directories_above(src_dir, file.path) {
                let Some(module) = module_inside(dir, file.path) else {
                    continue;
                };
                let blocks = found
                    .entry((dir.to_owned(), type_name.to_owned(), declared_in.to_owned()))
                    .or_default()
                    .entry(module.to_owned())
                    .or_default();
                read_impl_body(type_name, body, blocks);
            }
        }
    }
    found
}

/// A type with `impl` blocks, its own or a trait's, in two or more of the
/// modules directly inside one directory. A method one module defines in
/// such a block and another calls on the type is a dependency between the
/// two that the check of module cycles cannot see, so it is found here.
struct SharedType {
    dir: String,
    type_name: String,
    modules: BTreeMap<String, ImplBlocks>,
}

/// Every type the modules of one crate share, at each directory of its
/// sources.
fn shared_types(src_dir: &str, files: &[(String, String)]) -> Vec<SharedType> {
    impls_by_directory(src_dir, files)
        .into_iter()
        .filter(|(_, modules)| modules.len() > 1)
        .map(|((dir, type_name, _), modules)| SharedType {
            dir,
            type_name,
            modules,
        })
        .collect()
}

/// An edge from a module to another whose method it calls. A name two
/// modules define is no edge.
fn struct_call_graph(blocks: &BTreeMap<String, ImplBlocks>) -> ModuleGraph {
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
                "{dir}: `{module}` may not join a cycle of calls between `impl {type_name}` blocks: {}{more}",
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
            "{KNOTS_FILE}: remove `(\"{dir}\", \"{type_name}\", \"{module}\"),`: the `impl {type_name}` blocks of `{dir}/{module}` are on no cycle of calls now"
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
/// with each module directly inside the directory whose `impl` blocks of the
/// struct name the field as `self.<field>`; and an error for each entry of
/// `reach` that no module directly inside its directory extends.
fn field_users(crates: &[(String, Sources)], reach: &[(&str, &str)]) -> (FieldRows, Vec<String>) {
    let mut users = FieldRows::new();
    let mut missing = Vec::new();
    for &(dir, type_name) in reach {
        let before = users.len();
        let inside =
            |src_dir: &str| dir == src_dir || dir.strip_prefix(src_dir).is_some_and(|rest| rest.starts_with('/'));
        for (src_dir, files) in crates.iter().filter(|(src_dir, _)| inside(src_dir)) {
            let code = read_code(files);
            for ((in_dir, named, declared_in), blocks) in impls_by_directory(src_dir, files) {
                if in_dir != dir || named != type_name {
                    continue;
                }
                let fields: BTreeSet<String> = code
                    .iter()
                    .filter(|file| *file.path == declared_in)
                    .flat_map(|file| struct_fields(&file.code, type_name))
                    .collect();
                for (module, found) in blocks {
                    for field in fields.intersection(&found.names) {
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

fn struct_fields(tokens: &[Token], type_name: &str) -> Vec<String> {
    let Some(open) = (0..tokens.len()).find(|&index| spells(&tokens[index..], &["struct", type_name, "{"])) else {
        return Vec::new();
    };
    let body = &tokens[open + 3..group_end(tokens, open + 2).saturating_sub(1).max(open + 3)];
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
            "{dir}/{module}: names `self.{field}`, and FIELD_USERS has no `(\"{dir}\", \"{type_name}\", \"{field}\", \"{module}\")`: a module may not start reaching into a field of `{type_name}`; call a method of a module that keeps `{field}`"
        ));
    }
    let gone: Vec<_> = listed.difference(&users).collect();
    for (dir, type_name, field, module) in &gone {
        errors.push(format!(
            "{FIELDS_FILE}: remove `(\"{dir}\", \"{type_name}\", \"{field}\", \"{module}\"),`: `{dir}/{module}` no longer names `self.{field}`"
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
                let modules: Vec<&str> = found.modules.keys().map(String::as_str).collect();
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
                "lever/src/service: `queue` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue",
                "lever/src/service: `turns` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue",
            ]
        );
        assert_eq!(
            knots(&files, &["queue"]),
            [
                "lever/src/service: `turns` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue"
            ]
        );
        assert_eq!(knots(&files, &["queue", "turns"]), Vec::<String>::new());
        assert_eq!(
            knots(&files, &["queue", "titles", "turns"]),
            [
                "xtask/src/struct_knots.rs: remove `(\"lever/src/service\", \"Service\", \"titles\"),`: the `impl Service` blocks of `lever/src/service/titles` are on no cycle of calls now",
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
        assert_eq!(shared(&files), ["lever/src/store Store: threads turns"]);
        assert_eq!(
            struct_knot_errors(&shared_types("lever/src", &sources(&files)), &[]),
            [
                "lever/src/store: `threads` may not join a cycle of calls between `impl Store` blocks: threads -> turns -> threads",
                "lever/src/store: `turns` may not join a cycle of calls between `impl Store` blocks: threads -> turns -> threads",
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
                "lever/src: `channel` may not join a cycle of calls between `impl Effects` blocks: channel -> service -> channel",
                "lever/src: `service` may not join a cycle of calls between `impl Effects` blocks: channel -> service -> channel",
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
                "lever/src: `c` may not join a cycle of calls between `impl Queue` blocks: a -> c -> a",
                "xtask/src/struct_knots.rs: remove `(\"lever/src\", \"Store\", \"a\"),`: the `impl Store` blocks of `lever/src/a` are on no cycle of calls now",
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
                "lever/src/service: `queue` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue",
                "lever/src/service: `shares` may not join a cycle of calls between `impl Service` blocks: shares -> titles -> shares",
                "lever/src/service: `titles` may not join a cycle of calls between `impl Service` blocks: shares -> titles -> shares",
                "lever/src/service: `turns` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue",
            ]
        );
    }

    #[test]
    fn a_call_spelled_with_the_name_of_the_type_is_a_call() {
        let files = [
            DECLARED,
            (
                "lever/src/service/queue.rs",
                "impl Service {\n    fn enqueue(&mut self) { self.next_turn(); }\n}\n",
            ),
            (
                "lever/src/service/turns.rs",
                concat!(
                    "impl Service {\n    fn next_turn(&mut self) { super::Service::enqueue(self); }\n}\n",
                    "impl Turn {\n    fn end(&mut self, service: &mut Service) { Service::retitle(service); }\n}\n",
                    "fn free(service: &mut Service) { Service::retitle(service); }\n",
                ),
            ),
            (
                "lever/src/service/titles.rs",
                "impl Service {\n    fn retitle(&mut self) { Service::next_turn(self); Turn::end(self); }\n}\n",
            ),
        ];
        assert_eq!(
            knots(&files, &["titles"]),
            [
                "lever/src/service: `queue` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue",
                "lever/src/service: `turns` may not join a cycle of calls between `impl Service` blocks: queue -> turns -> queue",
                "xtask/src/struct_knots.rs: remove `(\"lever/src/service\", \"Service\", \"titles\"),`: the `impl Service` blocks of `lever/src/service/titles` are on no cycle of calls now",
                "xtask/src/struct_knots.rs: `cargo run -p xtask -- knots --prune` removes the row it no longer needs",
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
                "lever/src/service: `shares` may not join a cycle of calls between `impl Service` blocks: queue -> shares -> queue"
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
                "lever/src/service: `shares` may not join a cycle of calls between `impl Service` blocks: shares -> titles -> shares, and 1 more cycle"
            ]
        );
    }

    fn reach(files: &[(&str, &str)], listed: &[(&str, &str)]) -> Vec<String> {
        let listed: Vec<(&str, &str, &str, &str)> = listed
            .iter()
            .map(|&(field, module)| ("lever/src/service", "Service", field, module))
            .collect();
        let crates = [("lever/src".to_owned(), sources(files))];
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
        let listed = [("store", "queue"), ("turns", "queue"), ("wake", "queue")];
        assert_eq!(reach(&files, &listed), Vec::<String>::new());

        assert_eq!(
            reach(&files, &listed[..2]),
            [
                "lever/src/service/queue: names `self.wake`, and FIELD_USERS has no `(\"lever/src/service\", \"Service\", \"wake\", \"queue\")`: a module may not start reaching into a field of `Service`; call a method of a module that keeps `wake`"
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
            reach(&files, &[("store", "queue"), ("turns", "queue")]),
            [
                "xtask/src/field_users.rs: remove `(\"lever/src/service\", \"Service\", \"store\", \"queue\"),`: `lever/src/service/queue` no longer names `self.store`",
                "xtask/src/field_users.rs: `cargo run -p xtask -- fields --prune` removes the row it no longer needs",
            ]
        );
        let errors = reach(
            &files,
            &[
                ("store", "queue"),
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
        let reach = [("compositor/src", "State"), ("lever/src/service", "Service")];
        let (users, missing) = field_users(&crates, &reach);
        assert_eq!(missing, Vec::<String>::new());
        let rows = [
            ("compositor/src", "State", "clients", "state"),
            ("compositor/src", "State", "turns", "seat"),
            ("lever/src/service", "Service", "turns", "queue"),
        ];
        assert_eq!(field_reach_errors(&users, &rows), Vec::<String>::new());

        assert_eq!(
            field_reach_errors(
                &users,
                &[
                    rows[0],
                    rows[2],
                    ("compositor/src", "State", "turns", "queue"),
                    ("lever/src/store", "Store", "turns", "store")
                ]
            ),
            [
                "compositor/src/seat: names `self.turns`, and FIELD_USERS has no `(\"compositor/src\", \"State\", \"turns\", \"seat\")`: a module may not start reaching into a field of `State`; call a method of a module that keeps `turns`",
                "xtask/src/field_users.rs: remove `(\"compositor/src\", \"State\", \"turns\", \"queue\"),`: `compositor/src/queue` no longer names `self.turns`",
                "xtask/src/field_users.rs: remove `(\"lever/src/store\", \"Store\", \"turns\", \"store\"),`: `lever/src/store/store` no longer names `self.turns`",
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
        assert_eq!(users.len(), 1, "{users:?}");
    }

    #[test]
    fn a_table_is_printed_as_the_file_that_holds_it() {
        let rows: FieldRows = [
            ("lever/src/service", "Service", "turns", "queue"),
            ("lever/src/service", "Service", "store", "turns"),
            ("compositor/src", "State", "clients", "seat"),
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
                "pub(crate) const FIELD_USERS: &[(&str, &str, &str, &str)] = &[\n",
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
                .ends_with("pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = &[];\n"),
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
}
