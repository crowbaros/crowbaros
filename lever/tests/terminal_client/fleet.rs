#[path = "fleet/home.rs"]
mod home;
#[path = "fleet/projects.rs"]
mod projects;
#[path = "fleet/threads.rs"]
mod threads;

use super::{Lab, Ran, Running, read_framed, screen_until, terminal, uid, write_framed};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Stdio;
use std::time::Duration;

#[test]
fn a_stop_that_never_reaches_lever_offers_only_another_stop() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let client = lab
        .agent(&["fleet", "stop", "t-parent", "task-one", "127.0.0.1:1234"])
        .spawn()
        .unwrap();
    let (mut person, _) = listener.accept().unwrap();
    person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(read_framed(&mut person), json!({"version":1}));
    person.shutdown(std::net::Shutdown::Read).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    drop(person);
    let ran = Ran::of(client.wait_with_output().unwrap());
    assert_ne!(ran.status, 0);
    assert!(ran.err.contains("Stop unconfirmed"), "{ran:?}");
    assert!(ran.err.contains("fleet stop t-parent task-one IP:PORT"), "{ran:?}");
    assert!(!ran.err.contains("fleet sync"), "{ran:?}");
}

#[test]
fn the_parent_offers_only_the_machine_and_thread_that_the_terminal_verified() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let id = "A".repeat(43);
    let local = json!({"id":"B".repeat(43),"name":"Book"});
    let pair = json!({"local":local,"peer":{"id":id,"name":"Desk"},"pairing":"session"});
    let address = "127.0.0.1:1234";
    let destination = json!({"pair":pair,"address":address});
    let room = json!({"active":1,"available":2,"limit":3});
    let full = json!({"active":3,"available":0,"limit":3});
    let queued = json!({"active":1,"available":2,"limit":3,"project":{"limit":2,"active":1,"queued":1}});
    for (thread, at, has_target, capacity, available) in [
        ("t-other", address, true, &room, false),
        ("t-owner", "127.0.0.1:4321", true, &room, false),
        ("t-owner", address, true, &room, true),
        ("t-owner", address, false, &room, false),
        ("t-owner", address, true, &full, false),
        ("t-owner", address, true, &queued, false),
    ] {
        let client = lab
            .agent(&["fleet", "handoffs", "t-parent", &id, address, "t-owner"])
            .spawn()
            .unwrap();
        let (mut person, _) = listener.accept().unwrap();
        person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(read_framed(&mut person), json!({"version":1}));
        write_framed(&mut person, &json!({"version":1}));
        assert_eq!(read_framed(&mut person), json!({"op":"fleet","action":"list"}));
        write_framed(
            &mut person,
            &json!({"reply":"fleet","result":"list","local":local,"pairs":[pair]}),
        );
        assert_eq!(
            read_framed(&mut person),
            json!({"op":"fleet","action":"handoffs","parent":"t-parent",
            "thread":"t-owner","destination":destination})
        );
        let targets = if has_target {
            json!([{"instance":"review","access":["commands"],"models":[{"id":"example","efforts":["high"]}]}])
        } else {
            json!([])
        };
        write_framed(
            &mut person,
            &json!({"reply":"fleet","result":"received","destination":{"pair":pair,"address":at},
            "response":{"report":"task","outcome":"targets","thread":thread,"targets":targets,
                "capacity":capacity}}),
        );
        let matches = thread == "t-owner" && at == address;
        if matches {
            assert_eq!(read_framed(&mut person), json!({"op":"fleet","action":"wait"}));
            write_framed(
                &mut person,
                &json!({"reply":"error","code":"refused","message":"Route closed."}),
            );
        } else {
            assert_eq!(std::io::Read::read(&mut person, &mut [0]).unwrap(), 0);
        }
        let ran = Ran::of(client.wait_with_output().unwrap());
        assert_ne!(ran.status, 0, "{ran:?}");
        if matches {
            for text in [
                "Verified thread t-owner on Desk",
                "t-parent",
                "Ctrl+C",
                "Stop",
                "new handoffs pause until contact resumes",
            ] {
                assert!(ran.err.contains(text), "{ran:?}");
            }
            assert_eq!(ran.err.contains("Review each brief"), available, "{ran:?}");
            assert_eq!(ran.err.contains("No new handoffs"), !available, "{ran:?}");
        } else {
            assert!(ran.err.contains("another machine or thread"), "{ran:?}");
        }
    }
}

