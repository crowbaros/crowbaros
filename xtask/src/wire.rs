// SPDX-License-Identifier: MIT
//! What goes over a socket is built from the wire contract's types, read
//! from the sources of the programs that send it. Lever's service, its
//! socket loop, a peer's connection, and the terminal's helper make no
//! reply, event, or request from a `json!` literal, and the socket loop, a
//! peer's connection, and the terminal's helper read no frame by its
//! `reply` or `event` key. Other ends of the workspace's framed channels
//! ([`OTHER_ENDS`]) are held to both. Every request the shell sends over its
//! control channel is a `ControlRequest`: no code of that channel builds one
//! from a `json!` literal with an `op` key, and the channel's files read no
//! frame by its `reply` or `event` key. The frame that states a version, the
//! first on each of these channels, is written by `crowbar-ipc` alone.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::source::{Token, group_end, read_code, read_sources};

/// Lever's sources, from the repository root.
const LEVER_SOURCE: &str = "lever/src";

/// The keys that say what a frame on Lever's sockets is.
const FRAME_KEYS: [&str; 3] = ["reply", "event", "op"];

/// The keys that say what a frame Lever sends is.
const SENT_FRAME_KEYS: [&str; 2] = ["reply", "event"];

/// The directory of Lever's sources that holds the service.
const SERVICE: &str = "service";

/// The file of Lever's sources that is the terminal's helper.
const TERMINAL_HELPER: &str = "terminal_pipe.rs";

/// The files of Lever's sources that carry a frame from the service to a
/// peer's socket.
const CARRIERS: [&str; 2] = ["server.rs", "channel.rs"];

/// The `json!` literals that carry one of a frame's keys and are no frame:
/// each is what a wait returns to the Agent as the text of a tool's result,
/// or keeps until its thread is free, and its `event` names what happened on
/// the machine. The file, from Lever's sources, the function, and how many
/// literals it has.
const NOT_FRAMES: [(&str, &str, usize); 5] = [
    ("service/machine_events.rs", "format_machine_event_json", 3),
    ("service/waits/spec.rs", "format_window_event_json", 1),
    ("service/waits/spec.rs", "format_process_event_json", 1),
    ("service/waits/spec.rs", "format_timeout_json", 1),
    ("service/later/mod.rs", "later_wait_came", 2),
];

/// The files outside Lever's sources that are one end of a channel of
/// frames, from the repository root: each is held, as Lever's carriers are,
/// to build no frame from a `json!` literal and to read none by its key.
const OTHER_ENDS: [&str; 10] = [
    "apps/lever-settings/src/backend.rs",
    "apps/shell/src/control_server.rs",
    "apps/shell/src/launcher_client.rs",
    "apps/shell/src/notifications/link.rs",
    "apps/studio-settings/src/pages/mcp_servers/backend.rs",
    "base/helpers/src/identity_check.rs",
    "base/helpers/src/programs.rs",
    "base/helpers/src/unlock.rs",
    "base/notify/src/link.rs",
    "lever/client/src/connection.rs",
];

/// The crate that alone writes the frame that states a version.
const VERSION_FRAME_OWNER: &str = "libs/crowbar-ipc";

/// The key of the frame that states a version.
const VERSION_KEY: &str = "version";

/// The reads of a frame by its key that stay: the file, the function, the
/// key, and why the frame is not read there as the wire contract's type.
/// An entry that gives no reason, or whose function no longer reads a frame
/// by that key, fails the check.
const READS_KEPT: &[(&str, &str, &str, &str)] = &[
    (
        "base/helpers/src/unlock.rs",
        "deserialize",
        "reply",
        "it is the reader of the reply's own type, written by hand so a reply that is no object, that repeats a key, or whose word is no string has the outcome it always had",
    ),
    (
        "lever/src/terminal_pipe.rs",
        "send_terminal_text",
        "reply",
        "it takes the first frame after its request for the reply whatever that frame is; read as the wire contract's type, an event that came first would be told from the reply, and the helper would report otherwise than it does",
    ),
];

/// What these rules still find, each as its file, the function, and the
/// key: a frame built from a `json!` literal with that key, the frame that
/// states a version built from one outside [`VERSION_FRAME_OWNER`], or a
/// frame read by that key. Nothing else may be, and an entry whose function
/// no longer does it must leave the list, so it can only shrink.
const STILL_FROM_JSON: &[(&str, &str, &str)] = &[];

/// The shell's sources, from the repository root.
const SHELL_SOURCE: &str = "apps/shell/src";

/// The directory of the shell's sources that holds its control channel.
const CONTROL_CHANNEL: &str = "compositor";

/// The files of the control channel that send its requests and name them.
const CHANNEL_FILES: [&str; 2] = ["fulcrum.rs", "protocol.rs"];

/// The name the shell's sources give the key that says what a request is.
const OP_KEY_NAME: &str = "OP_KEY";

pub(crate) fn check_wire_literals(repo_root: &Path, member_manifests: &[PathBuf], errors: &mut Vec<String>) {
    let mut found = Vec::new();
    match read_sources(repo_root, &repo_root.join(LEVER_SOURCE)) {
        Ok(files) => {
            let (lever, wrong) = lever_frame_findings(LEVER_SOURCE, &files, &NOT_FRAMES);
            found.extend(lever);
            errors.extend(wrong);
        }
        Err(err) => errors.push(err),
    }
    let mut crate_files: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
    for end in OTHER_ENDS {
        let src = end.split_once("/src/").map_or(end, |(krate, _)| krate);
        let files = match crate_files.entry(src) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                match read_sources(repo_root, &repo_root.join(src).join("src")) {
                    Ok(read) => entry.insert(read),
                    Err(err) => {
                        errors.push(err);
                        continue;
                    }
                }
            }
        };
        match other_end_findings(end, files) {
            Some(of_end) => found.extend(of_end),
            None => errors.push(format!(
                "{end} has no source outside its tests: OTHER_ENDS names a file that is no end of a channel"
            )),
        }
    }
    let mut every_crate = Vec::new();
    for manifest_path in member_manifests {
        let Some(src) = manifest_path.parent().map(|dir| dir.join("src")) else {
            continue;
        };
        if src.is_dir() {
            match read_sources(repo_root, &src) {
                Ok(files) => every_crate.extend(files),
                Err(err) => errors.push(err),
            }
        }
    }
    found.extend(version_frame_findings(&every_crate, VERSION_FRAME_OWNER));
    let shell_files = match crate_files.get("apps/shell") {
        Some(files) => Ok(files.clone()),
        None => read_sources(repo_root, &repo_root.join(SHELL_SOURCE)),
    };
    match shell_files {
        Ok(files) => {
            found.extend(shell_read_findings(SHELL_SOURCE, &files));
            errors.extend(shell_request_errors(SHELL_SOURCE, &files));
        }
        Err(err) => errors.push(err),
    }
    errors.extend(finding_errors(&found, READS_KEPT, STILL_FROM_JSON));
}

