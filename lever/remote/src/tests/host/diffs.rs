// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::lever::{EMPTY_FILE_DIFF, TRUNCATED_DIFF};

pub(super) const FILES: [(&str, &str, &str); 6] = [
    ("file.txt", "added", "text"),
    ("src/é.rs", "modified", "text"),
    ("old.txt", "deleted", "text"),
    ("photo.png", "modified", "binary"),
    ("empty", "added", "text"),
    ("late.txt", "added", "unavailable"),
];

fn long() -> String {
    let lines: String = (0..4000).map(|n| format!("+line {n} \"é\"\n")).collect();
    format!("@@ -0,0 +1,9000 @@\n{lines}+cut he")
}

pub(super) fn changes(request: &Value) -> Value {
    assert_eq!((&request["thread"], &request["turn"]), (&json!("t"), &json!(1)));
    let mut reply = json!({"reply":"changes","thread":"t","turn":1});
    let Some(file) = request.get("file") else {
        reply["files"] = FILES
            .iter()
            .map(|(path, kind, detail)| json!({"path":path,"kind":kind,"detail":detail}))
            .collect();
        return reply;
    };
    reply["file"] = file.clone();
    reply["diff"] = match file.as_u64().unwrap() {
        0 => format!("{}{TRUNCATED_DIFF}", long()),
        1 => "@@ -1 +1 @@\n-old\n+new\n".into(),
        2 => "@@ -1 +0,0 @@\n-gone\n".into(),
        4 => EMPTY_FILE_DIFF.into(),
        other => panic!("file {other} has no diff"),
    }
    .into();
    reply
}

fn read(host: &Host, file: usize, path: &str, offset: u64) -> Value {
    host.reader
        .lever(json!({"type":"read_diff","thread":"t","turn":"1","file":file,"path":path,"offset":offset}))
}

#[test]
fn a_reading_device_gets_every_diff_of_a_turn_and_nothing_outside_its_changes() {
    let host = start();
    host.reader.subscribe(None).snapshot();
    let offer = json!({"versions":["v1"],"scopes":["lever:read"],"features":["diffs"]});
    assert_eq!(host.reader.negotiate(offer)["features"], json!(["diffs"]));
    let listed = host
        .reader
        .lever(json!({"type":"turn_changes","thread":"t","turn":"1"}));
    let whole = |text: &str| json!({"type":"text","text":text,"next_offset":null,"truncated":false});
    let expected = [
        None,
        Some(whole("@@ -1 +1 @@\n-old\n+new\n")),
        Some(whole("@@ -1 +0,0 @@\n-gone\n")),
        Some(json!({"type":"binary"})),
        Some(whole("")),
        Some(json!({"type":"unavailable"})),
    ];
    assert_eq!(listed["files"].as_array().unwrap().len(), expected.len());
    assert_eq!(
        listed["summary"],
        json!({"files":expected.len(),"incomplete":true,"with_others":1})
    );
    for (n, expected) in expected.iter().enumerate() {
        let path = listed["files"][n]["path"].as_str().unwrap();
        if let Some(expected) = expected {
            assert_eq!(&read(&host, n, path, 0)["diff"], expected);
        }
    }
    let (mut text, mut offset, mut pages) = (String::new(), Some(0), 0);
    while let Some(at) = offset {
        let page = read(&host, 0, "file.txt", at)["diff"].take();
        assert_eq!(page["truncated"], true);
        let part = page["text"].as_str().unwrap();
        assert!(part.len() <= 32 * 1024);
        text.push_str(part);
        offset = page["next_offset"].as_u64();
        pages += 1;
    }
    assert_eq!(text, long());
    assert!(pages > 1);
    for (file, path) in [
        (1, "file.txt"),
        (6, "file.txt"),
        (0, "/project/file.txt"),
        (0, "../secret"),
    ] {
        assert_eq!(
            read(&host, file, path, 0),
            json!({"type":"error","message":"This file is not in these changes."})
        );
    }
    host.reader
        .unauthenticated(json!({"type":"read_diff","thread":"t","turn":"1","file":1,"path":"src/é.rs","offset":0}));
    host.person.quiet();
}