#[test]
fn tasks_and_stop_group_explain_which_handoff_contacts_the_person_can_make() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    for args in [&["tasks", "book"][..], &["stop-group", "book", "proof"]] {
        let mut client = Running::start(lab.agent(args));
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(read_framed(&mut peer), json!({"version":1}));
        write_framed(&mut peer, &json!({"version":1}));
        let stop = args[0] == "stop-group";
        if stop {
            assert_eq!(
                read_framed(&mut peer),
                json!({"op":"stop-group","thread":"book","group":"proof"})
            );
            write_framed(&mut peer, &json!({"reply":"ok"}));
        }
        assert_eq!(read_framed(&mut peer), json!({"op":"tasks","thread":"book"}));
        let task = |id, group, state| {
            json!({
                "access":"files-only","id":id,"group":group,"turn":1,"position":0,"state":"working",
                "instance":"work","model":"example","started":1,
                "fleet":{"direction":"outgoing","machine":{"name":"Desk","id":"abcdefgh1234"},
                    "thread":"reader","handoff":true,"state":state,"unconfirmed":true}
            })
        };
        let mut manual = task("edit", "draft", "working");
        manual["fleet"]["handoff"] = json!(false);
        manual["fleet"]["unconfirmed"] = json!(false);
        manual["fleet"]["child"] = json!({"thread":"editor","turn":1});
        write_framed(
            &mut peer,
            &json!({"reply":"tasks","thread":"book","tasks":[
                task("read","proof","stopping"), task("check","review","unsent"), manual
            ]}),
        );
        drop(peer);
        assert_eq!(client.ended(), 0);
        let shown = if stop { &client.err } else { &client.out }.lock().unwrap();
        assert!(
            shown.contains("Keep handoffs open") && shown.contains("fleet sync"),
            "{shown}"
        );
        if !stop {
            for (group, advice) in [
                ("proof", "Keep handoffs open"),
                ("draft", "Use fleet sync for each paired task"),
            ] {
                let command = format!("crowbar-agent stop-group book {group}");
                let (before, _) = shown.split_once(&command).unwrap();
                let scope = before.trim_end().lines().next_back().unwrap();
                assert!(scope.contains(advice) && scope.contains("request Stop"), "{shown}");
            }
            assert!(
                shown.contains("If the brief never arrived, fleet sync can send it."),
                "{shown}"
            );
        }
    }
}

#[test]
fn deciding_on_a_paired_assignment_only_asks_for_its_question() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let (_keys, screen) = terminal();
    let address = "127.0.0.1:1234";
    let mut child = lab
        .agent(&["fleet", "decide", "t-parent", "task-one", address])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (mut person, _) = listener.accept().unwrap();
    person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(read_framed(&mut person), json!({"version":1}));
    write_framed(&mut person, &json!({"version":1}));
    let frame = read_framed(&mut person);
    write_framed(
        &mut person,
        &json!({"reply":"error","code":"refused","message":"This task has not been sent."}),
    );
    assert!(!child.wait().unwrap().success());
    assert_eq!(
        frame,
        json!({"op":"fleet","action":"task-question","thread":"t-parent","task":"task-one","address":address})
    );
}