/// How code goes around the wire contract's types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Around {
    /// A frame read by its key.
    Read,
    /// A frame built from a `json!` literal with its key.
    Built,
    /// The frame that states a version, built from a `json!` literal.
    StatesVersion,
}

/// One place that goes around the wire contract's types: its file, the
/// function it is in, and the key that says what the frame is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Finding {
    path: String,
    function: String,
    key: &'static str,
    around: Around,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (path, function, key) = (&self.path, named(&self.function), self.key);
        match self.around {
            Around::Read => write!(
                f,
                "{path}: {function} reads a frame by its \"{key}\" key: a frame is read as the wire contract's type, not by a key of its JSON"
            ),
            Around::Built => write!(
                f,
                "{path}: {function} has a json! literal with a \"{key}\" key: a frame is built from the wire contract's types, not from a JSON literal"
            ),
            Around::StatesVersion => write!(
                f,
                "{path}: {function} has a json! literal that is the frame that states a version: `{VERSION_FRAME_OWNER}` alone writes that frame, so ask `crowbar_ipc::frames` for it"
            ),
        }
    }
}

/// The errors for each of `found` that neither `kept` nor `still` excuses,
/// for each entry of `kept` that gives no reason or excuses no read, and
/// for each entry of `still` that excuses nothing.
fn finding_errors(found: &[Finding], kept: &[(&str, &str, &str, &str)], still: &[(&str, &str, &str)]) -> Vec<String> {
    let is_kept = |finding: &Finding, entry: &(&str, &str, &str, &str)| {
        finding.around == Around::Read
            && (finding.path.as_str(), finding.function.as_str(), finding.key) == (entry.0, entry.1, entry.2)
    };
    let is_still = |finding: &Finding, entry: &(&str, &str, &str)| {
        (finding.path.as_str(), finding.function.as_str(), finding.key) == *entry
    };
    let mut reported = BTreeSet::new();
    let mut errors: Vec<String> = found
        .iter()
        .filter(|finding| {
            !kept.iter().any(|entry| is_kept(finding, entry)) && !still.iter().any(|entry| is_still(finding, entry))
        })
        .filter(|finding| reported.insert(*finding))
        .map(ToString::to_string)
        .collect();
    for entry in kept {
        let (path, function, key, reason) = entry;
        if reason.trim().is_empty() {
            errors.push(format!(
                "READS_KEPT lists {} of `{path}` for the \"{key}\" key with no reason: say why the frame is not read there as the wire contract's type",
                named(function)
            ));
        }
        if !found.iter().any(|finding| is_kept(finding, entry)) {
            errors.push(format!(
                "READS_KEPT lists {} of `{path}`, kept because \"{reason}\", but it reads no frame by its \"{key}\" key now: remove the entry",
                named(function)
            ));
        }
    }
    for entry in still {
        if !found.iter().any(|finding| is_still(finding, entry)) {
            let (path, function, key) = entry;
            errors.push(format!(
                "STILL_FROM_JSON lists {} of `{path}` for the \"{key}\" key, but it builds no frame from a JSON literal with that key and reads none by it now: remove the entry",
                named(function)
            ));
        }
    }
    errors
}

/// What the file `end`, one end of a channel of frames, does around the
/// wire contract's types, read among the sources of its crate, `files`:
/// each frame it reads by its key, and each `json!` literal with a frame's
/// key. None where the file has no source outside its tests.
fn other_end_findings(end: &str, files: &[(String, String)]) -> Option<Vec<Finding>> {
    let read = read_code(files);
    let file = read
        .iter()
        .find(|file| !file.test_only && file.path == end && !file.code.is_empty())?;
    let mut found: Vec<Finding> = reads_by_frame_key(&file.code)
        .into_iter()
        .map(|(function, key)| Finding {
            path: end.to_owned(),
            function: function.to_owned(),
            key,
            around: Around::Read,
        })
        .collect();
    for (function, literal) in json_literals(&file.code) {
        if let Some(key) = frame_key(literal) {
            found.push(Finding {
                path: end.to_owned(),
                function: function.to_owned(),
                key,
                around: Around::Built,
            });
        }
    }
    Some(found)
}

/// Each `json!` literal outside tests, and outside the sources of the crate
/// `owner`, that is the frame that states a version.
fn version_frame_findings(files: &[(String, String)], owner: &str) -> Vec<Finding> {
    let owned = format!("{owner}/src/");
    let mut found = Vec::new();
    for file in read_code(files) {
        if file.test_only || file.path.starts_with(&owned) {
            continue;
        }
        for (function, literal) in json_literals(&file.code) {
            if states_a_version(literal) {
                found.push(Finding {
                    path: file.path.clone(),
                    function: function.to_owned(),
                    key: VERSION_KEY,
                    around: Around::StatesVersion,
                });
            }
        }
    }
    found
}

