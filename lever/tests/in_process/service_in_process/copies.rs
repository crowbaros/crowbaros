mod delegates;

use super::*;
use crowbar_lever::channel::PeerProcess;
use serde_json::Value;
use std::fs;
use std::time::Instant;

fn person() -> PeerProcess {
    let pid = std::process::id();
    PeerProcess {
        pid,
        start_time: crowbar_lever::sys::start_time(pid),
    }
}

fn request(svc: &mut Service, log: &mut Log, peer: u64, op: &Value) -> Option<Value> {
    svc.handle_request_from(peer, true, false, Some(person()), op, log)
        .reply
}

fn open(svc: &mut Service, log: &mut Log, dir: &TempDir) -> Value {
    let open = json!({"op":"open-project","path":dir.0});
    assert!(request(svc, log, 1, &open).is_none());
    let reply = project_reply(svc, log, 1);
    assert_eq!(reply["reply"], "project-saved", "{reply}");
    reply["project"].clone()
}

#[test]
fn a_copy_needs_an_identified_person_even_on_an_authorized_socket() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&state, full_capabilities(), None);
    let project = open(&mut svc, &mut log, &root);
    for op in [
        json!({"op":"create-project-copy","project":project,"key":"new"}),
        json!({"op":"project-copies","project":project}),
        json!({"op":"check-work-folder","project":project}),
        json!({"op":"cancel-project-copy","project":project,"key":"new"}),
    ] {
        for is_person in [true, false] {
            let denied = svc.handle_thread_request(4, is_person, "t-book", &op, &mut log);
            assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
            assert!(denied.broadcasts.is_empty() && denied.subscribe.is_none());
            for peer in [
                None,
                Some(PeerProcess {
                    pid: person().pid,
                    start_time: None,
                }),
                Some(PeerProcess {
                    pid: person().pid,
                    start_time: person().start_time.map(|time| time + 1),
                }),
            ] {
                let denied = svc.handle_request_from(4, is_person, false, peer, &op, &mut log);
                assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
                assert!(denied.broadcasts.is_empty() && denied.subscribe.is_none());
            }
        }
        let tool = svc.handle_request_from(5, false, true, Some(person()), &op, &mut log);
        assert_eq!(tool.reply.unwrap()["code"], "unsupported");
    }
    assert!(!state.0.join("copies").exists());
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn cancellation_and_disconnect_before_recording_release_workers_and_preserve_the_source() {
    let state = TempDir::new();
    let first = TempDir::new();
    let second = TempDir::new();
    let third = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    let one = open(&mut svc, &mut log, &first);
    let two = open(&mut svc, &mut log, &second);
    let three = open(&mut svc, &mut log, &third);
    fs::write(first.0.join("text"), "original").unwrap();
    let start = |project: &Value| json!({"op":"create-project-copy","project":project,"key":"draft"});
    assert!(request(&mut svc, &mut log, 1, &start(&one)).is_none());
    assert_eq!(request(&mut svc, &mut log, 2, &start(&one)).unwrap()["code"], "working");
    assert!(request(&mut svc, &mut log, 2, &start(&two)).is_none());
    let again = json!({"op":"create-project-copy","project":one,"key":"again"});
    assert!(request(&mut svc, &mut log, 4, &again).is_none());
    assert!(request(&mut svc, &mut log, 5, &start(&three)).is_none());
    let more = json!({"op":"create-project-copy","project":two,"key":"more"});
    let refused = request(&mut svc, &mut log, 3, &more).unwrap();
    assert_eq!(refused["code"], "working");
    assert_eq!(
        refused["message"],
        "Four project copies are in progress. Try again shortly."
    );
    assert_eq!(
        request(&mut svc, &mut log, 3, &json!({"op":"projects"})).unwrap()["projects"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let wrong = json!({"op":"cancel-project-copy","project":one,"key":"other"});
    assert_eq!(request(&mut svc, &mut log, 3, &wrong).unwrap()["code"], "refused");
    let cancel = json!({"op":"cancel-project-copy","project":one,"key":"draft"});
    let denied = svc.handle_request_from(3, true, false, None, &cancel, &mut log);
    assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
    assert_eq!(request(&mut svc, &mut log, 3, &cancel).unwrap()["reply"], "ok");
    for peer in [2, 4, 5] {
        svc.on_peer_gone(peer);
    }
    let deadline = Instant::now() + LIMIT;
    let mut cancelled = 0;
    while svc.wait_poll_fds().len() > idle {
        for reply in svc.on_wake(&mut log).replies {
            assert_eq!(reply.peer_id, 1);
            assert_eq!(reply.message["code"], "cancelled");
            cancelled += 1;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(cancelled, 1);
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM project_copies", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let copies = state.0.join("copies");
    assert!(!copies.exists() || fs::read_dir(&copies).unwrap().count() == 0);
    assert_eq!(fs::read(first.0.join("text")).unwrap(), b"original");
    assert!(request(&mut svc, &mut log, 3, &start(&one)).is_none());
    let reply = project_reply(&mut svc, &mut log, 3);
    assert_eq!(reply["reply"], "project-copy", "{reply}");
    assert_eq!(request(&mut svc, &mut log, 3, &cancel).unwrap()["code"], "refused");
    assert_eq!(fs::read_dir(copies).unwrap().count(), 1);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn listing_a_project_during_a_copy_returns_the_previously_published_work() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&state, full_capabilities(), None);
    let project = open(&mut svc, &mut log, &root);
    let start = |key: &str| json!({"op":"create-project-copy","project":project,"key":key});
    let list = json!({"op":"project-copies","project":project});
    assert!(request(&mut svc, &mut log, 1, &start("first")).is_none());
    let first = project_reply(&mut svc, &mut log, 1)["copy"].clone();
    assert!(request(&mut svc, &mut log, 1, &start("second")).is_none());
    assert_eq!(
        request(&mut svc, &mut log, 5, &start("second")).unwrap()["code"],
        "working"
    );
    assert!(request(&mut svc, &mut log, 3, &start("first")).is_none());
    assert!(request(&mut svc, &mut log, 2, &list).is_none());
    let deadline = Instant::now() + LIMIT;
    let mut replies = Vec::new();
    while replies.len() < 3 {
        replies.extend(svc.on_wake(&mut log).replies);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(replies.iter().find(|r| r.peer_id == 3).unwrap().message["copy"], first);
    let page = &replies.iter().find(|r| r.peer_id == 2).unwrap().message;
    assert_eq!(
        page["copies"],
        json!([{"copy":first,"source_available":true,"working_available":true}])
    );
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 1).unwrap().message["copy"]["key"],
        "second"
    );
    assert!(request(&mut svc, &mut log, 2, &list).is_none());
    let done = project_reply(&mut svc, &mut log, 2);
    assert_eq!(done["copies"].as_array().unwrap().len(), 2);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn copies_of_a_project_name_that_two_projects_share_ask_for_the_project_id() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, _handle, mut log, _) = build_service(&state, full_capabilities(), None);
    let mut ask =
        |op: Value| request(&mut svc, &mut log, 1, &op).unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let several = "Several projects match. Choose one by its project ID.";
    for name in ["Books", "My books"] {
        let folders = ["one", "two"].map(|place| root.0.join(place).join(name));
        let projects = folders.each_ref().map(|folder| {
            fs::create_dir_all(folder).unwrap();
            let saved = ask(json!({"op":"open-project","path":folder}));
            let listed = ask(json!({"op":"project-copies","project":saved["project"]}));
            assert_eq!(listed["copies"], json!([]), "{listed}");
            saved["project"].clone()
        });
        let shared = ask(json!({"op":"project-copies","project":name}));
        assert_eq!(
            (&shared["code"], &shared["message"]),
            (&json!("invalid-request"), &json!(several))
        );
        assert_eq!(ask(json!({"op":"remove-project","project":projects[0]}))["reply"], "ok");
        fs::rename(&folders[1], root.0.join("moved")).unwrap();
        for project in &projects {
            let listed = ask(json!({"op":"project-copies","project":project}));
            assert_eq!(listed["copies"], json!([]), "{listed}");
        }
        fs::rename(root.0.join("moved"), &folders[1]).unwrap();
    }
    let unknown = ask(json!({"op":"project-copies","project":"Maps"}));
    assert_eq!(unknown["message"], "Choose an existing project.");
}

pub(super) fn wait_for_copy_step(svc: &Service) {
    let mut worker = [libc::pollfd {
        fd: *svc.wait_poll_fds().last().unwrap(),
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(
        crowbar_lever::sys::poll(&mut worker, LIMIT.as_millis() as i32).unwrap(),
        1
    );
    assert_ne!(worker[0].revents & (libc::POLLIN | libc::POLLHUP), 0);
}

fn wait_for_folders(copies: &std::path::Path, count: usize) {
    let end = Instant::now() + LIMIT;
    while fs::read_dir(copies).unwrap().count() != count {
        assert!(Instant::now() < end, "a removed copy is still there");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn an_accepted_cancellation_wins_over_a_preparation_error_waiting_for_the_loop() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&state, full_capabilities(), None);
    let project = open(&mut svc, &mut log, &root);
    let start = json!({"op":"create-project-copy","project":project,"key":"first","start":"remote-default"});
    let idle = svc.wait_poll_fds();
    assert!(request(&mut svc, &mut log, 1, &start).is_none());
    assert!(svc.wait_poll_fds().starts_with(&idle));
    wait_for_copy_step(&svc);
    let cancel = json!({"op":"cancel-project-copy","project":project,"key":"first"});
    assert_eq!(request(&mut svc, &mut log, 2, &cancel).unwrap()["reply"], "ok");
    assert_eq!(project_reply(&mut svc, &mut log, 1)["code"], "cancelled");
    assert_eq!(fs::read_dir(state.0.join("copies")).unwrap().count(), 0);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn failed_publication_releases_the_saved_key_and_preserves_the_occupied_destination() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
    let project = open(&mut svc, &mut log, &root);
    fs::write(root.0.join("text"), "original").unwrap();
    let start = json!({"op":"create-project-copy","project":project,"key":"first"});
    assert!(request(&mut svc, &mut log, 1, &start).is_none());
    wait_for_copy_step(&svc);
    let copies = state.0.join("copies");
    let staging = fs::read_dir(&copies).unwrap().next().unwrap().unwrap().file_name();
    let id = staging.to_str().unwrap().strip_prefix(".preparing-").unwrap();
    let occupied = copies.join(id);
    fs::write(&occupied, "other").unwrap();
    assert!(svc.on_wake(&mut log).replies.is_empty());
    let db = rusqlite::Connection::open(path).unwrap();
    let recorded = || {
        db.query_row("SELECT count(*) FROM project_copies", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(recorded(), 1);
    let cancel = json!({"op":"cancel-project-copy","project":project,"key":"first"});
    assert_eq!(request(&mut svc, &mut log, 2, &cancel).unwrap()["code"], "refused");
    assert_eq!(project_reply(&mut svc, &mut log, 1)["code"], "project-error");
    assert_eq!(recorded(), 0);
    wait_for_folders(&copies, 1);
    assert_eq!(fs::read(&occupied).unwrap(), b"other");
    assert!(request(&mut svc, &mut log, 1, &start).is_none());
    let reply = project_reply(&mut svc, &mut log, 1);
    assert_eq!(reply["reply"], "project-copy", "{reply}");
    assert_ne!(reply["copy"]["id"], id);
    assert_eq!(recorded(), 1);
    assert_eq!(fs::read(&occupied).unwrap(), b"other");
    assert_eq!(fs::read(root.0.join("text")).unwrap(), b"original");
    assert_eq!(handle.spawns(), 0);
}

fn prepare_launch(svc: &mut Service, log: &mut Log, start: &Value) {
    let pending = request(svc, log, 1, start);
    assert!(pending.is_none(), "{pending:?}");
    wait_for_copy_step(svc);
    let effects = svc.on_wake(log);
    assert!(effects.replies.is_empty());
    wait_for_copy_step(svc);
}

#[test]
fn stop_cancel_and_disconnect_before_publication_leave_no_copy_launch_or_prompt() {
    for action in ["stop", "cancel", "disconnect", "occupied"] {
        let state = TempDir::new();
        let root = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
        let idle = svc.wait_poll_fds().len();
        let project = open(&mut svc, &mut log, &root);
        fs::write(root.0.join("text"), "original").unwrap();
        let start = json!({"op":"launch-thread","project":project,"workspace":{"type":"copy"},
            "message":"Check the copy","request_id":"work"});
        prepare_launch(&mut svc, &mut log, &start);
        let folder = state.0.join("copies");
        let staging = fs::read_dir(&folder).unwrap().next().unwrap().unwrap().file_name();
        let id = staging.to_str().unwrap().strip_prefix(".preparing-").unwrap();
        let db = rusqlite::Connection::open(path).unwrap();
        let rows = || {
            db.query_row(
                "SELECT (SELECT count(*) FROM project_copies),
            (SELECT count(*) FROM launch_requests),(SELECT count(*) FROM threads)",
                [],
                |row| Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?, row.get::<_, u32>(2)?)),
            )
            .unwrap()
        };
        assert_eq!(rows(), (0, 0, 0));
        let list = request(&mut svc, &mut log, 2, &json!({"op":"projects"})).unwrap();
        assert_eq!(list["projects"].as_array().unwrap().len(), 1);
        let cancel = json!({"op":"cancel-project-copy","project":project,"key":"work"});
        match action {
            "stop" => {
                let stopped = request(&mut svc, &mut log, 2, &json!({"op":"stop-all"})).unwrap();
                assert_eq!(stopped["stopped"], json!([]));
            }
            "cancel" => assert_eq!(request(&mut svc, &mut log, 2, &cancel).unwrap()["reply"], "ok"),
            "disconnect" => svc.on_peer_gone(1),
            _ => {
                fs::write(folder.join(id), "other").unwrap();
                assert!(svc.on_wake(&mut log).replies.is_empty());
                assert_eq!(rows(), (1, 1, 0));
                assert_eq!(request(&mut svc, &mut log, 2, &cancel).unwrap()["code"], "refused");
            }
        }
        let deadline = Instant::now() + LIMIT;
        let mut replies = Vec::new();
        while svc.wait_poll_fds().len() > idle {
            replies.extend(svc.on_wake(&mut log).replies);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(replies.len(), usize::from(action != "disconnect"), "{action}");
        for reply in replies {
            assert_eq!(reply.peer_id, 1);
            assert_eq!(
                reply.message["code"],
                match action {
                    "stop" => "refused",
                    "cancel" => "cancelled",
                    _ => "project-error",
                }
            );
        }
        assert_eq!(rows(), (0, 0, 0));
        assert_eq!(handle.spawns(), 0);
        assert_eq!(fs::read(root.0.join("text")).unwrap(), b"original");
        wait_for_folders(&folder, usize::from(action == "occupied"));
        if action == "occupied" {
            assert_eq!(fs::read(folder.join(id)).unwrap(), b"other");
        }
    }
}

#[test]
fn a_retry_during_preparation_never_switches_to_a_new_root_default() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
    let project = open(&mut svc, &mut log, &root);
    let db = rusqlite::Connection::open(path).unwrap();
    let set_default = |choice: &str| {
        db.execute(
            "UPDATE projects SET default_workspace=?1 WHERE id=?2",
            [choice, project.as_str().unwrap()],
        )
        .unwrap();
    };
    set_default("copy");
    let start = json!({"op":"launch-thread","project":project,"message":"Only in a copy","request_id":"work"});
    prepare_launch(&mut svc, &mut log, &start);
    let workers = svc.wait_poll_fds();
    set_default("root");
    let mut other = start.clone();
    other["workspace"] = json!({"type":"root"});
    assert_eq!(
        request(&mut svc, &mut log, 4, &other).unwrap()["code"],
        "invalid-request"
    );
    assert!(request(&mut svc, &mut log, 2, &start).is_none());
    assert_eq!(svc.wait_poll_fds(), workers);
    svc.on_peer_gone(1);
    let cancel = json!({"op":"cancel-project-copy","project":project,"key":"work"});
    assert_eq!(request(&mut svc, &mut log, 3, &cancel).unwrap()["reply"], "ok");
    assert_eq!(project_reply(&mut svc, &mut log, 2)["code"], "cancelled");
    assert_eq!(fs::read_dir(state.0.join("copies")).unwrap().count(), 0);
    assert_eq!(handle.spawns(), 0);
}

fn drive_launch_replies(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    expected: usize,
) -> Vec<(u64, Value)> {
    let deadline = Instant::now() + LIMIT;
    let mut replies = Vec::new();
    let mut initialized = handle.spawns();
    while replies.len() < expected {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected} launch replies, got {replies:?}"
        );
        if handle.spawns() > initialized {
            handle.push_event(HarnessEvent::Initialized);
            for reply in svc.on_harness_readable(log).replies {
                replies.push((reply.peer_id, reply.message));
            }
            initialized = handle.spawns();
        }
        for call in handle.take_calls() {
            if let RecordedCall::ProbeModels { cwd } = call {
                let mut catalog = one_model_catalog("fake-model");
                catalog.modes = vec!["ask-first".into(), "full-access".into()];
                handle.push_event(HarnessEvent::ModelsProbed {
                    cwd,
                    result: Ok(catalog),
                });
                for reply in svc.on_harness_readable(log).replies {
                    replies.push((reply.peer_id, reply.message));
                }
            }
        }
        for reply in svc.on_wake(log).replies {
            replies.push((reply.peer_id, reply.message));
        }
        if replies.len() < expected {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    replies
}

#[test]
fn retries_wait_for_a_disconnected_copy_to_cancel_or_publish_and_launch_once() {
    for saved_before_disconnect in [false, true] {
        let state = TempDir::new();
        let root = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
        let project = open(&mut svc, &mut log, &root);
        fs::write(root.0.join("text"), "original").unwrap();
        let start =
            json!({"op":"launch-thread","project":project,"workspace":{"type":"copy"},"request_id":"concurrent"});
        prepare_launch(&mut svc, &mut log, &start);
        let copies = state.0.join("copies");
        let staging = fs::read_dir(&copies).unwrap().next().unwrap().unwrap().file_name();
        let first_id = staging
            .to_str()
            .unwrap()
            .strip_prefix(".preparing-")
            .unwrap()
            .to_owned();
        if saved_before_disconnect {
            assert!(svc.on_wake(&mut log).replies.is_empty());
            let cancel = json!({"op":"cancel-project-copy","project":project,"key":"concurrent"});
            assert_eq!(request(&mut svc, &mut log, 4, &cancel).unwrap()["code"], "refused");
        }
        svc.on_peer_gone(1);
        for peer in [2, 3] {
            let immediate = request(&mut svc, &mut log, peer, &start);
            assert!(
                immediate.is_none(),
                "saved={saved_before_disconnect} peer={peer}: {immediate:?}"
            );
        }
        let replies = drive_launch_replies(&mut svc, &handle, &mut log, 2);
        assert_eq!(replies.len(), 2, "{replies:?}");
        let second = &replies.iter().find(|(p, _)| *p == 2).unwrap().1;
        let third = &replies.iter().find(|(p, _)| *p == 3).unwrap().1;
        assert_eq!(second["reply"], "thread-launched", "{second}");
        assert_eq!(third["reply"], "thread-launched", "{third}");
        assert_eq!(second["thread_id"], third["thread_id"]);
        let copy_id = second["copy_id"].as_str().unwrap();
        assert!(!copy_id.is_empty());
        assert_eq!(third["copy_id"].as_str(), Some(copy_id));
        if saved_before_disconnect {
            assert_eq!(copy_id, first_id);
        } else {
            assert_ne!(copy_id, first_id);
        }
        let db = rusqlite::Connection::open(&path).unwrap();
        let persisted_copy: String = db
            .query_row("SELECT id FROM project_copies", [], |row| row.get(0))
            .unwrap();
        assert_eq!(persisted_copy, copy_id);
        let counts: (i64, i64) = db
            .query_row(
                "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 1));
        assert_eq!(fs::read_dir(&copies).unwrap().count(), 1);
    }
}

#[test]
fn retry_after_explicit_cancel_waits_and_launches_while_cancel_stop_and_disconnect_end_a_waiter() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
    let project = open(&mut svc, &mut log, &root);
    fs::write(root.0.join("text"), "original").unwrap();
    let start =
        json!({"op":"launch-thread","project":project,"workspace":{"type":"copy"},"request_id":"retry-after-cancel"});
    prepare_launch(&mut svc, &mut log, &start);
    let copies = state.0.join("copies");
    let staging = fs::read_dir(&copies).unwrap().next().unwrap().unwrap().file_name();
    let first_id = staging
        .to_str()
        .unwrap()
        .strip_prefix(".preparing-")
        .unwrap()
        .to_owned();
    let cancel = json!({"op":"cancel-project-copy","project":project,"key":"retry-after-cancel"});
    assert_eq!(request(&mut svc, &mut log, 3, &cancel).unwrap()["reply"], "ok");
    assert!(request(&mut svc, &mut log, 2, &start).is_none());
    let replies = drive_launch_replies(&mut svc, &handle, &mut log, 2);
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert_eq!(replies.iter().find(|(p, _)| *p == 1).unwrap().1["code"], "cancelled");
    let launched = &replies.iter().find(|(p, _)| *p == 2).unwrap().1;
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let copy_id = launched["copy_id"].as_str().unwrap();
    assert!(!copy_id.is_empty());
    assert_ne!(copy_id, first_id);
    let db = rusqlite::Connection::open(&path).unwrap();
    let persisted_copy: String = db
        .query_row("SELECT id FROM project_copies", [], |row| row.get(0))
        .unwrap();
    assert_eq!(persisted_copy, copy_id);
    let counts: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (1, 1));
    assert_eq!(fs::read_dir(&copies).unwrap().count(), 1);

    for action in ["cancel", "stop", "disconnect"] {
        let state = TempDir::new();
        let root = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
        let idle = svc.wait_poll_fds().len();
        let project = open(&mut svc, &mut log, &root);
        fs::write(root.0.join("text"), "original").unwrap();
        let start = json!({"op":"launch-thread","project":project,"workspace":{"type":"copy"},"request_id":"work"});
        prepare_launch(&mut svc, &mut log, &start);
        svc.on_peer_gone(1);
        assert!(request(&mut svc, &mut log, 2, &start).is_none());
        match action {
            "cancel" => {
                let cancel = json!({"op":"cancel-project-copy","project":project,"key":"work"});
                assert_eq!(request(&mut svc, &mut log, 3, &cancel).unwrap()["reply"], "ok");
            }
            "stop" => {
                let stopped = request(&mut svc, &mut log, 3, &json!({"op":"stop-all"})).unwrap();
                assert_eq!(stopped["stopped"], json!([]));
            }
            _ => svc.on_peer_gone(2),
        }
        let deadline = Instant::now() + LIMIT;
        let mut replies = Vec::new();
        while svc.wait_poll_fds().len() > idle {
            replies.extend(svc.on_wake(&mut log).replies);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(replies.len(), usize::from(action != "disconnect"), "{action}");
        for reply in replies {
            assert_eq!(reply.peer_id, 2);
            assert_eq!(
                reply.message["code"],
                if action == "cancel" { "cancelled" } else { "refused" }
            );
        }
        let db = rusqlite::Connection::open(&path).unwrap();
        let counts: (i64, i64, i64) = db
            .query_row(
                "SELECT (SELECT count(*) FROM project_copies),
                 (SELECT count(*) FROM launch_requests), (SELECT count(*) FROM threads)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0, 0), "{action}");
        assert_eq!(handle.spawns(), 0, "{action}");
        assert_eq!(fs::read_dir(state.0.join("copies")).unwrap().count(), 0, "{action}");
    }
}

#[test]
fn waiting_retry_never_switches_to_a_new_root_default_after_cancellation() {
    for change_while_waiting in [true, false] {
        let state = TempDir::new();
        let root = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
        let idle = svc.wait_poll_fds().len();
        let project = open(&mut svc, &mut log, &root);
        fs::write(root.0.join("text"), "original").unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        let set_default = |choice: &str| {
            db.execute(
                "UPDATE projects SET default_workspace=?1 WHERE id=?2",
                [choice, project.as_str().unwrap()],
            )
            .unwrap();
        };
        set_default("copy");
        let start = json!({"op":"launch-thread","project":project,"request_id":"default-copy"});
        prepare_launch(&mut svc, &mut log, &start);
        let copies = state.0.join("copies");
        let staging = fs::read_dir(&copies).unwrap().next().unwrap().unwrap().file_name();
        let first_id = staging
            .to_str()
            .unwrap()
            .strip_prefix(".preparing-")
            .unwrap()
            .to_owned();
        if !change_while_waiting {
            set_default("root");
        }
        svc.on_peer_gone(1);
        assert!(request(&mut svc, &mut log, 2, &start).is_none());
        if change_while_waiting {
            set_default("root");
            let deadline = Instant::now() + LIMIT;
            let mut replies = Vec::new();
            while svc.wait_poll_fds().len() > idle || replies.is_empty() {
                replies.extend(svc.on_wake(&mut log).replies);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].peer_id, 2);
            assert_eq!(replies[0].message["code"], "refused");
            let counts: (i64, i64) = db
                .query_row(
                    "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(counts, (0, 0));
            assert_eq!(handle.spawns(), 0);
            assert_eq!(fs::read_dir(&copies).unwrap().count(), 0);
        } else {
            let replies = drive_launch_replies(&mut svc, &handle, &mut log, 1);
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].0, 2);
            assert_eq!(replies[0].1["reply"], "thread-launched", "{}", replies[0].1);
            let copy_id = replies[0].1["copy_id"].as_str().unwrap();
            assert!(!copy_id.is_empty());
            assert_ne!(copy_id, first_id);
            let counts: (i64, i64) = db
                .query_row(
                    "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(counts, (1, 1));
            assert_eq!(fs::read_dir(&copies).unwrap().count(), 1);
        }
    }
}

#[test]
fn expired_copy_waiter_receives_one_timeout_and_never_relaunches() {
    let state = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&state, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    let project = open(&mut svc, &mut log, &root);
    fs::write(root.0.join("text"), "original").unwrap();
    let start = json!({"op":"launch-thread","project":project,"workspace":{"type":"copy"},"request_id":"expire"});
    prepare_launch(&mut svc, &mut log, &start);
    svc.on_peer_gone(1);
    assert!(request(&mut svc, &mut log, 2, &start).is_none());
    svc.expire_copies_for_test();
    assert_eq!(request(&mut svc, &mut log, 3, &start).unwrap()["code"], "working");
    let deadline = Instant::now() + LIMIT;
    let mut replies = Vec::new();
    while svc.wait_poll_fds().len() > idle {
        replies.extend(svc.on_wake(&mut log).replies);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 2);
    assert_eq!(replies[0].message["code"], "project-error");
    assert_eq!(
        replies[0].message["message"],
        "The copy took more than two minutes. Try again or choose another place to work."
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    let counts: (i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM project_copies),
             (SELECT count(*) FROM launch_requests), (SELECT count(*) FROM threads)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(counts, (0, 0, 0));
    assert_eq!(handle.spawns(), 0);
    assert_eq!(fs::read_dir(state.0.join("copies")).unwrap().count(), 0);
}

#[test]
fn bridge_copy_waiter_stops_with_caller_and_relaunches_when_caller_stays_live() {
    for stop_caller in [true, false] {
        let state = TempDir::new();
        let root = TempDir::new();
        let (mut svc, handle, mut log, path) = build_with_config(
            &state,
            full_capabilities(),
            None,
            HarnessConfig {
                kind: HarnessKind::OpenCode,
                ..fake_config()
            },
        );
        let project = open(&mut svc, &mut log, &root);
        fs::write(root.0.join("text"), "original").unwrap();
        let send = json!({"op":"send","cwd":root.0,"project":project,"mode":"full-access","text":"Launch a copy"});
        let sent = request(&mut svc, &mut log, 1, &send).unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        let caller = sent["thread"].as_str().unwrap().to_owned();
        drive_harness_start(&mut svc, &mut log, &caller);
        handle.set_session_mode("main", "full-access");
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: caller.clone(),
            session_id: "main".into(),
            afresh: false,
            catalog: Some(ModelCatalog {
                modes: vec!["full-access".into()],
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
                ..one_model_catalog("fake-model")
            }),
            current_model: Some("fake-model".into()),
        });
        svc.on_harness_readable(&mut log);
        wait_for_project_prompt(&mut svc, &handle, &mut log, &caller, 1);
        let (auth, token) = mcp_credentials(&handle, &caller);
        let call = json!({
            "op": "mcp-call",
            "auth": auth,
            "session": token,
            "meta_session": "main",
            "tool": "launch_thread",
            "arguments": {
                "project": project,
                "workspace": {"type": "copy"},
                "instance": "fake",
                "model": "fake-model",
                "mode": "full-access",
                "request_id": "bridge-copy"
            }
        });
        let idle = svc.wait_poll_fds().len();
        assert!(svc.handle_request(10, false, true, &call, &mut log).reply.is_none());
        wait_for_copy_step(&svc);
        assert!(svc.on_wake(&mut log).replies.is_empty());
        wait_for_copy_step(&svc);
        let copies = state.0.join("copies");
        let staging = fs::read_dir(&copies).unwrap().next().unwrap().unwrap().file_name();
        let first_id = staging
            .to_str()
            .unwrap()
            .strip_prefix(".preparing-")
            .unwrap()
            .to_owned();
        svc.on_peer_gone(10);
        assert!(svc.handle_request(11, false, true, &call, &mut log).reply.is_none());
        let db = rusqlite::Connection::open(&path).unwrap();
        if stop_caller {
            let stop = json!({"op":"stop","thread":caller});
            assert_eq!(request(&mut svc, &mut log, 1, &stop).unwrap()["reply"], "ok");
            let deadline = Instant::now() + LIMIT;
            let mut replies = Vec::new();
            while svc.wait_poll_fds().len() > idle || replies.is_empty() {
                replies.extend(svc.on_wake(&mut log).replies);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].peer_id, 11);
            assert_eq!(replies[0].message["reply"], "mcp-result");
            assert_eq!(replies[0].message["ok"], false);
            let counts: (i64, i64) = db
                .query_row(
                    "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(counts, (0, 1));
            assert_eq!(fs::read_dir(&copies).unwrap().count(), 0);
        } else {
            let replies = drive_launch_replies(&mut svc, &handle, &mut log, 1);
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].0, 11);
            assert_eq!(replies[0].1["reply"], "mcp-result");
            assert_eq!(replies[0].1["ok"], true, "{}", replies[0].1);
            let receipt: Value = serde_json::from_str(replies[0].1["text"].as_str().unwrap()).unwrap();
            let copy_id = receipt["copy_id"].as_str().unwrap();
            assert!(!copy_id.is_empty());
            assert_ne!(copy_id, first_id);
            let counts: (i64, i64) = db
                .query_row(
                    "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(counts, (1, 2));
            assert_eq!(fs::read_dir(&copies).unwrap().count(), 1);
        }
    }
}