#[test]
fn pairing_in_a_terminal_hides_the_code_and_reviews_both_public_ids() {
    let mut owner = Lab::empty();
    let mut reader = Lab::empty();
    owner.start_lever(uid(), None);
    reader.start_lever(uid(), None);
    let mut person = UnixStream::connect(owner.directory.join("runtime/crowbar-lever/person")).unwrap();
    person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person), json!({"version":1}));
    write_framed(
        &mut person,
        &json!({"op":"fleet","action":"offer","name":"Writer","listen":"127.0.0.1:0"}),
    );
    let offer = read_framed(&mut person);
    assert_eq!(offer["result"], "offered");
    let address = offer["address"].as_str().unwrap();
    let code = offer["code"].as_str().unwrap();
    write_framed(&mut person, &json!({"op":"fleet","action":"wait"}));

    let (mut keys, screen) = terminal();
    let mut child = reader
        .agent(&["fleet", "pair", "Reader", address])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "One-time code (hidden): ");
    assert!(String::from_utf8_lossy(&shown).contains("Ctrl+D cancels pairing."));
    keys.write_all(b" ").unwrap();
    keys.write_all(code.as_bytes()).unwrap();
    keys.write_all(b" \n").unwrap();
    let review = read_framed(&mut person);
    assert_eq!(review["result"], "review");
    let pair = &review["pair"];
    screen_until(&mut keys, &mut shown, "Type yes to confirm: ");
    let text = String::from_utf8_lossy(&shown);
    assert!(!text.contains(code));
    assert!(text.contains(address));
    assert!(text.contains("This machine  Reader"));
    assert!(text.contains("Destination   Writer"));
    assert!(text.contains(pair["local"]["id"].as_str().unwrap()));
    assert!(text.contains(pair["peer"]["id"].as_str().unwrap()));
    assert!(!reader.run(&["fleet", "list"], "").out.contains("Paired "));
    write_framed(&mut person, &json!({"op":"fleet","action":"confirm","pair":pair}));
    keys.write_all(b"yes\n").unwrap();
    assert_eq!(read_framed(&mut person)["result"], "paired");
    screen_until(&mut keys, &mut shown, "Paired with Writer");
    assert!(child.wait().unwrap().success());
    let paired = reader.run(&["fleet", "list"], "");
    assert_eq!(paired.status, 0);
    assert!(paired.out.contains(pair["local"]["id"].as_str().unwrap()));
    assert!(!paired.out.contains(code) && !paired.err.contains(code));
    let owner_id = pair["local"]["id"].as_str().unwrap();
    let reader_id = pair["peer"]["id"].as_str().unwrap();
    let mut listening = Running::start(owner.agent(&["fleet", "listen", reader_id, "127.0.0.1:0"]));
    listening.wait_for_err("for identity checks only");
    let endpoint = listening
        .err
        .lock()
        .unwrap()
        .split_once("Listening at ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let checked = reader.run(&["fleet", "check", owner_id, &endpoint], "");
    assert_eq!(checked.status, 0);
    assert!(checked.err.contains("Verified Writer") && checked.err.contains(owner_id));
    let (mut keys, screen) = terminal();
    let mut remove = owner
        .agent(&["fleet", "remove", reader_id])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Type yes to confirm: ");
    assert!(String::from_utf8_lossy(&shown).contains(reader_id));
    keys.write_all(b"yes\n").unwrap();
    screen_until(&mut keys, &mut shown, "Pairing removed here");
    assert!(remove.wait().unwrap().success());
    listening.wait_for_err("This pairing is no longer available");
    assert_eq!(listening.ended(), 1);
    assert_eq!(reader.run(&["fleet", "check", owner_id, &endpoint], "").status, 1);
    assert!(reader.rpc_messages().is_empty() && owner.rpc_messages().is_empty());
}

