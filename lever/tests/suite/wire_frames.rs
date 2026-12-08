//! What Lever sends and takes on its sockets is built from the wire
//! contract's types, read from Lever's own source: the service, the socket
//! loop, a peer's connection, and the terminal's helper make no reply, event,
//! or request from a `json!` literal, and the socket loop and a peer's
//! connection read no frame by its `reply` or `event` key.

use std::fs;
use std::path::{Path, PathBuf};

const FRAME_KEYS: [&str; 3] = ["reply", "event", "op"];

/// The keys that say what a frame Lever sends is.
const SENT_FRAME_KEYS: [&str; 2] = ["reply", "event"];

/// The files that carry a frame from the service to a peer's socket.
const CARRIERS: [&str; 2] = ["main.rs", "channel.rs"];

/// The `json!` literals that carry one of a frame's keys and are no frame:
/// each is what a wait returns to the Agent as the text of a tool's result,
/// or keeps until its thread is free, and its `event` names what happened on
/// the machine. The file, the function, and how many literals it has.
const NOT_FRAMES: [(&str, &str, usize); 5] = [
    ("service/machine_events.rs", "format_machine_event_json", 3),
    ("service/waits/spec.rs", "format_window_event_json", 1),
    ("service/waits/spec.rs", "format_process_event_json", 1),
    ("service/waits/spec.rs", "format_timeout_json", 1),
    ("service/later/mod.rs", "later_wait_came", 2),
];

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("read a source directory") {
            let path = entry.expect("read a directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Where the group that opens at `open` closes, past its closing delimiter.
/// Delimiters inside string literals are not counted.
fn group_end(source: &str, open: usize) -> usize {
    let bytes = source.as_bytes();
    let (opens, closes) = match bytes[open] {
        b'(' => (b'(', b')'),
        b'{' => (b'{', b'}'),
        other => panic!("no group opens with {:?}", other as char),
    };
    let mut depth = 0usize;
    let mut at = open;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    if bytes[at] == b'\\' {
                        at += 1;
                    }
                    at += 1;
                }
            }
            byte if byte == opens => depth += 1,
            byte if byte == closes => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
        at += 1;
    }
    panic!("a group that opens at byte {open} never closes");
}

/// The source without its tests: a `#[cfg(test)]` module written in the
/// file is cut out, and one declared for a file of its own is left, since
/// that file is not read.
fn without_tests(source: &str) -> String {
    let marker = "#[cfg(test)]";
    let mut kept = String::new();
    let mut rest = source;
    while let Some(at) = rest.find(marker) {
        kept.push_str(&rest[..at]);
        let after = &rest[at + marker.len()..];
        let item_end = after.find([';', '{']).unwrap_or(after.len());
        rest = if after[item_end..].starts_with('{') {
            &after[group_end(after, item_end)..]
        } else {
            &after[(item_end + 1).min(after.len())..]
        };
    }
    kept.push_str(rest);
    kept
}

/// Each `json!` literal in `source`, with the name of the function it is in.
fn json_literals(source: &str) -> Vec<(String, &str)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = source[from..].find("json!(") {
        let at = from + offset;
        let open = at + "json!".len();
        let end = group_end(source, open);
        let function = source[..at]
            .rmatch_indices("fn ")
            .map(|(start, _)| &source[start + 3..])
            .map(|after| {
                let len = after
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                &after[..len]
            })
            .find(|name| !name.is_empty())
            .unwrap_or("");
        found.push((function.to_string(), &source[open..end]));
        from = end;
    }
    found
}

fn has_frame_key(literal: &str) -> Option<&'static str> {
    FRAME_KEYS.into_iter().find(|key| {
        let quoted = format!("\"{key}\"");
        literal
            .match_indices(&quoted)
            .any(|(at, _)| literal[at + quoted.len()..].trim_start().starts_with(':'))
    })
}

/// Each line of `source` that reads a value by one of the keys of a frame
/// Lever sends, as an index (`["event"]`) or a lookup (`.get("reply")`).
fn reads_by_frame_key(source: &str) -> Vec<(&'static str, &str)> {
    let mut found = Vec::new();
    for key in SENT_FRAME_KEYS {
        let quoted = format!("\"{key}\"");
        for (at, _) in source.match_indices(&quoted) {
            let before = source[..at].trim_end();
            let after = source[at + quoted.len()..].trim_start();
            let indexed = before.ends_with('[') && after.starts_with(']');
            let looked_up = before.ends_with(".get(") && after.starts_with(')');
            if indexed || looked_up {
                let line_start = source[..at].rfind('\n').map_or(0, |newline| newline + 1);
                let line_end = source[at..].find('\n').map_or(source.len(), |newline| at + newline);
                found.push((key, source[line_start..line_end].trim()));
            }
        }
    }
    found
}

