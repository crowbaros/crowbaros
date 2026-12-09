// SPDX-License-Identifier: MIT
//! Cycles among the modules directly inside each module of every crate.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};

use crate::source::{
    SourceFile, Token, declared_places, group_end, module_folder, read_code, read_rust_sources, spells,
};

/// Modules directly inside one module directory that are let depend on each
/// other in cycles, and why. None is: in every crate of both workspaces, at
/// the crate root and inside every module, no module may be on a cycle. An
/// entry here would excuse the modules it names and no other, and a module
/// named that has left every cycle must leave the list, so a knot could only
/// shrink.
struct ModuleKnot {
    src_dir: &'static str,
    modules: &'static [&'static str],
    reason: &'static str,
}

const MODULE_KNOTS: &[ModuleKnot] = &[];

pub(crate) type ModuleGraph = BTreeMap<String, BTreeSet<String>>;

pub(crate) fn check_module_cycles(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut src_dirs = BTreeSet::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if !src.is_dir() {
            continue;
        }
        let src_dir = src
            .strip_prefix(repo_root)
            .unwrap_or(&src)
            .to_string_lossy()
            .replace('\\', "/");
        let mut files = Vec::new();
        match read_rust_sources(&src, &src, &mut files) {
            Ok(()) => {
                for (scope, graph) in module_graphs(&files) {
                    let dir = std::iter::once(src_dir.clone())
                        .chain(scope)
                        .collect::<Vec<_>>()
                        .join("/");
                    errors.extend(module_cycle_errors(&dir, &graph, MODULE_KNOTS));
                    src_dirs.insert(dir);
                }
            }
            Err(err) => errors.push(err),
        }
    }
    for knot in MODULE_KNOTS {
        if !src_dirs.contains(knot.src_dir) {
            errors.push(format!(
                "MODULE_KNOTS names `{}`, which is not a module directory of a workspace crate: remove the entry",
                knot.src_dir
            ));
        }
    }
}

fn module_cycle_errors(src_dir: &str, graph: &ModuleGraph, knots: &[ModuleKnot]) -> Vec<String> {
    let cycles = module_cycles(graph);
    let cyclic: BTreeSet<&str> = cycles.iter().flatten().map(String::as_str).collect();
    let knot = knots.iter().find(|knot| knot.src_dir == src_dir);
    let known: BTreeSet<&str> = knot
        .map(|knot| knot.modules.iter().copied().collect())
        .unwrap_or_default();

    let mut errors: Vec<String> = cycles
        .iter()
        .filter(|cycle| cycle.iter().any(|module| !known.contains(module.as_str())))
        .map(|cycle| {
            format!(
                "{src_dir}: modules depend on each other in a cycle: {}",
                cycle_text(cycle)
            )
        })
        .collect();
    if let Some(knot) = knot {
        for module in known.difference(&cyclic) {
            errors.push(format!(
                "{src_dir}: MODULE_KNOTS lists `{module}`, in the knot kept because \"{}\", but it is on no cycle now: remove it from the list",
                knot.reason
            ));
        }
    }
    errors
}

pub(crate) fn cycle_text(cycle: &[String]) -> String {
    let mut text = cycle.join(" -> ");
    if let Some(first) = cycle.first() {
        text.push_str(" -> ");
        text.push_str(first);
    }
    text
}

/// For the root of each target in a crate's sources and for every module
/// that has modules of its own, the graph of the modules directly inside it:
/// an edge from one to another when code outside tests anywhere under the
/// first names something under the second. The key is the module's directory
/// from the crate's `src`: for the library, or the one program of a crate
/// with no library, its root is the empty key, and the root of any other
/// program is the path of its root file. A module is named as it is
/// declared, so one declared with `#[path]` is the node its siblings name
/// and not the one its file would be.
fn module_graphs(files: &[(PathBuf, String)]) -> BTreeMap<Vec<String>, ModuleGraph> {
    let files = read_code(files);
    let places = declared_places(&files);
    let mut graphs: BTreeMap<Vec<String>, ModuleGraph> = BTreeMap::new();
    for root in target_roots(&files, &places) {
        for (scope, graph) in root_module_graphs(&root.files) {
            let key = if scope.is_empty() {
                root.root_file.clone()
            } else {
                [root.folder.clone(), scope].concat()
            };
            let merged = graphs.entry(key).or_default();
            for (module, edges) in graph {
                merged.entry(module).or_default().extend(edges);
            }
        }
    }
    graphs
}

/// One target of a crate, with a module tree of its own: there `crate::`
/// names its root and no other target's.
struct TargetRoot<'a> {
    root_file: Vec<String>,
    folder: Vec<String>,
    files: Vec<ModuleFile<'a>>,
}

struct ModuleFile<'a> {
    module: Vec<String>,
    is_module_file: bool,
    code: &'a [Token],
    test_only: bool,
}

