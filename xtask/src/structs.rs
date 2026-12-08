// SPDX-License-Identifier: MIT
//! Directories built around one struct that many modules extend with `impl`
//! blocks: the calls between those blocks, which no path shows, and how many
//! modules reach into each of the struct's fields.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use crate::{
    Ratchet,
    modules::{ModuleGraph, cycle_text, module_cycles},
    service_fields::SERVICE_FIELD_USERS,
    source::{Token, group_end, read_code, read_rust_sources, spells},
    struct_knots::SHARED_STRUCT_KNOTS,
};

/// Each directory whose modules share one struct, with the struct's name. A
/// method one module defines in an `impl` block of the struct and another
/// calls as `self.method(…)` is a dependency between the two that the check
/// of module cycles cannot see, so it is found here.
const SHARED_STRUCTS: &[(&str, &str)] = &[("compositor/src", "State"), ("lever/src/service", "Service")];

/// The directory and the struct whose fields [`SERVICE_FIELD_USERS`] counts
/// the users of.
const FIELD_REACH: (&str, &str) = ("lever/src/service", "Service");

const KNOTS_FILE: &str = "xtask/src/struct_knots.rs";
const FIELDS_FILE: &str = "xtask/src/service_fields.rs";

type Rows = BTreeSet<(String, String)>;

pub(crate) fn check_shared_structs(repo_root: &Path, errors: &mut Vec<String>) {
    for &(dir, type_name) in SHARED_STRUCTS {
        match load(repo_root, dir) {
            Ok(files) => {
                let graph = struct_call_graph(&impl_blocks(dir, type_name, &files));
                errors.extend(struct_knot_errors(dir, type_name, &graph, SHARED_STRUCT_KNOTS));
            }
            Err(err) => errors.push(err),
        }
    }
    for (dir, module) in SHARED_STRUCT_KNOTS {
        if !SHARED_STRUCTS.iter().any(|(shared, _)| shared == dir) {
            errors.push(format!(
                "{KNOTS_FILE}: remove `(\"{dir}\", \"{module}\"),`: `{dir}` is not a directory SHARED_STRUCTS names"
            ));
        }
    }

    let (dir, type_name) = FIELD_REACH;
    match load(repo_root, dir) {
        Ok(files) => {
            let users = field_users(dir, type_name, &files);
            errors.extend(field_reach_errors(dir, type_name, &users, SERVICE_FIELD_USERS));
        }
        Err(err) => errors.push(err),
    }
}

/// The path of the file that holds `ratchet` and the source it would have:
/// with every row the code gives now, or, pruned, with the rows it has that
/// the code still gives.
pub(crate) fn ratchet_source(
    repo_root: &Path,
    ratchet: Ratchet,
    pruned: bool,
) -> Result<(&'static str, String), String> {
    let kept = |current: Rows, listed: &[(&str, &str)]| -> Rows {
        if pruned {
            current
                .into_iter()
                .filter(|(first, second)| listed.contains(&(first.as_str(), second.as_str())))
                .collect()
        } else {
            current
        }
    };
    match ratchet {
        Ratchet::StructKnots => {
            let mut rows = Rows::new();
            for &(dir, type_name) in SHARED_STRUCTS {
                let graph = struct_call_graph(&impl_blocks(dir, type_name, &load(repo_root, dir)?));
                rows.extend(
                    module_cycles(&graph)
                        .into_iter()
                        .flatten()
                        .map(|module| (dir.to_owned(), module)),
                );
            }
            Ok((KNOTS_FILE, knots_source(&kept(rows, SHARED_STRUCT_KNOTS))))
        }
        Ratchet::ServiceFields => {
            let (dir, type_name) = FIELD_REACH;
            let rows = field_users(dir, type_name, &load(repo_root, dir)?);
            Ok((FIELDS_FILE, fields_source(&kept(rows, SERVICE_FIELD_USERS))))
        }
    }
}

fn rows_source(rows: &Rows) -> String {
    if rows.is_empty() {
        return "&[];\n".to_owned();
    }
    let mut source = "&[\n".to_owned();
    for (first, second) in rows {
        source.push_str(&format!("    (\"{first}\", \"{second}\"),\n"));
    }
    source.push_str("];\n");
    source
}