#[test]
fn a_peer_answer_never_moves_the_owners_unfinished_input_to_chat() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let (mut keys, screen) = terminal();
    let mut child = lab
        .agent(&["--resume", "t-1"])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (mut person, _) = listener.accept().unwrap();
    person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(read_framed(&mut person), json!({"version":1}));
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person), json!({"op":"resume","thread":"t-1"}));
    let mut question = json!({"request":"r-1","kind":"question","title":"Question","state":"waiting",
        "answers":[{"answer":"reply"}],"questions":[{"id":"draft","prompt":"Which draft?"}]});
    write_framed(
        &mut person,
        &json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
            {"turn":1,"state":"working","message":"Review","answer":"","requests":[question]}
        ]}),
    );
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Answer Q1/1 [custom]: ");
    keys.write_all(b"unfinished").unwrap();
    screen_until(&mut keys, &mut shown, "unfinished");
    question["event"] = json!("request");
    question["thread"] = json!("t-1");
    question["turn"] = json!(1);
    question["state"] = json!("answered");
    question["answer"] = json!("reply");
    question["questions"][0]["answer"] = json!("Latest");
    write_framed(&mut person, &question);
    write_framed(&mut person, &json!({"event":"done","thread":"t-1","turn":1}));
    shown.clear();
    screen_until(&mut keys, &mut shown, "> ");
    assert!(String::from_utf8_lossy(&shown).contains("Latest"));
    keys.write_all(b"next message\n").unwrap();
    let next = read_framed(&mut person);
    assert_eq!(next["op"], "send");
    assert_eq!(next["text"], "next message");
    write_framed(&mut person, &json!({"reply":"sent","thread":"t-1","turn":2}));
    write_framed(&mut person, &json!({"event":"done","thread":"t-1","turn":2}));
    shown.clear();
    screen_until(&mut keys, &mut shown, "> ");
    keys.write_all(b"unfinished message\x04\x04").unwrap();
    assert_eq!(std::io::Read::read(&mut person, &mut [0]).unwrap(), 0);
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_confirmed_independent_child_refuses_stop_but_remains_readable() {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let origin = "A".repeat(43);
    let owner = "B".repeat(43);
    let pair = json!({"local":{"id":origin,"name":"Reader"},"peer":{"id":owner,"name":"Writer"},"pairing":"group"});
    let address = "127.0.0.1:1234";
    let id = json!({"origin":origin,"destination":owner,"pairing":"group","parent":"t-parent",
        "turn":1,"group":"g-one","task":"task-one","position":0,"thread":"t-owner"});
    for (command, status, label) in [
        ("sync", "available", "available"),
        ("sync", "checking-sign-in", "checking sign-in"),
        ("sync", "sign-in-unknown", "sign-in unknown"),
        ("stop", "available", "available"),
    ] {
        let client = lab
            .agent(&["fleet", command, "t-parent", "task-one", address])
            .spawn()
            .unwrap();
        let (mut person, _) = listener.accept().unwrap();
        person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(read_framed(&mut person), json!({"version":1}));
        write_framed(&mut person, &json!({"version":1}));
        assert_eq!(
            read_framed(&mut person),
            json!({"op":"fleet","action":"sync-task","thread":"t-parent","task":"task-one",
                "address":address,"stop":command == "stop"})
        );
        write_framed(
            &mut person,
            &json!({"reply":"fleet","result":"received","destination":{"pair":pair,"address":address},
                "response":{"report":"task","outcome":"receipt","id":id,"state":"working","independent":true,
                "child":{"thread":"t-child","turn":1},"limits":{"status":status}}}),
        );
        let ran = Ran::of(client.wait_with_output().unwrap());
        assert!(ran.out.contains("child t-child turn 1 · Working"), "{ran:?}");
        assert!(ran.err.contains("independent"), "{ran:?}");
        assert!(
            ran.err
                .lines()
                .any(|line| line == format!("Destination target is {label}.")),
            "{ran:?}"
        );
        assert!(!ran.err.contains("unconfirmed"), "{ran:?}");
        assert_eq!(ran.status, i32::from(command == "stop"), "{ran:?}");
    }
}