/// Sorts a crate's sources into its targets: the library, `src/main.rs`
/// beside it with the modules that file declares, and each program under
/// `src/bin`, a file there with the directory of its name or a directory
/// with a `main.rs`. Each file is where `places` puts it.
fn target_roots<'a>(files: &'a [SourceFile<'_, PathBuf>], places: &[PathBuf]) -> Vec<TargetRoot<'a>> {
    let names = |path: &Path| -> Vec<String> {
        path.components()
            .filter_map(|part| part.as_os_str().to_str().map(str::to_owned))
            .collect()
    };
    let top = |name: &str| files.iter().find(|file| file.path.as_path() == Path::new(name));
    let declared_by = |file: Option<&'a SourceFile<'_, PathBuf>>| -> BTreeSet<&'a str> {
        file.into_iter()
            .flat_map(|file| &file.declares)
            .filter(|module| module.inside.is_empty())
            .map(|module| module.name.as_str())
            .collect()
    };
    let library = top("lib.rs");
    let program = top("main.rs").filter(|_| library.is_some());
    let (in_library, in_program) = (declared_by(library), declared_by(program));

    let mut roots: BTreeMap<Vec<String>, TargetRoot<'a>> = BTreeMap::new();
    let mut add = |root_file: Vec<String>, folder: Vec<String>, is_root: bool, file: ModuleFile<'a>| {
        let root = roots.entry(folder.clone()).or_insert_with(|| TargetRoot {
            root_file: folder.clone(),
            folder: folder.clone(),
            files: Vec::new(),
        });
        if is_root {
            root.root_file = root_file;
        }
        root.files.push(file);
    };
    for (file, place) in files.iter().zip(places) {
        let parts = names(place);
        let named_as_root = place
            .file_stem()
            .is_some_and(|stem| stem == "mod" || stem == "lib" || stem == "main");
        let module_file = |module: Vec<String>, is_module_file: bool| ModuleFile {
            module,
            is_module_file,
            code: &file.code,
            test_only: file.test_only,
        };
        if let [bin, name, inside @ ..] = parts.as_slice()
            && bin == "bin"
        {
            let name = if inside.is_empty() {
                name.trim_end_matches(".rs").to_owned()
            } else {
                name.clone()
            };
            let is_root = inside.is_empty() || matches!(inside, [main] if main == "main.rs");
            let module = names(&module_folder(&inside.iter().collect::<PathBuf>()));
            add(
                parts.clone(),
                vec![bin.clone(), name],
                is_root,
                module_file(module, is_root || named_as_root),
            );
            continue;
        }
        let module = names(&module_folder(place));
        let is_program_root = program.is_some_and(|program| std::ptr::eq(program, file));
        let of_program = is_program_root || module.first().is_some_and(|first| in_program.contains(first.as_str()));
        let of_library = !is_program_root
            && (!of_program || module.first().is_some_and(|first| in_library.contains(first.as_str())));
        if of_program {
            add(
                parts.clone(),
                vec!["main.rs".to_owned()],
                is_program_root,
                module_file(module.clone(), named_as_root),
            );
        }
        if of_library {
            add(Vec::new(), Vec::new(), false, module_file(module, named_as_root));
        }
    }
    roots
        .into_values()
        .map(|mut root| {
            if root.folder == ["main.rs"] {
                root.folder = Vec::new();
            }
            root
        })
        .collect()
}