/// Whether `literal`, with the delimiters of its `json!`, is the frame that
/// states a version: an object whose one key is `"version"`. An object
/// that has a version among other keys, or inside another object, is some
/// other JSON.
fn states_a_version(literal: &[Token]) -> bool {
    let Some(inside) = literal.get(1..literal.len().saturating_sub(1)) else {
        return false;
    };
    let object = match inside {
        [Token::Punct('{'), object @ .., Token::Punct('}')] if group_end(inside, 0) == inside.len() => object,
        _ if literal.first() == Some(&Token::Punct('{')) => inside,
        _ => return false,
    };
    let mut entries = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < object.len() {
        match object[at] {
            Token::Punct('(' | '[' | '{') => {
                at = group_end(object, at).max(at + 1);
                continue;
            }
            Token::Punct(',') => {
                entries.push(&object[start..at]);
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    entries.push(&object[start.min(object.len())..]);
    entries.retain(|entry| !entry.is_empty());
    matches!(entries.as_slice(), [[Token::Text(key), Token::Punct(':'), ..]] if key == VERSION_KEY)
}

/// Each frame any non-test file of the shell's control channel reads by its
/// key outside tests.
fn shell_read_findings(src: &str, files: &[(String, String)]) -> Vec<Finding> {
    let channel = format!("{src}/{CONTROL_CHANNEL}/");
    let mut found = Vec::new();
    for file in read_code(files) {
        if file.test_only || !file.path.starts_with(&channel) {
            continue;
        }
        for (function, key) in reads_by_frame_key(&file.code) {
            found.push(Finding {
                path: file.path.clone(),
                function: function.to_owned(),
                key,
                around: Around::Read,
            });
        }
    }
    found
}

/// What is wrong with the shell's sources, `files` under `src`: each
/// function of its control channel that has a `json!` literal with an `op`
/// key, and each of the channel's own files that was not read. Test code is
/// not read.
fn shell_request_errors(src: &str, files: &[(String, String)]) -> Vec<String> {
    let channel = format!("{src}/{CONTROL_CHANNEL}/");
    let mut errors = Vec::new();
    let mut read_files = Vec::new();
    for file in read_code(files) {
        let Some(name) = file.path.strip_prefix(&channel) else {
            continue;
        };
        if file.test_only {
            continue;
        }
        read_files.push(name);
        for (function, literal) in json_literals(&file.code) {
            if has_an_op_key(literal) {
                errors.push(format!(
                    "{}: {} has a json! literal with an \"op\" key: a request of the control channel is built as a ControlRequest, not from a JSON literal",
                    file.path,
                    named(function)
                ));
            }
        }
    }
    for name in CHANNEL_FILES {
        if !read_files.contains(&name) {
            errors.push(format!(
                "{channel}{name} is not among the files read for the shell's control channel: CHANNEL_FILES names a file that is not there, or is test code"
            ));
        }
    }
    errors
}

/// Whether `literal` has an `op` key, as the string or by the name the
/// shell gives it, wherever in the literal it stands.
fn has_an_op_key(literal: &[Token]) -> bool {
    let named_op = |token: &Token| matches!(token, Token::Ident(name) if name == OP_KEY_NAME);
    (0..literal.len()).any(|at| match &literal[at..] {
        [Token::Text(text), Token::Punct(':'), ..] if text == "op" => true,
        [name, Token::Punct(':'), ..] | [name, Token::Punct(')'), Token::Punct(':'), ..] => named_op(name),
        _ => false,
    })
}

/// What Lever's sources, `files` under `src`, do around the wire
/// contract's types: each frame a carrier or the terminal's helper reads
/// by its key, and each `json!` literal with a frame's key outside the
/// functions `not_frames` names. With them, what is wrong with the lists:
/// a carrier with no source, no source of the service, and each entry of
/// `not_frames` whose function no longer has the literals it counts. Test
/// code is not read.
fn lever_frame_findings(
    src: &str,
    files: &[(String, String)],
    not_frames: &[(&str, &str, usize)],
) -> (Vec<Finding>, Vec<String>) {
    fn within<'a>(src: &str, path: &'a str) -> Option<&'a str> {
        path.strip_prefix(src)?.strip_prefix('/')
    }
    let mut found = Vec::new();
    let mut errors = Vec::new();
    let read = read_code(files);

    for reader in CARRIERS.into_iter().chain([TERMINAL_HELPER]) {
        let code = read
            .iter()
            .find(|file| !file.test_only && within(src, file.path) == Some(reader))
            .map_or_default(|file| file.code.as_slice());
        if code.is_empty() && CARRIERS.contains(&reader) {
            errors.push(format!(
                "{src}/{reader} has no source outside its tests: CARRIERS names a file that carries no frame"
            ));
        }
        for (function, key) in reads_by_frame_key(code) {
            found.push(Finding {
                path: format!("{src}/{reader}"),
                function: function.to_owned(),
                key,
                around: Around::Read,
            });
        }
    }

    let service = format!("{SERVICE}/");
    let mut read_the_service = false;
    let mut counted: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for file in read.iter().filter(|file| !file.test_only) {
        let Some(name) = within(src, file.path) else {
            continue;
        };
        let in_service = name.starts_with(&service);
        read_the_service |= in_service;
        if !in_service && name != TERMINAL_HELPER && !CARRIERS.contains(&name) {
            continue;
        }
        for (function, literal) in json_literals(&file.code) {
            let Some(key) = frame_key(literal) else {
                continue;
            };
            if not_frames
                .iter()
                .any(|(file, in_function, _)| *file == name && *in_function == function)
            {
                *counted.entry((name, function)).or_default() += 1;
            } else {
                found.push(Finding {
                    path: file.path.clone(),
                    function: function.to_owned(),
                    key,
                    around: Around::Built,
                });
            }
        }
    }
    if !read_the_service {
        errors.push(format!("no Rust source under `{src}/{SERVICE}`"));
    }
    for (file, function, count) in not_frames {
        let found = counted.get(&(*file, *function)).copied().unwrap_or_default();
        if found != *count {
            errors.push(format!(
                "NOT_FRAMES lists {count} json! literals with a frame's key in `{function}` of `{src}/{file}`, and it has {found}: the literals that are a wait's outcome and no frame are the ones the list names"
            ));
        }
    }
    (found, errors)
}

fn named(function: &str) -> String {
    if function.is_empty() {
        "code outside a function".to_owned()
    } else {
        format!("`{function}`")
    }
}

/// Each `json!` literal among `tokens`, with the name of the function it is
/// in. A literal inside another is part of that one.
fn json_literals(tokens: &[Token]) -> Vec<(&str, &[Token])> {
    let mut found = Vec::new();
    let mut function = "";
    let mut at = 0;
    while at < tokens.len() {
        match &tokens[at..] {
            [Token::Ident(keyword), Token::Ident(name), ..] if keyword == "fn" => {
                function = name;
                at += 2;
            }
            [Token::Ident(name), Token::Punct('!'), Token::Punct('(' | '[' | '{'), ..] if name == "json" => {
                let end = group_end(tokens, at + 2);
                found.push((function, &tokens[at + 2..end]));
                at = end;
            }
            _ => at += 1,
        }
    }
    found
}

/// The first of a frame's keys that `literal` has as a key: as a string
/// with a `:` after it.
fn frame_key(literal: &[Token]) -> Option<&'static str> {
    FRAME_KEYS.into_iter().find(|key| {
        literal
            .windows(2)
            .any(|pair| matches!(pair, [Token::Text(text), Token::Punct(':')] if text == key))
    })
}