#[test]
fn a_remote_question_displays_the_origin_and_returns_only_its_original_ticket() {
    remote_question(b"2\n");
}

#[test]
fn end_of_input_on_a_remote_question_confirms_that_nothing_was_sent() {
    remote_question(b"\x04");
}

#[test]
fn an_unfinished_answer_before_end_of_input_never_reaches_the_owner() {
    remote_question(b"2\x04\x04");
}

fn remote_question(input: &[u8]) {
    let lab = Lab::empty();
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir_all(&socket).unwrap();
    let listener = UnixListener::bind(socket.join("person")).unwrap();
    let id = "A".repeat(43);
    let local = json!({"id":"B".repeat(43),"name":"Reader"});
    let pair = json!({"local":local,"peer":{"id":id,"name":"Writer"},"pairing":"session"});
    let address = "127.0.0.1:1234";
    let destination = json!({"pair":pair,"address":address});
    let (mut keys, screen) = terminal();
    let mut child = lab
        .agent(&["fleet", "answer", &id, address])
        .stdin(screen.try_clone().unwrap())
        .stderr(screen)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (mut person, _) = listener.accept().unwrap();
    person.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(read_framed(&mut person), json!({"version":1}));
    write_framed(&mut person, &json!({"version":1}));
    assert_eq!(read_framed(&mut person), json!({"op":"fleet","action":"list"}));
    write_framed(
        &mut person,
        &json!({"reply":"fleet","result":"list","local":local,"pairs":[pair]}),
    );
    assert_eq!(
        read_framed(&mut person),
        json!({"op":"fleet","action":"contact","destination":destination,
        "operation":{"call":"pending"}})
    );
    let ticket = json!({"origin":id,"destination":local["id"],"pairing":"session","route":"one",
        "thread":"t-same","turn":7,"request":"r-original","subagent":"s-helper"});
    keys.write_all(b"/decline\n").unwrap();
    write_framed(
        &mut person,
        &json!({"reply":"fleet","result":"received","destination":destination,
        "response":{"report":"question","ticket":ticket,"title":"Question","can_decline":true,
        "questions":[{"prompt":"What's the \"latest\" draft?\n\u{1b}[2J Check the title.\n1. Latest\n2. First","multi_select":false,
        "choices":[{"label":"First","description":"Earlier\n2. Examples"},{"label":"Latest","description":"Today's draft"}]}]}}),
    );
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Number or your answer: ");
    let text = String::from_utf8_lossy(&shown);
    assert!(text.contains("Verified question from Writer"));
    assert!(text.contains("Thread t-same  Turn 7  Request r-original"));
    assert!(text.contains("Subagent s-helper"));
    assert!(
        text.replace("\r\n", "\n")
            .contains("What's the \"latest\" draft?\n    ␛[2J Check the title.")
    );
    assert!(
        text.replace("\r\n", "\n")
            .contains("    1. Latest\n    2. First\n  Choices\n    1. First (Earlier\n       2. Examples)")
    );
    assert!(text.contains("2. Latest (Today's draft)"));
    assert!(!text.contains('\u{1b}'));
    keys.write_all(input).unwrap();
    if input.ends_with(b"\x04") {
        screen_until(&mut keys, &mut shown, "Cancelled. No answer sent.");
        assert!(!child.wait().unwrap().success());
        assert_eq!(std::io::Read::read(&mut person, &mut [0]).unwrap(), 0);
        return;
    }
    assert_eq!(
        read_framed(&mut person),
        json!({"op":"fleet","action":"contact","destination":destination,
        "operation":{"call":"answer","ticket":ticket,"answer":{"choice":"reply","answers":["Latest"]}}})
    );
    write_framed(
        &mut person,
        &json!({"reply":"fleet","result":"received","destination":destination,
        "response":{"report":"answered","ticket":ticket}}),
    );
    screen_until(&mut keys, &mut shown, "Answer received by Writer");
    assert!(child.wait().unwrap().success());
}