/// The graphs of one target's module tree, each keyed by its module's path
/// from the target's root.
fn root_module_graphs(files: &[ModuleFile<'_>]) -> BTreeMap<Vec<String>, ModuleGraph> {
    let mut modules: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut parsed = Vec::new();
    for file in files {
        let (tokens, module) = (file.code, file.module.clone());
        if !module.is_empty() {
            modules.insert(module.clone());
        }
        let (inline, references) = absolute_references(tokens, &module);
        modules.extend(inline);
        parsed.push((file.is_module_file, module, tokens, references, file.test_only));
    }
    let is_scope = |scope: &[String]| scope.is_empty() || modules.contains(scope);
    let is_child = |scope: &[String], name: &str| {
        let mut child = scope.to_vec();
        child.push(name.to_owned());
        is_scope(scope) && modules.contains(&child)
    };

    let mut graphs: BTreeMap<Vec<String>, ModuleGraph> = BTreeMap::new();
    for module in &modules {
        if let Some((name, scope)) = module.split_last()
            && is_scope(scope)
        {
            graphs
                .entry(scope.to_vec())
                .or_default()
                .insert(name.clone(), BTreeSet::new());
        }
    }

    let mut exports = ModuleExports::default();
    for (_, module, tokens, _, test_only) in &parsed {
        if *test_only {
            continue;
        }
        collect_module_exports(tokens, module, &mut exports);
    }
    let resolved_exports = resolve_exported_items(&modules, &exports);

    let mut reexports: BTreeMap<Vec<String>, BTreeMap<String, String>> = BTreeMap::new();
    for (is_module_file, module, tokens, ..) in &parsed {
        let own_file = *is_module_file
            || modules
                .iter()
                .any(|other| other.len() > module.len() && other.starts_with(module));
        if !own_file {
            continue;
        }
        let scope_reexports = reexports.entry(module.clone()).or_default();
        for (target, name) in reexported_names(tokens, module, &|name| is_child(module, name)) {
            scope_reexports.insert(name, target);
        }
    }
    for (module, globs) in &exports.all_globs {
        let own_declared = exports.declared.get(module);
        let scope_reexports = reexports.entry(module.clone()).or_default();
        for raw_target in globs {
            let Some(target) = resolve_module_path(module, raw_target, &modules) else {
                continue;
            };
            if target.len() <= module.len() || !target.starts_with(module) {
                continue;
            }
            let child = &target[module.len()];
            if !is_child(module, child) {
                continue;
            }
            if let Some(names) = resolved_exports.get(&target) {
                for name in names {
                    if own_declared.is_some_and(|declared| declared.contains(name)) {
                        continue;
                    }
                    scope_reexports.entry(name.clone()).or_insert_with(|| child.clone());
                }
            }
        }
    }

    for (_, _, _, references, test_only) in &parsed {
        if *test_only {
            continue;
        }
        for (module, reference) in references {
            let shared = module
                .iter()
                .zip(reference)
                .take_while(|(ours, theirs)| ours == theirs)
                .count();
            let (Some(from), Some(named)) = (module.get(shared), reference.get(shared)) else {
                continue;
            };
            let scope = &module[..shared];
            let to = if is_child(scope, named) {
                Some(named)
            } else {
                reexports.get(scope).and_then(|names| names.get(named))
            };
            if let Some(to) = to
                && to != from
                && let Some(edges) = graphs.get_mut(scope).and_then(|graph| graph.get_mut(from))
            {
                edges.insert(to.clone());
            }
        }
    }
    graphs
}

type ModulePath = Vec<String>;

/// The modules the tokens declare with a body, and every path the code names
/// from the crate root, from itself, or from a module above it: each as the
/// module that names it and the path written out from the crate root.
/// `module` is the path of the module the tokens are the file of.
fn absolute_references(
    tokens: &[Token],
    module: &[String],
) -> (BTreeSet<ModulePath>, BTreeSet<(ModulePath, ModulePath)>) {
    let mut declared = BTreeSet::new();
    let mut found = BTreeSet::new();
    let root_names: BTreeSet<&str> = tokens
        .windows(5)
        .filter_map(|window| match window {
            [first, second, third, Token::Ident(name), Token::Punct(';')]
                if spells(&[first.clone(), second.clone(), third.clone()], &["use", "crate", "as"])
                    || spells(
                        &[first.clone(), second.clone(), third.clone()],
                        &["crate", "self", "as"],
                    ) =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    let mut braces = 0_usize;
    let mut inline_modules: Vec<(usize, String)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('{') => {
                if index >= 2
                    && spells(&tokens[index - 2..], &["mod"])
                    && let Token::Ident(name) = &tokens[index - 1]
                {
                    inline_modules.push((braces, name.clone()));
                    let mut path = module.to_vec();
                    path.extend(inline_modules.iter().map(|(_, name)| name.clone()));
                    declared.insert(path);
                }
                braces += 1;
            }
            Token::Punct('}') => {
                braces = braces.saturating_sub(1);
                if inline_modules.last().is_some_and(|(depth, _)| *depth == braces) {
                    inline_modules.pop();
                }
            }
            Token::Ident(word)
                if (matches!(word.as_str(), "crate" | "super" | "self") || root_names.contains(word.as_str()))
                    && !(index > 0 && tokens[index - 1] == Token::PathSep)
                    && tokens.get(index + 1) == Some(&Token::PathSep) =>
            {
                let mut here: Vec<String> = module.to_vec();
                here.extend(inline_modules.iter().map(|(_, name)| name.clone()));
                let mut supers = 0;
                while spells(&tokens[index + 2 * supers..], &["super", "::"]) {
                    supers += 1;
                }
                let (base, rest) = match word.as_str() {
                    "crate" => (Vec::new(), index + 2),
                    name if root_names.contains(name) => (Vec::new(), index + 2),
                    "self" => (here.clone(), index + 2),
                    _ if supers <= here.len() => (here[..here.len() - supers].to_vec(), index + 2 * supers),
                    _ => continue,
                };
                let mut paths = Vec::new();
                use_tree_imports(&tokens[rest..path_end(tokens, rest)], &[], &mut paths);
                for (path, _) in paths {
                    let mut absolute = base.clone();
                    absolute.extend(path);
                    found.insert((here.clone(), absolute));
                }
            }
            _ => {}
        }
    }
    (declared, found)
}

/// Where the path that starts at `start` ends: after its last segment, or
/// after the group of a `use` tree.
fn path_end(tokens: &[Token], start: usize) -> usize {
    let mut index = start;
    loop {
        match tokens.get(index) {
            Some(Token::Ident(_)) => index += 1,
            Some(Token::Punct('{')) => return group_end(tokens, index),
            _ => return index,
        }
        match tokens.get(index) {
            Some(Token::PathSep) => index += 1,
            Some(Token::Ident(word)) if word == "as" => return (index + 2).min(tokens.len()),
            _ => return index,
        }
    }
}

/// The names a module's own file brings in from the modules directly inside
/// it, each with the module it comes from: another module that names one of
/// them through this module depends on that one.
fn reexported_names(tokens: &[Token], module: &[String], is_child: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut reexports = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !spells(&tokens[i..], &["use"]) {
            i += 1;
            continue;
        }
        let end = tokens[i..]
            .iter()
            .position(|token| *token == Token::Punct(';'))
            .map_or(tokens.len(), |offset| i + offset);
        let mut imports = Vec::new();
        use_tree_imports(&tokens[i + 1..end], &[], &mut imports);
        for (path, name) in imports {
            let path = match path.first().map(String::as_str) {
                Some("self") => &path[1..],
                Some("crate") if path.len() > module.len() && path[1..=module.len()] == *module => {
                    &path[module.len() + 1..]
                }
                Some("crate" | "super") => continue,
                _ => &path[..],
            };
            if let [child, _, ..] = path
                && is_child(child)
            {
                reexports.push((child.clone(), name));
            }
        }
        i = end + 1;
    }
    reexports
}

/// Public items and glob `use` targets collected from one target's modules.
#[derive(Default)]
struct ModuleExports {
    /// Items declared directly in a module (any visibility).
    declared: BTreeMap<ModulePath, BTreeSet<String>>,
    /// Items declared with `pub` (any `pub` visibility) or explicitly re-exported
    /// with `pub use` in a module.
    exported: BTreeMap<ModulePath, BTreeSet<String>>,
    /// Raw paths of `pub use <path>::*;` in a module.
    pub_globs: BTreeMap<ModulePath, Vec<ModulePath>>,
    /// Raw paths of all `use <path>::*;` in a module.
    all_globs: BTreeMap<ModulePath, Vec<ModulePath>>,
}

