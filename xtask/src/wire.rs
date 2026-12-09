// SPDX-License-Identifier: MIT
//! What goes over a socket is built from the wire contract's types, read
//! from the sources of the programs that send it. Lever's service, its
//! socket loop, a peer's connection, and the terminal's helper make no
//! reply, event, or request from a `json!` literal, and the socket loop and
//! a peer's connection read no frame by its `reply` or `event` key. Every
//! request the shell sends over its control channel is a `ControlRequest`:
//! no code of that channel builds one from a `json!` literal with an `op`
//! key.

use std::{collections::BTreeMap, path::Path};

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
const CARRIERS: [&str; 2] = ["main.rs", "channel.rs"];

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

/// The shell's sources, from the repository root.
const SHELL_SOURCE: &str = "apps/shell/src";

/// The directory of the shell's sources that holds its control channel.
const CONTROL_CHANNEL: &str = "compositor";

/// The files of the control channel that send its requests and name them.
const CHANNEL_FILES: [&str; 2] = ["fulcrum.rs", "protocol.rs"];

/// The name the shell's sources give the key that says what a request is.
const OP_KEY_NAME: &str = "OP_KEY";

pub(crate) fn check_wire_literals(repo_root: &Path, errors: &mut Vec<String>) {
    match read_sources(repo_root, &repo_root.join(LEVER_SOURCE)) {
        Ok(files) => errors.extend(lever_frame_errors(LEVER_SOURCE, &files, &NOT_FRAMES)),
        Err(err) => errors.push(err),
    }
    match read_sources(repo_root, &repo_root.join(SHELL_SOURCE)) {
        Ok(files) => errors.extend(shell_request_errors(SHELL_SOURCE, &files)),
        Err(err) => errors.push(err),
    }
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

/// What is wrong with Lever's sources, `files` under `src`: each frame a
/// carrier reads by its key, each `json!` literal with a frame's key
/// outside the functions `not_frames` names, and each entry of `not_frames`
/// whose function no longer has the literals it counts. Test code is not
/// read.
fn lever_frame_errors(src: &str, files: &[(String, String)], not_frames: &[(&str, &str, usize)]) -> Vec<String> {
    fn within<'a>(src: &str, path: &'a str) -> Option<&'a str> {
        path.strip_prefix(src)?.strip_prefix('/')
    }
    let mut errors = Vec::new();
    let read = read_code(files);

    for carrier in CARRIERS {
        let code = read
            .iter()
            .find(|file| !file.test_only && within(src, file.path) == Some(carrier))
            .map(|file| file.code.as_slice())
            .unwrap_or_default();
        if code.is_empty() {
            errors.push(format!(
                "{src}/{carrier} has no source outside its tests: CARRIERS names a file that carries no frame"
            ));
        }
        for (function, key) in reads_by_frame_key(code) {
            errors.push(format!(
                "{src}/{carrier}: {} reads a frame by its \"{key}\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                named(function)
            ));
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
                errors.push(format!(
                    "{}: {} has a json! literal with a \"{key}\" key: a frame is built from the wire contract's types, not from a JSON literal",
                    file.path,
                    named(function)
                ));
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
    errors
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

    fn lever(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files
            .iter()
            .map(|(path, source)| (format!("lever/src/{path}"), (*source).to_owned()))
            .collect()
    }

    const QUIET_CARRIERS: [(&str, &str); 3] = [
        (
            "main.rs",
            "mod channel;\nmod service;\nmod terminal_pipe;\nfn main() {}\n",
        ),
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
                "lever/src/main.rs: `pump` reads a frame by its \"event\" key: a frame is read as the wire contract's type, not by a key of its JSON",
                "lever/src/channel.rs: `kind` reads a frame by its \"reply\" key: a frame is read as the wire contract's type, not by a key of its JSON",
            ]
        );

        let only_tests = lever(&[
            ("main.rs", "#[cfg(test)]\nmod tests { fn t() {} }\n"),
            ("service/mod.rs", "fn run() {}\n"),
        ]);
        assert_eq!(
            lever_frame_errors("lever/src", &only_tests, &[]),
            [
                "lever/src/main.rs has no source outside its tests: CARRIERS names a file that carries no frame",
                "lever/src/channel.rs has no source outside its tests: CARRIERS names a file that carries no frame",
            ]
        );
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
                "lever/src/main.rs" => source.push_str("const OK: fn() -> Value = || json!({ \"reply\": \"ok\" });\n"),
                _ => {}
            }
        }
        built.sort();
        assert_eq!(
            lever_frame_errors("lever/src", &built, &not_frames),
            [
                "lever/src/channel.rs: `done` has a json! literal with a \"event\" key: a frame is built from the wire contract's types, not from a JSON literal",
                "lever/src/main.rs: `main` has a json! literal with a \"reply\" key: a frame is built from the wire contract's types, not from a JSON literal",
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
}