/// Each place among `tokens` that reads a value by one of the keys of a
/// frame Lever sends, as an index (`["event"]`) or a lookup
/// (`.get("reply")`), with the name of the function it is in.
fn reads_by_frame_key(tokens: &[Token]) -> Vec<(&str, &'static str)> {
    let sent = |text: &str| SENT_FRAME_KEYS.into_iter().find(|key| *key == text);
    let mut found = Vec::new();
    let mut function = "";
    for at in 0..tokens.len() {
        match &tokens[at..] {
            [Token::Ident(keyword), Token::Ident(name), ..] if keyword == "fn" => function = name,
            [Token::Punct('['), Token::Text(text), Token::Punct(']'), ..] => {
                found.extend(sent(text).map(|key| (function, key)));
            }
            [
                Token::Punct('.'),
                Token::Ident(get),
                Token::Punct('('),
                Token::Text(text),
                Token::Punct(')'),
                ..,
            ] if get == "get" => found.extend(sent(text).map(|key| (function, key))),
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{code_tokens, without_test_items};

    fn reads(source: &str) -> Vec<(String, &'static str)> {
        reads_by_frame_key(&without_test_items(&code_tokens(source)))
            .into_iter()
            .map(|(function, key)| (function.to_owned(), key))
            .collect()
    }

    fn literal_keys(source: &str) -> Vec<(String, Option<&'static str>)> {
        json_literals(&without_test_items(&code_tokens(source)))
            .into_iter()
            .map(|(function, literal)| (function.to_owned(), frame_key(literal)))
            .collect()
    }

    fn key_of(literal: &str) -> Option<&'static str> {
        frame_key(&code_tokens(literal))
    }

    fn lever_frame_errors(src: &str, files: &[(String, String)], not_frames: &[(&str, &str, usize)]) -> Vec<String> {
        let (found, wrong) = lever_frame_findings(src, files, not_frames);
        let mut errors = finding_errors(&found, &[], &[]);
        errors.extend(wrong);
        errors
    }

    fn lever(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files
            .iter()
            .map(|(path, source)| (format!("lever/src/{path}"), (*source).to_owned()))
            .collect()
    }

    const QUIET_CARRIERS: [(&str, &str); 3] = [
        ("server.rs", "use crate::channel;\npub fn run() {}\n"),
        ("channel.rs", "fn send(frame: &ServerMessage) {}\n"),
        ("service/mod.rs", "mod waits;\nfn run() {}\n"),
    ];

    #[test]
    fn the_socket_loop_and_a_peers_connection_read_no_frame_by_its_key() {
        assert_eq!(
            reads("fn sent() { if b.message[\"event\"].as_str() == Some(\"done\") {} }"),
            [("sent".to_owned(), "event")],
            "an index by a frame's key is a read"
        );
        assert_eq!(
            reads("fn kind() {\n    let kind = reply\n        .get( \"reply\" )\n        .and_then(Value::as_str);\n}"),
            [("kind".to_owned(), "reply")],
            "a lookup by a frame's key is a read"
        );
        assert_eq!(
            reads("snapshot[ \"reply\" ] = old;\nlet e = m[\"event\"\n];\nlet f = m . get ( \"event\" ) ;"),
            [
                (String::new(), "reply"),
                (String::new(), "event"),
                (String::new(), "event")
            ],
            "a key may stand apart from its brackets"
        );
        assert_eq!(
            reads(
                "let v = json!({ \"event\": name });\nlet w = m[\"events\"];\nlet x = [\"event\", \"reply\"];\nlet y = get(\"reply\");"
            ),
            [],
            "a key in a literal, a longer key, a list of names, and a call that is no lookup are no read"
        );
        assert_eq!(
            reads(concat!(
                "// m[\"event\"] and m.get(\"reply\")\n",
                "const NOTE: &str = \"m[\\\"event\\\"]\";\n",
                "const RAW: &str = r#\"m.get(\"reply\")\"#;\n",
                "#[cfg(test)]\nmod tests { fn t(m: &Value) { let _ = m[\"event\"]; } }\n",
            )),
            [],
            "a comment, a string, and a test read nothing"
        );

        let mut files = lever(&QUIET_CARRIERS);
        assert_eq!(lever_frame_errors("lever/src", &files, &[]), Vec::<String>::new());

        files[0]
            .1
            .push_str("fn pump(b: &Sent) -> bool { b.message[\"event\"].as_str() == Some(\"done\") }\n");
        files[1]
            .1
            .push_str("fn kind(reply: &Value) -> Option<&str> { reply.get(\"reply\").and_then(Value::as_str) }\n");
        files.extend(lever(&[(
            "service/socket.rs",
            "fn kind(reply: &Value) -> Option<&str> { reply.get(\"reply\").and_then(Value::as_str) }\n",
        )]));
        assert_eq!(
            lever_frame_errors("lever/src", &files, &[]),
            [
                "lever/src/server.rs: `pump` reads a frame by its \"event\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                "lever/src/channel.rs: `kind` reads a frame by its \"reply\" key: a frame is read as the wire contract's type, not by a key of its JSON",
            ]
        );

        let only_tests = lever(&[
            ("server.rs", "#[cfg(test)]\nmod tests { fn t() {} }\n"),
            ("service/mod.rs", "fn run() {}\n"),
        ]);
        assert_eq!(
            lever_frame_errors("lever/src", &only_tests, &[]),
            [
                "lever/src/server.rs has no source outside its tests: CARRIERS names a file that carries no frame",
                "lever/src/channel.rs has no source outside its tests: CARRIERS names a file that carries no frame",
            ]
        );
    }

    fn errors_of(found: &[Finding]) -> Vec<String> {
        finding_errors(found, &[], &[])
    }

    #[test]
    fn the_terminals_helper_reads_no_frame_by_its_key_but_where_a_reason_keeps_it() {
        let mut files = lever(&QUIET_CARRIERS);
        files.extend(lever(&[(
            "terminal_pipe.rs",
            concat!(
                "fn send_terminal_text(stream: &mut UnixStream) -> Result<(), String> {\n",
                "    let reply: Value = frames::read_frame(stream, MAX)?;\n",
                "    if reply.get(\"reply\").and_then(Value::as_str) == Some(\"error\") {\n",
                "        return Err(reply.get(\"message\").and_then(Value::as_str).unwrap_or(\"rejected\").to_owned());\n",
                "    }\n",
                "    Ok(())\n",
                "}\n",
                "#[cfg(test)]\nmod tests { fn t(m: &Value) { let _ = m[\"event\"]; } }\n",
            ),
        )]));
        let (found, wrong) = lever_frame_findings("lever/src", &files, &[]);
        assert_eq!(wrong, Vec::<String>::new());
        assert_eq!(
            errors_of(&found),
            [
                "lever/src/terminal_pipe.rs: `send_terminal_text` reads a frame by its \"reply\" key: a frame is read as the wire contract's type, not by a key of its JSON"
            ]
        );

        let kept = [(
            "lever/src/terminal_pipe.rs",
            "send_terminal_text",
            "reply",
            "an event that came first would be told from the reply",
        )];
        assert_eq!(finding_errors(&found, &kept, &[]), Vec::<String>::new());

        files.last_mut().unwrap().1.push_str(
            "fn wait(stream: &mut UnixStream) -> bool { read(stream)[\"event\"] == \"done\" }\nfn ask() -> Value { json!({ \"reply\": \"ok\" }) }\n",
        );
        let (more, _) = lever_frame_findings("lever/src", &files, &[]);
        assert_eq!(
            finding_errors(&more, &kept, &[]),
            [
                "lever/src/terminal_pipe.rs: `wait` reads a frame by its \"event\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                "lever/src/terminal_pipe.rs: `ask` has a json! literal with a \"reply\" key: a frame is built from the wire contract's types, not from a JSON literal",
            ]
        );
        let built = [("lever/src/terminal_pipe.rs", "ask", "reply", "a literal is no read")];
        let errors = finding_errors(&more, &built, &[]);
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert_eq!(
            errors[3],
            "READS_KEPT lists `ask` of `lever/src/terminal_pipe.rs`, kept because \"a literal is no read\", but it reads no frame by its \"reply\" key now: remove the entry"
        );

        let (typed, _) = lever_frame_findings("lever/src", &lever(&QUIET_CARRIERS), &[]);
        let unexplained = [(kept[0].0, kept[0].1, kept[0].2, " ")];
        assert_eq!(
            finding_errors(&typed, &kept, &[]),
            [
                "READS_KEPT lists `send_terminal_text` of `lever/src/terminal_pipe.rs`, kept because \"an event that came first would be told from the reply\", but it reads no frame by its \"reply\" key now: remove the entry"
            ]
        );
        assert_eq!(
            finding_errors(&found, &unexplained, &[]),
            [
                "READS_KEPT lists `send_terminal_text` of `lever/src/terminal_pipe.rs` for the \"reply\" key with no reason: say why the frame is not read there as the wire contract's type"
            ]
        );
    }

    #[test]
    fn the_frame_that_states_a_version_is_written_by_crowbar_ipc_alone() {
        let states = |literal: &str| states_a_version(&code_tokens(literal));
        for frame in [
            r#"({ "version": 1 })"#,
            r#"({"version": PROTOCOL_VERSION})"#,
            "({\n    \"version\" : u64::from(version),\n})",
            r#"[{ "version": frames::VERSION_1 }]"#,
            r#"{ "version": 1 }"#,
        ] {
            assert!(states(frame), "{frame}");
        }
        for other in [
            r#"({ "name": "crowbar", "version": LEVER_VERSION })"#,
            r#"({ "version": 1, "instances": [] })"#,
            r#"({ "clientInfo": { "version": "1.0" } })"#,
            r#"({ "properties": { "version": { "type": "string" } }, "required": ["version"] })"#,
            r#"({ "versions": [1] })"#,
            r#"({ "kind": "version" })"#,
            r#"(["version", 1])"#,
            r#"("version")"#,
            r#"({})"#,
            r#"()"#,
        ] {
            assert!(!states(other), "{other}");
        }

        let files: Vec<(String, String)> = [
            (
                "libs/crowbar-ipc/src/frames/codec.rs",
                "pub fn version_frame(version: u32) -> Vec<u8> { encode_frame(&json!({ \"version\": version })) }\n",
            ),
            (
                "lever/client/src/connection.rs",
                concat!(
                    "fn exchange_versions(&mut self) { self.stream.write_all(&encode_frame(&json!({ \"version\": VERSION_1 }))); }\n",
                    "fn typed(&mut self) { self.stream.write_all(&version_frame(VERSION_1)); }\n",
                    "// json!({ \"version\": 1 })\n",
                    "const STATED: &str = r#\"json!({ \"version\": 1 })\"#;\n",
                    "#[cfg(test)]\nmod tests { fn peer() -> Value { json!({ \"version\": 1 }) } }\n",
                ),
            ),
            (
                "apps/shell/src/compositor/mod.rs",
                "mod fulcrum;\n#[cfg(test)]\nmod contract;\n",
            ),
            (
                "apps/shell/src/compositor/fulcrum.rs",
                "fn connect(&mut self) { self.send(&serde_json::json!({ \"version\": CONTROL_VERSION })); }\n",
            ),
            (
                "apps/shell/src/compositor/contract.rs",
                "fn stated() -> Value { json!({ \"version\": 1 }) }\n",
            ),
            (
                "lever/src/mcp.rs",
                "fn server_info() -> Value { json!({ \"serverInfo\": { \"name\": \"crowbar\", \"version\": LEVER_VERSION } }) }\n",
            ),
        ]
        .iter()
        .map(|&(path, source)| (path.to_owned(), source.to_owned()))
        .collect();
        let found = version_frame_findings(&files, "libs/crowbar-ipc");
        assert_eq!(
            errors_of(&found),
            [
                "lever/client/src/connection.rs: `exchange_versions` has a json! literal that is the frame that states a version: `libs/crowbar-ipc` alone writes that frame, so ask `crowbar_ipc::frames` for it",
                "apps/shell/src/compositor/fulcrum.rs: `connect` has a json! literal that is the frame that states a version: `libs/crowbar-ipc` alone writes that frame, so ask `crowbar_ipc::frames` for it",
            ]
        );
        assert_eq!(
            lever_frame_errors("lever/src", &lever(&QUIET_CARRIERS), &[]),
            Vec::<String>::new(),
            "the rules of a frame's own keys say nothing of the frame that states a version"
        );

        let still = [
            ("lever/client/src/connection.rs", "exchange_versions", "version"),
            ("apps/shell/src/compositor/fulcrum.rs", "connect", "version"),
        ];
        assert_eq!(finding_errors(&found, &[], &still), Vec::<String>::new());
        assert_eq!(finding_errors(&found, &[], &still[..1]).len(), 1);
        assert_eq!(
            finding_errors(&found[..1], &[], &still),
            [
                "STILL_FROM_JSON lists `connect` of `apps/shell/src/compositor/fulcrum.rs` for the \"version\" key, but it builds no frame from a JSON literal with that key and reads none by it now: remove the entry"
            ]
        );
    }

    #[test]
    fn the_unlock_helper_builds_no_request_from_a_json_literal_and_reads_no_reply_by_its_key() {
        const END: &str = "base/helpers/src/unlock.rs";
        let helpers = |unlock: &str| -> Vec<(String, String)> {
            [
                ("base/helpers/src/main.rs", "mod unlock;\nmod keyring;\n"),
                (END, unlock),
                (
                    "base/helpers/src/keyring.rs",
                    "fn ask() -> Value { json!({ \"op\": \"elsewhere\" }) }\n",
                ),
            ]
            .iter()
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect()
        };
        let by_hand = helpers(concat!(
            "fn tell_compositor(path: &Path, op: &str) -> Result<(), String> {\n",
            "    frames::write_frame(&mut connection, &json!({ \"op\": op }))?;\n",
            "    let reply: Value = frames::read_frame(&mut connection, MAX)?;\n",
            "    if reply[\"reply\"] == \"ok\" { Ok(()) } else { Err(reply[\"message\"].to_string()) }\n",
            "}\n",
            "#[cfg(test)]\nmod tests { fn served() -> Value { json!({ \"op\": \"unlock\" }) } }\n",
        ));
        let found = other_end_findings(END, &by_hand).unwrap();
        assert_eq!(
            errors_of(&found),
            [
                "base/helpers/src/unlock.rs: `tell_compositor` reads a frame by its \"reply\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                "base/helpers/src/unlock.rs: `tell_compositor` has a json! literal with a \"op\" key: a frame is built from the wire contract's types, not from a JSON literal",
            ]
        );
        let still = [(END, "tell_compositor", "reply"), (END, "tell_compositor", "op")];
        assert_eq!(finding_errors(&found, &[], &still), Vec::<String>::new());

        let typed = helpers(concat!(
            "fn tell_compositor(path: &Path, op: &str) -> Result<(), String> {\n",
            "    frames::write_frame(&mut connection, &AuthorityRequest { op })?;\n",
            "    match frames::read_frame(&mut connection, MAX)? { AuthorityReply::Done => Ok(()), AuthorityReply::Refused(why) => Err(why) }\n",
            "}\n",
        ));
        let found = other_end_findings(END, &typed).unwrap();
        assert_eq!(errors_of(&found), Vec::<String>::new());
        assert_eq!(
            finding_errors(&found, &[], &still[..1]),
            [
                "STILL_FROM_JSON lists `tell_compositor` of `base/helpers/src/unlock.rs` for the \"reply\" key, but it builds no frame from a JSON literal with that key and reads none by it now: remove the entry"
            ]
        );

        let only_tests = helpers("#[cfg(test)]\nmod tests { fn t() {} }\n");
        assert!(other_end_findings(END, &only_tests).is_none());
        assert!(other_end_findings(END, &helpers("")[..1]).is_none());
    }

    #[test]
    fn lever_builds_no_reply_event_or_request_from_a_json_literal() {
        assert_eq!(key_of(r#"({ "reply": "ok" })"#), Some("reply"), "a reply is a frame");
        assert_eq!(
            key_of("({\n    \"event\" : state,\n    \"thread\": tid,\n})"),
            Some("event"),
            "a key may stand apart from its colon"
        );
        assert_eq!(key_of(r#"({ "op": "send", "text": text })"#), Some("op"));
        assert_eq!(key_of(r#"({ "name": name, "path": "reply" })"#), None);
        assert_eq!(key_of(r#"({ "replying": true, "events": [] })"#), None);

        let sample = "fn first() -> Value {\n    json!({ \"reply\": \")\" })\n}\n\n#[cfg(test)]\nmod tests;\n\nfn second() {\n    let v = json!({ \"a\": (1, 2) });\n}\n\n#[cfg(test)]\nmod more {\n    fn third() { json!({ \"op\": \"}\" }); }\n}\n";
        assert_eq!(
            literal_keys(sample),
            [("first".to_owned(), Some("reply")), ("second".to_owned(), None)],
            "tests are cut out, and a delimiter in a string closes nothing"
        );
        assert_eq!(
            literal_keys(concat!(
                "// json!({ \"reply\": \"in a comment\" })\n",
                "fn third() -> &'static str { r#\"json!({ \"event\": \"in text\" })\"# }\n",
                "fn fourth() { send(serde_json::json! { \"thread\": tid, \"op\" : name }); }\n",
                "fn fifth() { send(json![{ \"wrapped\": { \"event\": name } }]); }\n",
                "fn sixth() { send(my_json!({ \"reply\": \"ok\" })); }\n",
            )),
            [("fourth".to_owned(), Some("op")), ("fifth".to_owned(), Some("event"))],
            "a comment and text hold no literal, and a literal is one whatever encloses it"
        );

        let not_frames = [
            ("service/waits/spec.rs", "format_timeout_json", 1),
            ("service/later/mod.rs", "later_wait_came", 2),
        ];
        let mut files = lever(&QUIET_CARRIERS);
        files.extend(lever(&[
            (
                "service/waits/mod.rs",
                "mod spec;\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\nmod canned;\n",
            ),
            (
                "service/waits/spec.rs",
                "fn format_timeout_json(ms: u64) -> String { json!({ \"event\": \"timeout\", \"ms\": ms }).to_string() }\n",
            ),
            (
                "service/waits/tests.rs",
                "fn canned() -> Value { json!({ \"reply\": \"ok\" }) }\n",
            ),
            (
                "service/waits/canned.rs",
                "fn canned() -> Value { json!({ \"op\": \"send\" }) }\n",
            ),
            (
                "service/later/mod.rs",
                concat!(
                    "fn later_wait_came(name: &str) -> (Value, Value) {\n",
                    "    (json!({ \"event\": name }), json!({ \"event\": name, \"kept\": true }))\n",
                    "}\n",
                    "fn plain() -> Value { json!({ \"name\": \"reply\" }) }\n",
                    "#[cfg(test)]\nmod tests { fn canned() -> Value { json!({ \"reply\": \"ok\" }) } }\n",
                ),
            ),
            (
                "terminal_pipe.rs",
                "fn hello() -> Hello { Hello::new() }\n",
            ),
            (
                "acp/mod.rs",
                "fn request() -> Value { json!({ \"op\": \"session/new\" }) }\n",
            ),
        ]));
        assert_eq!(
            lever_frame_errors("lever/src", &files, &not_frames),
            Vec::<String>::new()
        );

        let mut built = files.clone();
        built.extend(lever(&[
            (
                "service/socket.rs",
                "fn refuse() -> Value { json!({ \"reply\": \"error\" }) }\nfn tell(name: &str) -> Value {\n    json!({\n        \"event\" : name,\n    })\n}\n",
            ),
            (
                "service/shares/tests.rs",
                "fn ask() -> Value { json!({ \"op\": \"send\", \"text\": \"hi\" }) }\n",
            ),
        ]));
        for (path, source) in &mut built {
            match path.as_str() {
                "lever/src/terminal_pipe.rs" => {
                    source.push_str("fn ask() -> Value { json!({ \"op\": \"send\", \"text\": \"hi\" }) }\n");
                }
                "lever/src/channel.rs" => source.push_str("fn done() -> Value { json!({ \"event\": \"done\" }) }\n"),
                "lever/src/server.rs" => {
                    source.push_str("const OK: fn() -> Value = || json!({ \"reply\": \"ok\" });\n");
                }
                _ => {}
            }
        }
        built.sort();
        assert_eq!(
            lever_frame_errors("lever/src", &built, &not_frames),
            [
                "lever/src/channel.rs: `done` has a json! literal with a \"event\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/server.rs: `run` has a json! literal with a \"reply\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/service/shares/tests.rs: `ask` has a json! literal with a \"op\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/service/socket.rs: `refuse` has a json! literal with a \"reply\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/service/socket.rs: `tell` has a json! literal with a \"event\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/terminal_pipe.rs: `ask` has a json! literal with a \"op\" key: a frame is built from the wire contract's types, not from a JSON literal",
            ]
        );

        let mut another = files.clone();
        for (path, source) in &mut another {
            if path == "lever/src/service/waits/spec.rs" {
                source.push_str("fn format_timeout_json_again() -> Value { json!({ \"event\": \"timeout\" }) }\n");
                *source = source.replacen("fn format_timeout_json(", "fn format_timeout(", 1);
            }
            if path == "lever/src/service/later/mod.rs" {
                source.push_str("fn later_wait_came_again(name: &str) -> Value { later_wait_came(name).0 }\n");
                *source = source.replacen("json!({ \"event\": name })", "json!({ \"name\": name })", 1);
            }
        }
        assert_eq!(
            lever_frame_errors("lever/src", &another, &not_frames),
            [
                "lever/src/service/waits/spec.rs: `format_timeout` has a json! literal with a \"event\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/service/waits/spec.rs: `format_timeout_json_again` has a json! literal with a \"event\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "NOT_FRAMES lists 1 json! literals with a frame's key in `format_timeout_json` of `lever/src/service/waits/spec.rs`, and it has 0: the literals that are a wait's outcome and no frame are the ones the list names",
                "NOT_FRAMES lists 2 json! literals with a frame's key in `later_wait_came` of `lever/src/service/later/mod.rs`, and it has 1: the literals that are a wait's outcome and no frame are the ones the list names",
            ]
        );

        let no_service = lever(&QUIET_CARRIERS[..2]);
        assert_eq!(
            lever_frame_errors("lever/src", &no_service, &[]),
            ["no Rust source under `lever/src/service`"]
        );
    }

    const SHELL_SAMPLE: &str = r###"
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

    fn shell(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut files: Vec<(String, String)> = files
            .iter()
            .map(|(path, source)| (format!("apps/shell/src/{path}"), (*source).to_owned()))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn the_shell_builds_no_control_request_from_a_json_literal() {
        let sample = shell(&[("compositor/mod.rs", SHELL_SAMPLE)]);
        let read = read_code(&sample);
        let test_modules: Vec<&str> = read[0]
            .declares
            .iter()
            .filter(|module| module.test_only)
            .map(|module| module.name.as_str())
            .collect();
        assert_eq!(test_modules, ["tests"], "a module declared for its tests alone");
        let literals = json_literals(&read[0].code);
        assert_eq!(
            literals.iter().map(|(function, _)| *function).collect::<Vec<_>>(),
            ["first", "second", "second", "fourth", "fourth", "fifth"],
            "tests, comments, and text hold no literal, and a delimiter in a string or a character closes nothing"
        );
        assert_eq!(
            literals
                .iter()
                .filter(|(_, literal)| has_an_op_key(literal))
                .map(|(function, _)| *function)
                .collect::<Vec<_>>(),
            ["first", "fourth", "fourth", "fifth"],
            "an op key is a request's, wherever it stands and however it is named, and an op that is a value is not"
        );

        let kept = shell(&[
            ("main.rs", "mod agent;\nmod compositor;\n#[cfg(test)]\nmod checks;\n"),
            (
                "compositor/mod.rs",
                "mod client;\nmod fulcrum;\nmod protocol;\n#[cfg(test)]\nmod contract;\n#[cfg(test)]\nmod tests;\n",
            ),
            (
                "compositor/client.rs",
                "mod parts;\nfn send(request: &ControlRequest) -> Value { json!({ \"reply\": \"op\", \"ops\": [] }) }\n",
            ),
            (
                "compositor/client/parts.rs",
                "#[cfg(test)]\nmod canned;\nfn part() {}\n#[cfg(test)]\nmod tests { fn t() -> Value { json!({ \"op\": \"focus\" }) } }\n",
            ),
            (
                "compositor/client/parts/canned.rs",
                "fn canned() -> Value { json!({ \"op\": \"focus\" }) }\n",
            ),
            (
                "compositor/fulcrum.rs",
                "fn focus() -> ControlRequest { ControlRequest::Focus }\n",
            ),
            ("compositor/protocol.rs", "pub(crate) const OP_KEY: &str = \"op\";\n"),
            (
                "compositor/contract.rs",
                "mod wire;\nfn canned() -> Value { json!({ \"op\": \"focus\" }) }\n",
            ),
            (
                "compositor/contract/wire.rs",
                "fn canned() -> Value { json!({ (OP_KEY): \"focus\" }) }\n",
            ),
            (
                "compositor/tests.rs",
                "fn canned() -> Value { json!({ \"op\": \"focus\" }) }\n",
            ),
            ("agent/mod.rs", "fn ask() -> Value { json!({ \"op\": \"send\" }) }\n"),
            ("checks.rs", "fn canned() -> Value { json!({ \"op\": \"focus\" }) }\n"),
        ]);
        assert_eq!(shell_request_errors("apps/shell/src", &kept), Vec::<String>::new());

        let mut built = kept.clone();
        for (path, source) in &mut built {
            match path.as_str() {
                "apps/shell/src/compositor/fulcrum.rs" => {
                    source.push_str(
                        "fn close(id: u64) -> Value { serde_json::json!({ \"thread\": id, \"op\" : \"close\" }) }\n",
                    );
                }
                "apps/shell/src/compositor/client/parts.rs" => {
                    source.push_str("fn named(name: &str) -> Value { json!([{ (OP_KEY): name }]) }\n");
                }
                "apps/shell/src/compositor/mod.rs" => {
                    *source = source.replacen("#[cfg(test)]\nmod tests;", "mod tests;", 1);
                    source.push_str("fn nested() -> Value { json! { \"request\": { \"op\": \"nested\" } } }\n");
                }
                _ => {}
            }
        }
        assert_eq!(
            shell_request_errors("apps/shell/src", &built),
            [
                "apps/shell/src/compositor/client/parts.rs: `named` has a json! literal with an \"op\" key: a request of the control channel is built as a ControlRequest, not from a JSON literal",
                "apps/shell/src/compositor/fulcrum.rs: `close` has a json! literal with an \"op\" key: a request of the control channel is built as a ControlRequest, not from a JSON literal",
                "apps/shell/src/compositor/mod.rs: `nested` has a json! literal with an \"op\" key: a request of the control channel is built as a ControlRequest, not from a JSON literal",
                "apps/shell/src/compositor/tests.rs: `canned` has a json! literal with an \"op\" key: a request of the control channel is built as a ControlRequest, not from a JSON literal",
            ]
        );

        let mut unread = kept.clone();
        unread.retain(|(path, _)| path != "apps/shell/src/compositor/protocol.rs");
        for (path, source) in &mut unread {
            if path == "apps/shell/src/compositor/mod.rs" {
                *source = source.replacen("mod fulcrum;", "#[cfg(test)]\nmod fulcrum;", 1);
            }
        }
        assert_eq!(
            shell_request_errors("apps/shell/src", &unread),
            [
                "apps/shell/src/compositor/fulcrum.rs is not among the files read for the shell's control channel: CHANNEL_FILES names a file that is not there, or is test code",
                "apps/shell/src/compositor/protocol.rs is not among the files read for the shell's control channel: CHANNEL_FILES names a file that is not there, or is test code",
            ]
        );
    }

    #[test]
    fn the_shell_reads_no_control_channel_frame_by_its_key() {
        let typed = shell(&[
            ("compositor/mod.rs", "mod fulcrum;\nmod protocol;\n"),
            (
                "compositor/fulcrum.rs",
                "fn exchange(text: &str) -> IncomingMessage { serde_json::from_str(text).unwrap() }\n#[cfg(test)]\nmod tests { fn t(m: &Value) { let _ = m[\"reply\"]; } }\n",
            ),
            (
                "compositor/protocol.rs",
                "pub(super) enum IncomingMessage { Event, Reply }\n",
            ),
        ]);
        assert_eq!(
            errors_of(&shell_read_findings("apps/shell/src", &typed)),
            Vec::<String>::new()
        );

        let by_key = shell(&[
            ("compositor/mod.rs", "mod fulcrum;\nmod protocol;\n"),
            (
                "compositor/fulcrum.rs",
                concat!(
                    "fn exchange(message: &Value) -> bool {\n",
                    "    message.get(\"event\").is_some() || message[\"reply\"].is_string()\n",
                    "}\n",
                ),
            ),
            (
                "compositor/protocol.rs",
                "fn shell_event(message: &Value) -> Option<&str> { message.get(\"event\")?.as_str() }\n",
            ),
        ]);
        let found = shell_read_findings("apps/shell/src", &by_key);
        assert_eq!(
            errors_of(&found),
            [
                "apps/shell/src/compositor/fulcrum.rs: `exchange` reads a frame by its \"event\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                "apps/shell/src/compositor/fulcrum.rs: `exchange` reads a frame by its \"reply\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                "apps/shell/src/compositor/protocol.rs: `shell_event` reads a frame by its \"event\" key: a frame is read as the wire contract's type, not by a key of its JSON",
            ]
        );
        let still = [
            ("apps/shell/src/compositor/fulcrum.rs", "exchange", "event"),
            ("apps/shell/src/compositor/fulcrum.rs", "exchange", "reply"),
            ("apps/shell/src/compositor/protocol.rs", "shell_event", "event"),
        ];
        assert_eq!(finding_errors(&found, &[], &still), Vec::<String>::new());
        assert_eq!(
            finding_errors(&shell_read_findings("apps/shell/src", &typed), &[], &still[..1]),
            [
                "STILL_FROM_JSON lists `exchange` of `apps/shell/src/compositor/fulcrum.rs` for the \"event\" key, but it builds no frame from a JSON literal with that key and reads none by it now: remove the entry"
            ]
        );

        let third_file = shell(&[
            (
                "compositor/mod.rs",
                "mod client;\nmod fulcrum;\nmod protocol;\n#[cfg(test)]\nmod contract;\n",
            ),
            ("compositor/fulcrum.rs", "fn ok() {}\n"),
            ("compositor/protocol.rs", "fn ok() {}\n"),
            (
                "compositor/client.rs",
                "fn read_reply(frame: &Value) -> Option<&str> { frame.get(\"reply\")?.as_str() }\n",
            ),
            (
                "compositor/contract.rs",
                "fn canned(frame: &Value) -> Option<&str> { frame.get(\"reply\")?.as_str() }\n",
            ),
        ]);
        assert_eq!(
            errors_of(&shell_read_findings("apps/shell/src", &third_file)),
            [
                "apps/shell/src/compositor/client.rs: `read_reply` reads a frame by its \"reply\" key: a frame is read as the wire contract's type, not by a key of its JSON",
            ]
        );
    }
}