/// Collects top-level declared items, `pub` exports, and glob `use` targets
/// from `tokens` belonging to `module` (recursing into inline `mod name { ... }`).
fn collect_module_exports(tokens: &[Token], module: &[String], exports: &mut ModuleExports) {
    let mut i = 0;
    while i < tokens.len() {
        if spells(&tokens[i..], &["#", "["]) {
            i = group_end(tokens, i + 1);
            continue;
        }
        if spells(&tokens[i..], &["#", "!", "["]) {
            i = group_end(tokens, i + 2);
            continue;
        }
        let is_pub = if spells(&tokens[i..], &["pub", "("]) {
            i = group_end(tokens, i + 1);
            true
        } else if spells(&tokens[i..], &["pub"]) {
            i += 1;
            true
        } else {
            false
        };
        let mut cursor = i;
        loop {
            match tokens.get(cursor) {
                Some(Token::Ident(word)) if matches!(word.as_str(), "default" | "async" | "unsafe") => {
                    cursor += 1;
                }
                Some(Token::Ident(word)) if word == "extern" => {
                    cursor += 1;
                    if matches!(tokens.get(cursor), Some(Token::Text(_))) {
                        cursor += 1;
                    }
                }
                Some(Token::Ident(word))
                    if word == "const"
                        && matches!(
                            tokens.get(cursor + 1),
                            Some(Token::Ident(next)) if matches!(next.as_str(), "fn" | "unsafe" | "async" | "extern")
                        ) =>
                {
                    cursor += 1;
                }
                _ => break,
            }
        }
        match tokens.get(cursor) {
            Some(Token::Ident(kw)) if matches!(kw.as_str(), "struct" | "enum" | "union" | "trait" | "type" | "fn") => {
                if let Some(Token::Ident(name)) = tokens.get(cursor + 1) {
                    exports
                        .declared
                        .entry(module.to_vec())
                        .or_default()
                        .insert(name.clone());
                    if is_pub {
                        exports
                            .exported
                            .entry(module.to_vec())
                            .or_default()
                            .insert(name.clone());
                    }
                }
                i = skip_top_level_item(tokens, cursor);
            }
            Some(Token::Ident(kw)) if kw == "const" => {
                if let Some(Token::Ident(name)) = tokens.get(cursor + 1)
                    && tokens.get(cursor + 2) == Some(&Token::Punct(':'))
                {
                    exports
                        .declared
                        .entry(module.to_vec())
                        .or_default()
                        .insert(name.clone());
                    if is_pub {
                        exports
                            .exported
                            .entry(module.to_vec())
                            .or_default()
                            .insert(name.clone());
                    }
                }
                i = skip_top_level_item(tokens, cursor);
            }
            Some(Token::Ident(kw)) if kw == "static" => {
                let name_at = if spells(&tokens[cursor + 1..], &["mut"]) {
                    cursor + 2
                } else {
                    cursor + 1
                };
                if let Some(Token::Ident(name)) = tokens.get(name_at) {
                    exports
                        .declared
                        .entry(module.to_vec())
                        .or_default()
                        .insert(name.clone());
                    if is_pub {
                        exports
                            .exported
                            .entry(module.to_vec())
                            .or_default()
                            .insert(name.clone());
                    }
                }
                i = skip_top_level_item(tokens, cursor);
            }
            Some(Token::Ident(kw)) if kw == "mod" => {
                if let Some(Token::Ident(name)) = tokens.get(cursor + 1) {
                    exports
                        .declared
                        .entry(module.to_vec())
                        .or_default()
                        .insert(name.clone());
                    if is_pub {
                        exports
                            .exported
                            .entry(module.to_vec())
                            .or_default()
                            .insert(name.clone());
                    }
                    if tokens.get(cursor + 2) == Some(&Token::Punct('{')) {
                        let end = group_end(tokens, cursor + 2);
                        let mut sub = module.to_vec();
                        sub.push(name.clone());
                        collect_module_exports(
                            &tokens[cursor + 3..end.saturating_sub(1).max(cursor + 3)],
                            &sub,
                            exports,
                        );
                        i = end;
                        continue;
                    }
                }
                i = skip_top_level_item(tokens, cursor);
            }
            Some(Token::Ident(kw)) if kw == "use" => {
                let end = tokens[cursor..]
                    .iter()
                    .position(|token| *token == Token::Punct(';'))
                    .map_or(tokens.len(), |offset| cursor + offset);
                let mut named = Vec::new();
                let mut globs = Vec::new();
                use_tree_items(&tokens[cursor + 1..end], &[], &mut named, &mut globs);
                if is_pub {
                    let exported = exports.exported.entry(module.to_vec()).or_default();
                    for (_, name) in named {
                        exported.insert(name);
                    }
                    if !globs.is_empty() {
                        exports
                            .pub_globs
                            .entry(module.to_vec())
                            .or_default()
                            .extend(globs.clone());
                    }
                }
                if !globs.is_empty() {
                    exports.all_globs.entry(module.to_vec()).or_default().extend(globs);
                }
                i = (end + 1).min(tokens.len());
            }
            Some(Token::Punct('(' | '[' | '{')) => i = group_end(tokens, cursor),
            _ => i = cursor + 1,
        }
    }
}

/// Advances past one top-level item starting at `start`: skips groups until
/// the closing `}` of a block item or `;` of a semicolon-terminated item.
fn skip_top_level_item(tokens: &[Token], start: usize) -> usize {
    let mut i = start;
    while let Some(token) = tokens.get(i) {
        match token {
            Token::Punct('(' | '[') => i = group_end(tokens, i),
            Token::Punct('{') => return group_end(tokens, i),
            Token::Punct(';') => return i + 1,
            _ => i += 1,
        }
    }
    tokens.len()
}

/// Resolves a `use` target path written inside `module` to an existing module
/// path in the same crate.
fn resolve_module_path(module: &[String], path: &[String], modules: &BTreeSet<ModulePath>) -> Option<ModulePath> {
    let resolved = match path.first().map(String::as_str) {
        Some("crate") => path[1..].to_vec(),
        Some("self") => [module, &path[1..]].concat(),
        Some("super") => {
            let supers = path.iter().take_while(|part| *part == "super").count();
            let base = module.get(..module.len().checked_sub(supers)?)?;
            [base, &path[supers..]].concat()
        }
        Some(_) => [module, path].concat(),
        None => return None,
    };
    (resolved.is_empty() || modules.contains(&resolved)).then_some(resolved)
}