fn knots_source(rows: &Rows) -> String {
    format!(
        "{}{}",
        concat!(
            "// SPDX-License-Identifier: MIT\n",
            "//! The modules on a cycle of calls between the `impl` blocks of a struct\n",
            "//! they share. `cargo run -p xtask -- knots` prints this file from the code.\n",
            "\n",
            "/// A directory `SHARED_STRUCTS` names and a module directly inside it whose\n",
            "/// `impl` blocks of the shared struct are on a cycle of `self.method(…)`\n",
            "/// calls with another module's. A module not here may not join such a\n",
            "/// cycle, and one that has left every cycle must leave, which\n",
            "/// `cargo run -p xtask -- knots --prune` does.\n",
            "pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str)] = ",
        ),
        rows_source(rows)
    )
}

fn fields_source(rows: &Rows) -> String {
    format!(
        "{}{}",
        concat!(
            "// SPDX-License-Identifier: MIT\n",
            "//! The modules that reach into each field of Lever's `Service`.\n",
            "//! `cargo run -p xtask -- fields` prints this file from the code.\n",
            "\n",
            "/// A field of `Service` and a module directly inside `lever/src/service`\n",
            "/// whose `impl Service` blocks name it as `self.<field>` outside tests. A\n",
            "/// module not here for a field may not start naming it, and one that no\n",
            "/// longer names it must leave, which `cargo run -p xtask -- fields --prune`\n",
            "/// does.\n",
            "pub(crate) const SERVICE_FIELD_USERS: &[(&str, &str)] = ",
        ),
        rows_source(rows)
    )
}

fn load(repo_root: &Path, dir: &str) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    read_rust_sources(repo_root, &repo_root.join(dir), &mut files)?;
    Ok(files
        .into_iter()
        .map(|(path, source)| (path.to_string_lossy().replace('\\', "/"), source))
        .collect())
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

/// What the `impl` blocks of one struct hold in one module, outside tests.
#[derive(Debug, Default)]
struct ImplBlocks {
    defines: BTreeSet<String>,
    calls: BTreeSet<String>,
    names: BTreeSet<String>,
}

/// The bodies of the `impl` blocks of `type_name` among `tokens`: its own,
/// and those of a trait for it.
fn impl_bodies<'a>(tokens: &'a [Token], type_name: &str) -> Vec<&'a [Token]> {
    let mut bodies = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !spells(&tokens[i..], &["impl"]) {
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
        let is_for_type = matches!(&tokens[open - 1], Token::Ident(name) if name == type_name);
        if tokens[open] == Token::Punct('{') && open > i + 1 && is_for_type {
            let end = group_end(tokens, open);
            bodies.push(&tokens[open + 1..end.saturating_sub(1).max(open + 1)]);
            i = end;
        } else {
            i = open + 1;
        }
    }
    bodies
}

/// For each module directly inside `dir`, what its `impl` blocks of
/// `type_name` define, call on `self`, and name on `self`.
fn impl_blocks(dir: &str, type_name: &str, files: &[(String, String)]) -> BTreeMap<String, ImplBlocks> {
    let mut blocks: BTreeMap<String, ImplBlocks> = BTreeMap::new();
    for file in read_code(files) {
        let Some(module) = module_inside(dir, file.path).filter(|_| !file.test_only) else {
            continue;
        };
        for body in impl_bodies(&file.code, type_name) {
            let found = blocks.entry(module.to_owned()).or_default();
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
                    _ => {}
                }
            }
        }
    }
    blocks
}

/// An edge from a module to another whose method it calls as
/// `self.method(…)`. A name two modules define is no edge.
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

