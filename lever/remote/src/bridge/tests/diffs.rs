// SPDX-License-Identifier: MIT

use super::*;
use wire::{FileDiff, ReadDiff, TurnId};

fn read(file: u32, path: &str, offset: u32) -> Request {
    Request::ReadDiff(ReadDiff {
        thread: "a".into(),
        turn: TurnId(1),
        file,
        path: path.into(),
        offset,
    })
}

fn expect(peer: &mut UnixStream, file: Option<u32>, reply: Value) {
    let thread = "a".into();
    assert_eq!(request(peer), ClientRequest::ReadChanges { thread, turn: 1, file });
    send(peer, reply);
}

fn list() -> Value {
    json!({"reply":"changes","thread":"a","turn":1,"files":[
        {"path":"notes","kind":"modified","detail":"text"},
        {"path":"photo","kind":"added","detail":"binary"},
        {"path":"large","kind":"deleted","detail":"unavailable"}
    ]})
}

fn refused(session: &mut Session<'_>, read: Request) -> String {
    let wire::Reply::Error { message } = session.dispatch(read).unwrap() else {
        panic!("expected a refusal")
    };
    message
}

#[test]
fn only_a_listed_text_file_has_its_diff_read() {
    scripted(
        |peer| {
            for _ in 0..6 {
                expect(peer, None, list());
            }
            expect(
                peer,
                Some(0),
                json!({"reply":"changes","thread":"a","turn":1,"file":0,"diff":"@@ -1 +1 @@\n-é\n+e\n"}),
            );
        },
        |session| {
            for (file, path) in [(0, "photo"), (3, "notes"), (0, "/etc/passwd")] {
                assert_eq!(
                    refused(session, read(file, path, 0)),
                    "This file is not in these changes."
                );
            }
            for (file, path, expected) in [
                (1, "photo", FileDiff::Binary {}),
                (2, "large", FileDiff::Unavailable {}),
                (
                    0,
                    "notes",
                    FileDiff::Text {
                        text: "@@ -1 +1 @@\n-é\n+e\n".into(),
                        next_offset: None,
                        truncated: false,
                    },
                ),
            ] {
                let cursor = session.stream.cursor();
                assert_eq!(
                    session.dispatch(read(file, path, 0)).unwrap(),
                    wire::Reply::Diff { cursor, diff: expected }
                );
            }
        },
    );
}

#[test]
fn a_diff_lever_does_not_give_for_this_file_is_refused() {
    let diff = |thread: &str, turn: u64, file: u32| json!({"reply":"changes","thread":thread,"turn":turn,"file":file,"diff":"@@ -1 +1 @@\n-é\n+e\n"});
    let others = [
        json!({"reply":"changes","thread":"a","turn":1,"file":0}),
        diff("b", 1, 0),
        diff("a", 2, 0),
        diff("a", 1, 1),
    ];
    let count = others.len();
    scripted(
        move |peer| {
            expect(peer, None, json!({"reply":"changes","thread":"a","turn":1}));
            for other in others {
                expect(peer, None, list());
                expect(peer, Some(0), other);
            }
            for _ in 0..2 {
                expect(peer, None, list());
                expect(peer, Some(0), diff("a", 1, 0));
            }
        },
        |session| {
            for _ in 0..=count {
                assert_eq!(refused(session, read(0, "notes", 0)), "These changes are unavailable.");
            }
            for offset in [14, 90] {
                assert!(refused(session, read(0, "notes", offset)).starts_with("Expected offset"));
            }
        },
    );
}