/// Fixed-point resolution of all public items each module exports (its own
/// public declarations, explicit `pub use` names, and transitive `pub use *`
/// from same-crate modules).
fn resolve_exported_items(
    modules: &BTreeSet<ModulePath>,
    exports: &ModuleExports,
) -> BTreeMap<ModulePath, BTreeSet<String>> {
    let mut resolved = exports.exported.clone();
    loop {
        let mut changed = false;
        for (module, globs) in &exports.pub_globs {
            for raw_target in globs {
                let Some(target) = resolve_module_path(module, raw_target, modules) else {
                    continue;
                };
                let Some(names) = resolved.get(&target).cloned() else {
                    continue;
                };
                let entry = resolved.entry(module.clone()).or_default();
                let before = entry.len();
                entry.extend(names);
                if entry.len() > before {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    resolved
}

/// Every name a `use` tree brings into scope, each with the full path it stands for.
pub(crate) fn use_tree_imports(tokens: &[Token], prefix: &[String], imports: &mut Vec<(Vec<String>, String)>) {
    use_tree_items(tokens, prefix, imports, &mut Vec::new());
}

fn use_tree_items(
    tokens: &[Token],
    prefix: &[String],
    imports: &mut Vec<(Vec<String>, String)>,
    globs: &mut Vec<Vec<String>>,
) {
    let mut start = 0;
    let mut depth = 0_usize;
    for index in 0..=tokens.len() {
        match tokens.get(index) {
            Some(Token::Punct('{')) => depth += 1,
            Some(Token::Punct('}')) => depth = depth.saturating_sub(1),
            Some(Token::Punct(',')) | None if depth == 0 => {
                use_branch_items(&tokens[start..index], prefix, imports, globs);
                start = index + 1;
            }
            _ => {}
        }
    }
}

fn use_branch_items(
    tokens: &[Token],
    prefix: &[String],
    imports: &mut Vec<(Vec<String>, String)>,
    globs: &mut Vec<Vec<String>>,
) {
    let mut path = prefix.to_vec();
    let mut alias = None;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct('{') => {
                let end = group_end(tokens, index).saturating_sub(1).max(index + 1);
                use_tree_items(&tokens[index + 1..end], &path, imports, globs);
                return;
            }
            Token::Punct('*') => {
                if !path.is_empty() {
                    globs.push(path);
                }
                return;
            }
            Token::Punct(_) | Token::Text(_) => return,
            Token::PathSep => {}
            Token::Ident(word) if word == "as" => {
                if let Some(Token::Ident(name)) = tokens.get(index + 1) {
                    alias = Some(name.clone());
                }
                break;
            }
            Token::Ident(word) if word == "self" && !path.is_empty() => {}
            Token::Ident(word) => path.push(word.clone()),
        }
    }
    if let Some(name) = alias.or_else(|| path.last().cloned()) {
        imports.push((path, name));
    }
}

pub(crate) fn module_cycles(graph: &ModuleGraph) -> BTreeSet<Vec<String>> {
    let mut cycles = BTreeSet::new();
    for (from, targets) in graph {
        for to in targets {
            if let Some(cycle) = shortest_path(graph, to, from) {
                cycles.insert(from_first_by_name(cycle));
            }
        }
    }
    cycles
}

fn from_first_by_name(mut cycle: Vec<String>) -> Vec<String> {
    let first = cycle
        .iter()
        .enumerate()
        .min_by_key(|&(_, name)| name)
        .map_or(0, |(index, _)| index);
    cycle.rotate_left(first);
    cycle
}

fn shortest_path(graph: &ModuleGraph, from: &str, to: &str) -> Option<Vec<String>> {
    let mut previous: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(node) = queue.pop_front() {
        if node == to {
            let mut path = vec![node.to_owned()];
            let mut at = node;
            while let Some(&before) = previous.get(at) {
                path.push(before.to_owned());
                at = before;
            }
            path.reverse();
            return Some(path);
        }
        for next in graph.get(node).into_iter().flatten() {
            if next != from && !previous.contains_key(next.as_str()) {
                previous.insert(next, node);
                queue.push_back(next);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cycles_in(files: &[(&str, &str)]) -> Vec<String> {
        let files: Vec<(PathBuf, String)> = files
            .iter()
            .map(|&(path, source)| (PathBuf::from(path), source.to_owned()))
            .collect();
        module_cycles(&module_graphs(&files).remove(&Vec::new()).unwrap_or_default())
            .iter()
            .map(|cycle| cycle_text(cycle))
            .collect()
    }

    fn cycles_at(scope: &[&str], files: &[(&str, &str)]) -> Vec<String> {
        let files: Vec<(PathBuf, String)> = files
            .iter()
            .map(|&(path, source)| (PathBuf::from(path), source.to_owned()))
            .collect();
        let scope: Vec<String> = scope.iter().map(|&name| name.to_owned()).collect();
        module_cycles(&module_graphs(&files).remove(&scope).unwrap_or_default())
            .iter()
            .map(|cycle| cycle_text(cycle))
            .collect()
    }

    #[test]
    fn modules_inside_a_module_may_not_depend_on_each_other_either() {
        let files = [
            ("lib.rs", "pub mod service;\npub mod store;\n"),
            (
                "service/mod.rs",
                "mod ops;\nmod queue;\nmod turns;\npub use turns::Turn;\n",
            ),
            (
                "service/ops.rs",
                "use super::queue::Queue;\nfn run() { crate::store::open(); }\n",
            ),
            (
                "service/queue.rs",
                "use crate::service::{ops::run, Turn};\npub struct Queue;\n",
            ),
            (
                "service/turns.rs",
                "pub struct Turn;\nfn next() { super::queue::Queue; }\n",
            ),
            ("store.rs", "pub fn open() {}\n"),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(
            cycles_at(&["service"], &files),
            ["ops -> queue -> ops", "queue -> turns -> queue"]
        );
    }

    #[test]
    fn a_module_and_the_modules_inside_it_are_not_a_cycle() {
        let files = [
            (
                "a.rs",
                "mod inner;\nmod other;\npub struct Shared;\nfn run() { inner::start(); self::other::stop(); }\n",
            ),
            (
                "a/inner.rs",
                "use super::Shared;\npub(super) fn start() { super::other::stop(); }\n",
            ),
            ("a/other.rs", "use crate::a::Shared;\npub(super) fn stop() {}\n"),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(cycles_at(&["a"], &files), Vec::<String>::new());
    }

    #[test]
    fn the_crate_root_under_another_name_is_still_the_crate_root() {
        let cycles = cycles_in(&[
            (
                "lib.rs",
                "extern crate self as this;\npub mod a;\npub mod b;\npub mod c;\n",
            ),
            ("a.rs", "use crate as root;\nfn run() { root::b::go(); }\n"),
            ("b.rs", "pub fn go() { crate::a::run(); }\n"),
            ("c.rs", "fn run() { root::a::run(); }\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn a_module_written_inside_a_file_is_a_module_too() {
        let files = [
            (
                "lib.rs",
                "pub mod a;\nmod b {\n    pub fn run() { crate::a::start(); }\n}\n",
            ),
            (
                "a.rs",
                "pub fn start() { crate::b::run(); }\nmod x { fn f() { super::y::g(); } }\nmod y { fn g() { super::x::f(); } }\n",
            ),
        ];
        assert_eq!(cycles_in(&files), ["a -> b -> a"]);
        assert_eq!(cycles_at(&["a"], &files), ["x -> y -> x"]);
    }

    #[test]
    fn a_cycle_two_levels_down_is_found_where_it_is() {
        let files = [
            ("a/mod.rs", "mod b;\n"),
            ("a/b/mod.rs", "mod x;\nmod y;\n"),
            ("a/b/x.rs", "use super::y::Y;\n"),
            ("a/b/y/mod.rs", "mod deep;\npub struct Y;\n"),
            ("a/b/y/deep.rs", "fn f() { super::super::x::run(); }\n"),
        ];
        assert_eq!(cycles_at(&["a"], &files), Vec::<String>::new());
        assert_eq!(cycles_at(&["a", "b"], &files), ["x -> y -> x"]);
    }

    #[test]
    fn two_modules_that_use_each_other_are_a_cycle() {
        let cycles = cycles_in(&[
            ("lib.rs", "pub mod a;\npub mod b;\n"),
            ("a.rs", "use crate::b::Thing;\n"),
            ("b.rs", "pub struct Thing;\nfn run() { crate::a::start(); }\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn a_cycle_through_three_modules_is_found_in_their_submodules() {
        let cycles = cycles_in(&[
            ("a/mod.rs", "mod inner;\n"),
            ("a/inner.rs", "pub(crate) fn start() { crate::b::run(); }\n"),
            ("b.rs", "use crate::c::Thing;\n"),
            ("c/mod.rs", "mod deep;\n"),
            ("c/deep/mod.rs", "use crate::a;\n"),
            ("d.rs", "use crate::{a, b, c};\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> c -> a"]);
    }

    #[test]
    fn a_grouped_import_names_every_module_in_it() {
        let cycles = cycles_in(&[
            (
                "a.rs",
                "use crate::{\n    b::{Thing, other::Deep},\n    c,\n    d::self,\n};\n",
            ),
            ("b.rs", "use crate::a::One;\n"),
            ("c.rs", "use crate::a::Two;\n"),
            ("d.rs", "use crate::{a::Three};\n"),
            ("other.rs", "use crate::a;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a", "a -> c -> a", "a -> d -> a"]);
    }

    #[test]
    fn a_reference_in_a_comment_or_a_string_is_not_an_edge() {
        let cycles = cycles_in(&[
            (
                "a.rs",
                concat!(
                    "//! Works with [`crate::b`].\n",
                    "// use crate::b;\n",
                    "/* crate::b /* crate::b */ crate::b */\n",
                    "/// See [`crate::b::Thing`].\n",
                    "const NOTE: &str = \"crate::b // \";\n",
                    "const RAW: &str = r#\"use crate::b; \"quoted\" /* \"#;\n",
                    "const QUOTE: char = '\"';\n",
                    "fn first<'a>(text: &'a str) -> &'a str { text }\n",
                ),
            ),
            ("b.rs", "use crate::a::first;\n"),
        ]);
        assert_eq!(cycles, Vec::<String>::new());
    }

    #[test]
    fn a_reference_in_test_code_is_not_an_edge() {
        let cycles = cycles_in(&[
            (
                "a/mod.rs",
                concat!(
                    "#[cfg(test)]\nuse crate::b::fixture;\n",
                    "#[cfg(test)]\npub(crate) fn seeded<A, B>() -> crate::b::Thing { crate::b::Thing }\n",
                    "#[cfg(test)]\nmod fixtures;\n",
                    "#[cfg(test)]\nmod tests;\n",
                    "#[cfg(test)]\n#[path = \"elsewhere.rs\"]\nmod inline {\n    use crate::b::Thing;\n    fn check() { if true { crate::b::run(); } }\n}\n",
                    "pub struct One;\n",
                ),
            ),
            ("a/fixtures.rs", "use crate::b::Thing;\n"),
            ("a/tests.rs", "use crate::b::Thing;\n"),
            ("a/tests/deep.rs", "use crate::b::Thing;\n"),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, Vec::<String>::new());
    }

    #[test]
    fn code_after_a_test_item_still_counts() {
        let cycles = cycles_in(&[
            (
                "a.rs",
                "#[cfg(test)]\nconst SEED: [u8; 2] = [1, 2];\n#[cfg(test)]\nmod tests { fn t() {} }\nuse crate::b::Thing;\n",
            ),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn super_is_an_edge_only_where_it_reaches_the_crate_root() {
        let to_a = ("b.rs", "use crate::a::One;\n");
        assert_eq!(
            cycles_in(&[("a/mod.rs", "use super::b::Thing;\n"), to_a]),
            ["a -> b -> a"]
        );
        assert_eq!(cycles_in(&[("a.rs", "use super::{b, c};\n"), to_a]), ["a -> b -> a"]);
        assert_eq!(
            cycles_in(&[("a.rs", "mod b;\n"), ("a/inner.rs", "use super::super::b;\n"), to_a]),
            ["a -> b -> a"]
        );
        assert_eq!(
            cycles_in(&[("a.rs", "mod b;\n"), ("a/inner.rs", "use super::b::Thing;\n"), to_a]),
            Vec::<String>::new()
        );
        assert_eq!(
            cycles_in(&[("a.rs", "mod b {}\nmod inner {\n    use super::b;\n}\n"), to_a]),
            Vec::<String>::new()
        );
        assert_eq!(
            cycles_in(&[
                ("a.rs", "mod inner {\n    fn f() { super::super::b::run(); }\n}\n"),
                to_a
            ]),
            ["a -> b -> a"]
        );
    }

    #[test]
    fn a_name_the_crate_root_imports_stands_for_its_module() {
        let cycles = cycles_in(&[
            (
                "lib.rs",
                "pub mod a;\npub mod b;\npub use b::{Thing, deep::Other as Renamed};\n",
            ),
            ("a.rs", "use crate::Renamed;\n"),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a"]);
    }

    #[test]
    fn each_program_of_a_crate_has_a_module_tree_of_its_own() {
        let files = [
            ("lib.rs", "pub mod a;\npub mod b;\n"),
            ("a.rs", "pub fn f() {}\n"),
            ("b.rs", "use crate::a::f;\n"),
            ("main.rs", "mod run;\nmod show;\n"),
            ("run.rs", "use crate::show::draw;\n"),
            ("show.rs", "use crate::run::start;\n"),
            (
                "bin/tool.rs",
                concat!(
                    "mod a {\n    pub fn go() { crate::b::run(); }\n}\n",
                    "mod b {\n    pub fn run() { crate::a::go(); }\n}\n",
                    "#[path = \"tool/parts.rs\"]\nmod parts;\n",
                ),
            ),
            (
                "bin/tool/parts.rs",
                "mod x { fn f() { super::y::g(); } }\nmod y { fn g() { crate::parts::x::f(); } }\n",
            ),
            ("bin/other/main.rs", "mod one;\nmod two;\n"),
            ("bin/other/one.rs", "use crate::two::Two;\n"),
            ("bin/other/two.rs", "use super::one::One;\n"),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(cycles_at(&["main.rs"], &files), ["run -> show -> run"]);
        assert_eq!(cycles_at(&["bin", "tool.rs"], &files), ["a -> b -> a"]);
        assert_eq!(cycles_at(&["bin", "tool", "parts"], &files), ["x -> y -> x"]);
        assert_eq!(cycles_at(&["bin", "other", "main.rs"], &files), ["one -> two -> one"]);
    }

    #[test]
    fn a_module_declared_with_a_path_is_the_node_its_siblings_name() {
        let files = [
            (
                "lib.rs",
                "#[path = \"first.rs\"]\nmod a;\n#[path = \"second.rs\"]\npub(crate) mod b;\nmod c;\n",
            ),
            ("first.rs", "use crate::b::Thing;\n"),
            ("second.rs", "pub struct Thing;\nfn run() { super::a::start(); }\n"),
            ("c.rs", "use crate::{a, b};\n"),
        ];
        assert_eq!(cycles_in(&files), ["a -> b -> a"]);

        let by_their_files = [
            (
                "lib.rs",
                "#[path = \"first.rs\"]\nmod a;\n#[path = \"second.rs\"]\nmod b;\n",
            ),
            ("first.rs", "use crate::second::Thing;\n"),
            ("second.rs", "use crate::first::start;\n"),
        ];
        assert_eq!(cycles_in(&by_their_files), Vec::<String>::new());

        let one_level_down = [
            ("lib.rs", "mod service;\n"),
            (
                "service/mod.rs",
                "#[path = \"impl_queue.rs\"]\nmod queue;\nmod turns;\npub use queue::Queue;\n",
            ),
            ("service/impl_queue.rs", "use super::turns::Turn;\npub struct Queue;\n"),
            ("service/turns.rs", "use super::Queue;\npub struct Turn;\n"),
        ];
        assert_eq!(cycles_in(&one_level_down), Vec::<String>::new());
        assert_eq!(cycles_at(&["service"], &one_level_down), ["queue -> turns -> queue"]);
    }

    #[test]
    fn what_is_inside_a_module_declared_with_a_path_is_inside_the_node_of_its_name() {
        let in_its_directory = [
            ("lib.rs", "#[path = \"parts/mod.rs\"]\nmod a;\nmod b;\n"),
            ("parts/mod.rs", "mod x;\nmod y;\n"),
            ("parts/x.rs", "use super::y::Y;\nfn f() { crate::b::run(); }\n"),
            ("parts/y.rs", "use crate::a::x::X;\n"),
            ("b.rs", "use crate::a::x::X;\n"),
        ];
        assert_eq!(cycles_in(&in_its_directory), ["a -> b -> a"]);
        assert_eq!(cycles_at(&["a"], &in_its_directory), ["x -> y -> x"]);
        assert_eq!(cycles_at(&["parts"], &in_its_directory), Vec::<String>::new());

        let beside_its_file = [
            ("lib.rs", "#[path = \"first.rs\"]\nmod a;\nmod b;\n"),
            ("first.rs", "mod x;\nmod y;\n"),
            ("x.rs", "use super::y::Y;\n"),
            ("y.rs", "use crate::a::x::X;\nfn f() { crate::b::run(); }\n"),
            ("b.rs", "use crate::a::x::X;\n"),
        ];
        assert_eq!(cycles_in(&beside_its_file), ["a -> b -> a"]);
        assert_eq!(cycles_at(&["a"], &beside_its_file), ["x -> y -> x"]);
    }

    #[test]
    fn a_module_a_program_declares_with_a_path_is_in_the_programs_tree() {
        let files = [
            ("lib.rs", "pub mod a;\n"),
            ("a.rs", "pub fn f() {}\n"),
            ("main.rs", "#[path = \"cli.rs\"]\nmod run;\nmod show;\n"),
            ("cli.rs", "use crate::show::draw;\n"),
            ("show.rs", "use crate::run::start;\n"),
            (
                "bin/tool.rs",
                "#[path = \"tool/first.rs\"]\nmod one;\n#[path = \"tool/second.rs\"]\nmod two;\n",
            ),
            ("bin/tool/first.rs", "use crate::two::Two;\n"),
            ("bin/tool/second.rs", "use super::one::One;\n"),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(cycles_at(&["main.rs"], &files), ["run -> show -> run"]);
        assert_eq!(cycles_at(&["bin", "tool.rs"], &files), ["one -> two -> one"]);
    }

    #[test]
    fn a_module_both_the_library_and_the_program_declare_is_in_both_trees() {
        let files = [
            ("lib.rs", "pub mod shared;\npub mod a;\n"),
            ("main.rs", "mod shared;\nmod run;\n"),
            ("shared.rs", "use crate::a::A;\nuse crate::run::start;\n"),
            ("a.rs", "use crate::shared::S;\n"),
            ("run.rs", "use crate::shared::S;\n"),
        ];
        assert_eq!(cycles_in(&files), ["a -> shared -> a"]);
        assert_eq!(cycles_at(&["main.rs"], &files), ["run -> shared -> run"]);
    }

    #[test]
    fn a_directory_of_binaries_is_not_a_module() {
        let cycles = cycles_in(&[
            ("main.rs", "use crate::a;\n"),
            ("bin/tool.rs", "use crate::a;\n"),
            ("bin/tool/part.rs", "use crate::b;\n"),
            ("a.rs", "use crate::bin;\n"),
            ("b.rs", "use crate::a::One;\n"),
        ]);
        assert_eq!(cycles, Vec::<String>::new());
    }

    #[test]
    fn a_name_the_crate_root_imports_in_a_group_stands_for_its_module() {
        let cycles = cycles_in(&[
            (
                "lib.rs",
                "pub mod a;\npub mod b;\npub mod c;\npub use crate::{b::Thing as Renamed, c::{self, deep::Other}};\n",
            ),
            ("a.rs", "use crate::{Renamed, Other};\n"),
            ("b.rs", "use crate::a::One;\n"),
            ("c.rs", "use crate::a::Two;\n"),
        ]);
        assert_eq!(cycles, ["a -> b -> a", "a -> c -> a"]);
    }

    #[test]
    fn a_knot_passes_until_a_module_leaves_it_and_takes_in_no_other() {
        let graph = |edges: &[(&str, &[&str])]| -> ModuleGraph {
            edges
                .iter()
                .map(|&(name, targets)| {
                    (
                        name.to_owned(),
                        targets.iter().map(|&target| target.to_owned()).collect(),
                    )
                })
                .collect()
        };
        let knots = [ModuleKnot {
            src_dir: "some/src",
            modules: &["a", "b", "c"],
            reason: "the three share one state",
        }];
        let knotted = graph(&[("a", &["b"]), ("b", &["a", "c"]), ("c", &["b"]), ("d", &["a"])]);
        assert_eq!(module_cycle_errors("some/src", &knotted, &knots), Vec::<String>::new());

        let errors = module_cycle_errors("other/src", &knotted, &knots);
        assert_eq!(errors.len(), 2, "{errors:?}");

        let joined = graph(&[("a", &["b"]), ("b", &["a", "c"]), ("c", &["b", "d"]), ("d", &["c"])]);
        assert_eq!(
            module_cycle_errors("some/src", &joined, &knots),
            ["some/src: modules depend on each other in a cycle: c -> d -> c"]
        );

        let left = graph(&[("a", &["b"]), ("b", &["a"]), ("c", &["b"])]);
        let errors = module_cycle_errors("some/src", &left, &knots);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("lists `c`"), "{errors:?}");
        assert!(errors[0].contains("the three share one state"), "{errors:?}");
        assert!(errors[0].contains("remove it from the list"), "{errors:?}");
    }

    #[test]
    fn a_cycle_through_a_parents_glob_reexport_is_found() {
        let files = [
            ("lib.rs", "pub mod lever;\n"),
            ("lever/mod.rs", "mod a;\nmod b;\npub use a::*;\npub use b::*;\n"),
            ("lever/a.rs", "use super::FromB;\npub struct FromA;\n"),
            (
                "lever/b.rs",
                "use super::FromA;\npub fn from_b() {}\npub type FromB = u32;\n",
            ),
        ];
        assert_eq!(cycles_in(&files), Vec::<String>::new());
        assert_eq!(cycles_at(&["lever"], &files), ["a -> b -> a"]);

        let transitive = [
            ("lib.rs", "pub mod a;\npub mod b;\npub use a::*;\n"),
            ("a/mod.rs", "mod inner;\npub use inner::*;\n"),
            ("a/inner.rs", "use crate::b::Helper;\npub const LIMIT: usize = 4;\n"),
            ("b.rs", "use crate::LIMIT;\npub struct Helper;\n"),
        ];
        assert_eq!(cycles_in(&transitive), ["a -> b -> a"]);

        let private_and_own = [
            ("lib.rs", "mod a;\nmod b;\npub use a::*;\npub struct Own;\n"),
            (
                "a.rs",
                "struct Hidden;\nstruct Own;\npub fn public_fn() { crate::b::step(); }\n",
            ),
            ("b.rs", "use crate::Own;\npub fn step() {}\n"),
        ];
        assert_eq!(
            cycles_in(&private_and_own),
            Vec::<String>::new(),
            "a parent's own item or a child's private item does not create a cycle"
        );
    }
}