fn struct_knot_errors(dir: &str, type_name: &str, graph: &ModuleGraph, knots: &[(&str, &str)]) -> Vec<String> {
    let listed: BTreeSet<&str> = knots
        .iter()
        .filter(|(listed_dir, _)| *listed_dir == dir)
        .map(|&(_, module)| module)
        .collect();
    let cycles = module_cycles(graph);
    let cyclic: BTreeSet<&str> = cycles.iter().flatten().map(String::as_str).collect();
    let mut errors = Vec::new();
    for module in cyclic.difference(&listed) {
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
    for module in listed.difference(&cyclic) {
        errors.push(format!(
            "{KNOTS_FILE}: remove `(\"{dir}\", \"{module}\"),`: the `impl {type_name}` blocks of `{dir}/{module}` are on no cycle of calls now"
        ));
    }
    errors
}

/// Each field of `type_name`, as the struct in `dir` declares them, with
/// each module directly inside `dir` whose `impl` blocks of it name the
/// field as `self.<field>`.
fn field_users(dir: &str, type_name: &str, files: &[(String, String)]) -> Rows {
    let fields: BTreeSet<String> = read_code(files)
        .iter()
        .filter(|file| !file.test_only)
        .flat_map(|file| struct_fields(&file.code, type_name))
        .collect();
    let mut users = Rows::new();
    for (module, found) in impl_blocks(dir, type_name, files) {
        for field in fields.intersection(&found.names) {
            users.insert((field.clone(), module.clone()));
        }
    }
    users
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

fn field_reach_errors(dir: &str, type_name: &str, users: &Rows, listed: &[(&str, &str)]) -> Vec<String> {
    let listed: BTreeSet<(&str, &str)> = listed.iter().copied().collect();
    let users: BTreeSet<(&str, &str)> = users
        .iter()
        .map(|(field, module)| (field.as_str(), module.as_str()))
        .collect();
    let mut errors = Vec::new();
    for (field, module) in users.difference(&listed) {
        errors.push(format!(
            "{dir}/{module}: names `self.{field}`, and SERVICE_FIELD_USERS has no `(\"{field}\", \"{module}\")`: a module may not start reaching into a field of `{type_name}`; call a method of a module that keeps `{field}`"
        ));
    }
    let gone: Vec<_> = listed.difference(&users).collect();
    for (field, module) in &gone {
        errors.push(format!(
            "{FIELDS_FILE}: remove `(\"{field}\", \"{module}\"),`: `{dir}/{module}` no longer names `self.{field}`"
        ));
    }
    if !gone.is_empty() {
        errors.push(format!(
            "{FIELDS_FILE}: `cargo run -p xtask -- fields --prune` removes the {} it no longer needs",
            if gone.len() == 1 {
                "row".to_owned()
            } else {
                format!("{} rows", gone.len())
            }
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
        let listed: Vec<(&str, &str)> = listed.iter().map(|&module| ("lever/src/service", module)).collect();
        let graph = struct_call_graph(&impl_blocks("lever/src/service", "Service", &sources(files)));
        struct_knot_errors("lever/src/service", "Service", &graph, &listed)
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
                "xtask/src/struct_knots.rs: remove `(\"lever/src/service\", \"titles\"),`: the `impl Service` blocks of `lever/src/service/titles` are on no cycle of calls now"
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
                    "impl Service {\n    fn next_turn(&mut self) { other.enqueue(); self.store.enqueue(); Self::enqueue(self); }\n}\n",
                    "impl Turn {\n    fn end(&mut self) { self.enqueue(); }\n}\n",
                    "fn free(service: &mut Service) { let _ = \"self.enqueue()\"; }\n",
                ),
            ),
        ];
        assert_eq!(knots(&files, &[]), Vec::<String>::new());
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
                "impl Service {\n    fn audit(&mut self) { self.attach(); }\n}\n",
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
        let users = field_users("lever/src/service", "Service", &sources(files));
        field_reach_errors("lever/src/service", "Service", &users, listed)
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
                "lever/src/service/queue: names `self.wake`, and SERVICE_FIELD_USERS has no `(\"wake\", \"queue\")`: a module may not start reaching into a field of `Service`; call a method of a module that keeps `wake`"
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
                "xtask/src/service_fields.rs: remove `(\"store\", \"queue\"),`: `lever/src/service/queue` no longer names `self.store`",
                "xtask/src/service_fields.rs: `cargo run -p xtask -- fields --prune` removes the row it no longer needs",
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
    fn a_table_is_printed_as_the_file_that_holds_it() {
        let rows: Rows = [("turns", "queue"), ("store", "turns")]
            .iter()
            .map(|&(first, second)| (first.to_owned(), second.to_owned()))
            .collect();
        let source = fields_source(&rows);
        assert!(source.starts_with("// SPDX-License-Identifier: MIT\n//! "), "{source}");
        assert!(
            source.ends_with(
                "pub(crate) const SERVICE_FIELD_USERS: &[(&str, &str)] = &[\n    (\"store\", \"turns\"),\n    (\"turns\", \"queue\"),\n];\n"
            ),
            "{source}"
        );
        assert!(
            knots_source(&Rows::new()).ends_with("pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str)] = &[];\n"),
            "{}",
            knots_source(&Rows::new())
        );
    }
}
