// SPDX-License-Identifier: MIT

use super::*;
use base64::engine::general_purpose::STANDARD;
use crowbar_ipc::frames::{LARGE_MAX_FRAME, read_frame, write_frame};
use std::{os::unix::net::UnixStream, path::PathBuf};

const PART: usize = 512 * 1024;

fn upload(phone: &Phone, kind: &str, name: &str, bytes: &[u8]) -> String {
    let begun = phone.lever(json!({"type":"begin_upload","kind":kind,"name":name,"bytes":bytes.len()}));
    assert_eq!(begun["received"], 0, "{begun}");
    let id = begun["upload"].as_str().unwrap();
    for (index, part) in bytes.chunks(PART).enumerate() {
        let offset = index * PART;
        let reply = phone.lever(json!({"type":"append_upload","upload":id,"offset":offset,
            "data_base64":STANDARD.encode(part)}));
        assert_eq!(reply["received"], offset + part.len(), "{reply}");
    }
    id.into()
}

fn message(uploads: &[&str]) -> Value {
    json!({"type":"send","target":{"type":"thread","thread":"t"},"text":"/compact","uploads":uploads,
        "quotes":[{"text":"First\n\nSecond\n","comment":" Why? "}]})
}

fn receive(host: &Host) -> (UnixStream, Value) {
    let mut peer = person::connect(&host.listener);
    let request = read_frame::<Value>(&mut peer, LARGE_MAX_FRAME).unwrap();
    assert_eq!(request["op"], "send");
    (peer, request)
}