#[test]
fn the_socket_loop_and_a_peers_connection_read_no_frame_by_its_key() {
    assert_eq!(
        reads_by_frame_key("if b.message[\"event\"].as_str() == Some(\"done\") {"),
        vec![("event", "if b.message[\"event\"].as_str() == Some(\"done\") {")],
        "an index by a frame's key is a read"
    );
    assert_eq!(
        reads_by_frame_key("    let kind = reply\n        .get( \"reply\" )\n        .and_then(Value::as_str);"),
        vec![("reply", ".get( \"reply\" )")],
        "a lookup by a frame's key is a read"
    );
    assert_eq!(
        reads_by_frame_key("snapshot[ \"reply\" ] = old;\nlet e = m[\"event\"\n];"),
        vec![
            ("reply", "snapshot[ \"reply\" ] = old;"),
            ("event", "let e = m[\"event\"")
        ],
        "a key may stand apart from its brackets"
    );
    assert_eq!(
        reads_by_frame_key(
            "let v = json!({ \"event\": name });\nlet w = m[\"events\"];\nlet x = [\"event\", \"reply\"];"
        ),
        vec![],
        "a key in a literal, a longer key, and a list of names are no read"
    );

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut reads = Vec::new();
    for name in CARRIERS {
        let source = without_tests(&fs::read_to_string(src.join(name)).expect("read a source file"));
        assert!(!source.is_empty(), "src/{name} has no source outside its tests");
        for (key, line) in reads_by_frame_key(&source) {
            reads.push(format!("src/{name}: `{line}` reads a frame by its \"{key}\" key"));
        }
    }
    assert!(
        reads.is_empty(),
        "a frame is read by a key of its JSON, not as the wire contract's type:\n{}",
        reads.join("\n")
    );
}

#[test]
fn lever_builds_no_reply_event_or_request_from_a_json_literal() {
    assert_eq!(
        has_frame_key(r#"({ "reply": "ok" })"#),
        Some("reply"),
        "a reply is a frame"
    );
    assert_eq!(
        has_frame_key("({\n    \"event\" : state,\n    \"thread\": tid,\n})"),
        Some("event"),
        "a key may stand apart from its colon"
    );
    assert_eq!(has_frame_key(r#"({ "op": "send", "text": text })"#), Some("op"));
    assert_eq!(has_frame_key(r#"({ "name": name, "path": "reply" })"#), None);
    assert_eq!(has_frame_key(r#"({ "replying": true, "events": [] })"#), None);

    let sample = "fn first() -> Value {\n    json!({ \"reply\": \")\" })\n}\n\n#[cfg(test)]\nmod tests;\n\nfn second() {\n    let v = json!({ \"a\": (1, 2) });\n}\n\n#[cfg(test)]\nmod more {\n    fn third() { json!({ \"op\": \"}\" }); }\n}\n";
    let production = without_tests(sample);
    let literals = json_literals(&production);
    assert_eq!(
        literals,
        vec![
            ("first".to_string(), "({ \"reply\": \")\" })"),
            ("second".to_string(), "({ \"a\": (1, 2) })"),
        ],
        "tests are cut out, and a delimiter in a string closes nothing"
    );

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = rust_files(&src.join("service"));
    assert!(!files.is_empty(), "no Rust source under src/service");
    files.push(src.join("terminal_pipe.rs"));
    files.extend(CARRIERS.map(|name| src.join(name)));

    let mut frames = Vec::new();
    let mut not_frames: Vec<(String, String, usize)> = Vec::new();
    for file in files {
        if file.file_name().is_some_and(|name| name == "tests.rs") {
            continue;
        }
        let name = file.strip_prefix(&src).expect("a file under src").display().to_string();
        let source = without_tests(&fs::read_to_string(&file).expect("read a source file"));
        for (function, literal) in json_literals(&source) {
            let Some(key) = has_frame_key(literal) else {
                continue;
            };
            if NOT_FRAMES
                .iter()
                .any(|(file, in_function, _)| *file == name && *in_function == function)
            {
                match not_frames.iter_mut().find(|(f, n, _)| *f == name && *n == function) {
                    Some((_, _, count)) => *count += 1,
                    None => not_frames.push((name.clone(), function, 1)),
                }
            } else {
                frames.push(format!(
                    "src/{name}: `{function}` has a json! literal with a \"{key}\" key"
                ));
            }
        }
    }
    assert!(
        frames.is_empty(),
        "a frame is built from a JSON literal, not from the wire contract's types:\n{}",
        frames.join("\n")
    );

    let mut expected: Vec<(String, String, usize)> = NOT_FRAMES
        .iter()
        .map(|(file, function, count)| (file.to_string(), function.to_string(), *count))
        .collect();
    expected.sort();
    not_frames.sort();
    assert_eq!(
        not_frames, expected,
        "the literals that are a wait's outcome and no frame are the ones this test names"
    );
}