fn staged(host: &Host) -> Vec<PathBuf> {
    let folder = host.dir.path().join("remote/uploads");
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

fn while_sending<T>(host: &Host, request: Value, lever: impl FnOnce() -> T) -> (Value, T) {
    let phone = &host.phone;
    std::thread::scope(|scope| {
        let reply = scope.spawn(move || phone.lever(request));
        let seen = lever();
        (reply.join().unwrap(), seen)
    })
}

#[test]
fn files_and_quotes_reach_lever_as_one_message_and_leave_the_host_once_it_answers() {
    let host = start();
    let mut png = STANDARD.decode(PNG).unwrap();
    png.resize(2 * 1024 * 1024, 7);
    let log = b"line\n".repeat(200_000);
    let picture = upload(&host.phone, "image", "Desk.png", &png);
    let document = upload(&host.phone, "document", "../build.log", &log);
    let request = message(&[&document, &picture]);
    host.reader.refused(request.clone(), 403);
    let foreign = host.dir.path().join("remote/uploads/kept");
    fs::write(&foreign, "").unwrap();
    let (reply, sent) = while_sending(&host, request.clone(), || {
        let (mut peer, sent) = receive(&host);
        let path = Path::new(sent["documents"][0]["path"].as_str().unwrap());
        assert_eq!(path.parent().unwrap(), host.dir.path().join("remote/uploads"));
        assert_eq!(fs::read(path).unwrap(), log);
        write_frame(
            &mut peer,
            &json!({"reply":"queued","thread":"t","turn":1,"queued":"q","state":"queued"}),
        )
        .unwrap();
        sent
    });
    assert_eq!(
        reply,
        json!({"type":"queued","thread":"t","turn":"1","id":"q","state":"queued"})
    );
    assert_eq!(sent["thread"], "t");
    assert_eq!(sent["text"], "> First\n>\n> Second\n\nWhy?\n\n/compact");
    assert_eq!(sent["has_quotes"], true);
    assert_eq!(sent["documents"][0]["name"], "../build.log");
    assert_eq!(
        sent["images"],
        json!([{"mime_type":"image/png","label":"Desk.png","data_base64":STANDARD.encode(&png)}])
    );
    assert_eq!(staged(&host), [foreign]);
    assert_eq!(host.phone.lever(request)["type"], "error");
    host.person.quiet();
}

#[test]
fn a_first_message_takes_its_switches_anywhere_but_files_only_into_the_projects_folder() {
    let host = start();
    let id = upload(&host.phone, "document", "notes.txt", b"notes");
    let first = |place: Value, uploads: &[&str]| {
        let mut request = message(uploads);
        request["target"] = json!({"type":"new","project":"p","instance":"h","model":"m","effort":null,
            "mode":"ask","place":place,"switches":{"fast":true}});
        request
    };
    let copy = json!({"type":"copy","id":"c","key":"0123456789abcdef0123456789abcdef"});
    let refused = host.phone.lever(first(copy.clone(), &[&id]));
    assert_eq!(refused["type"], "error");
    assert!(refused["message"].as_str().unwrap().contains("first message in a copy"));
    assert_eq!(staged(&host).len(), 1);
    let (reply, sent) = while_sending(&host, first(json!({"type":"folder"}), &[&id]), || {
        let (mut peer, sent) = receive(&host);
        write_frame(&mut peer, &json!({"reply":"sent","thread":"new","turn":1})).unwrap();
        sent
    });
    assert_eq!(reply, json!({"type":"sent","thread":"new"}));
    assert_eq!(sent["workspace"]["type"], "root", "{sent}");
    assert_eq!(sent["switches"], json!({"fast":true}));
    assert_eq!(sent["cwd"], "/project");
    assert_eq!(sent["documents"][0]["name"], "notes.txt");
    assert_eq!(sent["has_quotes"], true);
    assert!(staged(&host).is_empty());
    let (reply, sent) = while_sending(&host, first(copy, &[]), || {
        let mut peer = person::connect(&host.listener);
        let sent = read_frame::<Value>(&mut peer, LARGE_MAX_FRAME).unwrap();
        assert_eq!(sent["op"], "launch-thread");
        write_frame(
            &mut peer,
            &json!({"reply":"thread-launched","thread_id":"apart","title":"Start","link":"","project_id":"p",
                "cwd":"/copies/c","instance":"h","harness_name":"Demo","model":"m","mode":"ask","state":"working"}),
        )
        .unwrap();
        sent
    });
    assert_eq!(reply, json!({"type":"sent","thread":"apart"}));
    assert_eq!(sent["switches"], json!({"fast":true}));
    assert_eq!(sent["no_default_switches"], true);
    assert_eq!(sent["message"], "> First\n>\n> Second\n\nWhy?\n\n/compact");
    assert_eq!(sent["has_quotes"], true);
    host.person.quiet();
}

#[test]
fn a_refusal_removes_the_files_and_never_names_their_place() {
    let host = start();
    for (code, words, hidden) in [
        ("storage-error", "could not write /private/a: No space left.", true),
        ("storage-error", "Lever is still saving the Stop.", false),
        ("bad-request", "Attached document 'PATH' was not found.", true),
        ("bad-request", "This thread is closing.", false),
        (
            "project-error",
            "Could not read the folder /private/client. Permission denied.",
            true,
        ),
    ] {
        let id = upload(&host.phone, "document", "notes.txt", b"notes");
        let (reply, words) = while_sending(&host, message(&[&id]), || {
            let (mut peer, sent) = receive(&host);
            let words = words.replace("PATH", sent["documents"][0]["path"].as_str().unwrap());
            write_frame(&mut peer, &json!({"reply":"error","code":code,"message":words})).unwrap();
            words
        });
        assert_eq!(reply["type"], "error");
        assert!(!reply.to_string().contains("uploads"), "{reply}");
        assert!(!reply.to_string().contains("/private"), "{reply}");
        assert_eq!(reply["message"] != words, hidden, "{reply}");
        assert!(staged(&host).is_empty());
    }
}

#[test]
fn a_lost_reply_keeps_the_files_for_lever_but_the_phone_cannot_send_them_twice() {
    let host = start();
    let id = upload(&host.phone, "document", "notes.txt", b"notes");
    let request = message(&[&id]);
    let (phone, body) = (&host.phone, request.clone());
    std::thread::scope(|scope| {
        let lost = scope.spawn(move || phone.refused(body, 503));
        drop(receive(&host));
        lost.join().unwrap();
    });
    assert_eq!(fs::read(&staged(&host)[0]).unwrap(), b"notes");
    assert_eq!(host.phone.lever(request)["type"], "error");
    assert_eq!(
        host.phone.lever(json!({"type":"cancel_upload","upload":id}))["type"],
        "error"
    );
    assert_eq!(staged(&host).len(), 1);
}

#[test]
fn slow_messages_with_files_never_hold_stop_and_one_too_many_keeps_its_files() {
    let host = start();
    let ids = ["a", "b", "c"].map(|name| upload(&host.phone, "document", name, name.as_bytes()));
    std::thread::scope(|scope| {
        let mut open = Vec::new();
        for id in &ids[..2] {
            let phone = &host.phone;
            let reply = scope.spawn(move || phone.lever(message(&[id])));
            open.push((receive(&host).0, reply));
        }
        let busy = host.phone.lever(message(&[&ids[2]]));
        assert_eq!(busy["message"], "Another message is being sent. Try again.");
        let mut apart = message(&[&ids[2]]);
        apart["target"] = json!({"type":"new","project":"p","instance":"h","model":"m","effort":null,"mode":"ask",
            "place":{"type":"copy","id":"c","key":"0123456789abcdef0123456789abcdef"}});
        let refused = host.phone.lever(apart);
        assert!(
            refused["message"].as_str().unwrap().contains("first message in a copy"),
            "{refused}"
        );
        let stop = host.phone.lever(json!({"type":"stop","thread":"t","turn":"1"}));
        assert_eq!(stop["type"], "ok");
        assert_eq!(host.person.action("stop")["thread"], "t");
        for (mut peer, reply) in open {
            write_frame(&mut peer, &json!({"reply":"sent","thread":"t","turn":2})).unwrap();
            assert_eq!(reply.join().unwrap(), json!({"type":"sent","thread":"t"}));
        }
    });
    let (reply, sent) = while_sending(&host, message(&[&ids[2]]), || {
        let (mut peer, sent) = receive(&host);
        write_frame(&mut peer, &json!({"reply":"sent","thread":"t","turn":3})).unwrap();
        sent["documents"][0]["name"].clone()
    });
    assert_eq!(reply["type"], "sent");
    assert_eq!(sent, "c");
}

#[test]
fn quotes_need_no_files_and_an_overlong_one_never_reaches_lever() {
    let host = start();
    let mut request = message(&[]);
    assert_eq!(host.phone.lever(request.clone())["type"], "queued");
    let sent = host.person.action("send");
    assert_eq!(sent["text"], "> First\n>\n> Second\n\nWhy?\n\n/compact");
    assert_eq!(sent["has_quotes"], true);
    request["quotes"][0]["text"] = "x".repeat(64 * 1024 + 1).into();
    assert_eq!(host.phone.lever(request)["type"], "error");
    host.person.quiet();
}

#[test]
fn only_a_session_that_reads_attachments_sees_what_was_sent() {
    let host = start();
    let offer = json!({"versions":["v1"],"scopes":["lever:read"],"features":["attachments"]});
    assert_eq!(host.phone.negotiate(offer)["features"], json!(["attachments"]));
    let read = json!({"type":"turns","thread":"t"});
    let replies = [
        host.phone.lever(read.clone())["turns"].clone(),
        host.phone.subscribe(None).snapshot().1["turns"].clone(),
    ];
    for turns in replies {
        assert_eq!(
            turns[0]["attachments"],
            json!([
                {"type":"image","image":"1:sent:img-a","name":"Desk","width":1,"height":1},
                {"type":"document","name":"notes.txt","mime_type":"text/plain","bytes":5}
            ])
        );
        assert!(turns.to_string().contains("more.txt"));
        assert!(!turns.to_string().contains("/private"));
    }
    for turns in [host.reader.lever(read), host.reader.subscribe(None).snapshot().1] {
        assert!(!turns.to_string().contains("attachments"));
    }
}
