// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, read_frame, write_frame};
use crowbar_protocol::lever::DirectoryIdentity;
use std::os::unix::net::UnixStream;

const KEY: &str = "0123456789abcdef0123456789abcdef";

fn asked(peer: &mut UnixStream, op: &str) -> Value {
    let request = read_frame::<Value>(peer, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(request["op"], op);
    request
}

fn say(peer: &mut UnixStream, value: Value) {
    write_frame(peer, &value).unwrap();
}

fn during(phone: &Phone, request: Value, lever: impl FnOnce()) -> Value {
    std::thread::scope(|scope| {
        let reply = scope.spawn(|| phone.lever(request));
        lever();
        reply.join().unwrap()
    })
}

fn negotiate(phone: &Phone) {
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["projects"]});
    assert_eq!(phone.negotiate(offer)["features"], json!(["projects"]));
}

fn run(status: &str, elapsed: u32) -> Value {
    json!({"run_id":"a-1","project":"p","script_id":"test","name":"Test","command":"make","cwd":"/project",
        "setup":false,"status":status,"elapsed_ms":elapsed,"stdout":"Passed","stderr":"","stdout_truncated":false,
        "stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0})
}

fn project_list() -> Value {
    let info = |id: &str| {
        json!({"id":id,"revision":id,"name":"Project","path":"/project","folders":[],"pinned":false,
        "defaults":{},"default_workspace":"root","thread_count":0,"exists_on_disk":true,"is_git_repo":true,"copies":[],
        "scripts":[{"id":"test","name":"Test","command":"make","run_on_copy_create":true},
            {"id":"far","name":"Test","command":"make","folder":"/other","run_on_copy_create":true}]})
    };
    json!({"reply":"project-list","projects":[info("p2"), info("p")]})
}

fn copy_status(id: &str) -> Value {
    let folder = |path: String| json!({"path":path,"identity":"i"});
    json!({"source_available":true,"working_available":true,"copy":{"id":id,"project":"p","key":KEY,
        "source":folder("/project".into()),"working":folder(format!("/state/copies/{id}")),"start":"current",
        "created_at":1,"files":1,"bytes":1,"exclusions":[]}})
}

fn event(kind: &str, value: Value) -> Value {
    let mut value = value;
    value["event"] = kind.into();
    value
}

#[test]
fn archived_projects_reach_only_a_session_that_reads_them_and_can_be_restored() {
    let host = start();
    negotiate(&host.phone);
    let list = json!({"type":"projects"});
    let full = json!([
        {"id":"p","name":"Project","details":{"icon":"folder","pinned":false,"archived":false}},
        {"id":"gone","name":"Old","details":{"icon":"pencil","pinned":true,"archived":true}}
    ]);
    let plain = json!([{"id":"p","name":"Project"}]);
    let mut new = host.phone.subscribe(None);
    let mut old = host.reader.subscribe(None);
    assert_eq!(new.snapshot().1["projects"], full);
    assert_eq!(old.snapshot().1["projects"], plain);
    assert_eq!(host.phone.lever(list.clone())["projects"], full);
    assert_eq!(host.reader.lever(list)["projects"], plain);
    host.person.event(json!({"event":"notes-changed","project":"p"}));
    let update = |socket: &mut client::Socket| match socket.read() {
        Frame::Event { event, .. } => serde_json::to_value(event).unwrap(),
        Frame::Resync { .. } => panic!("unexpected gap"),
    };
    assert_eq!(update(&mut new), json!({"type":"notes_changed","project":"p"}));
    assert_eq!(update(&mut old), json!({"type":"threads","threads":[],"removed":[]}));
    assert_eq!(
        host.phone.lever(json!({"type":"restore_project","project":"p"}))["type"],
        "error"
    );
    assert_eq!(
        host.phone.lever(json!({"type":"restore_project","project":"gone"}))["type"],
        "ok"
    );
    assert_eq!(host.person.action("restore-project")["archive"], "a1");
    host.person.quiet();
}

#[test]
fn a_project_archive_that_waits_for_windows_keeps_the_stream_when_it_ends() {
    let host = start();
    let mut live = host.phone.subscribe(None);
    let (before, _) = live.snapshot();
    let archive = json!({"type":"archive_project","project":"p","revision":"wait"});
    let mut events = 0;
    for (mut end, listed) in [
        (json!({"reply":"project-archived","project":"p","archive":"a2"}), None),
        (json!({"reply":"kept","thread":"t","project":"p"}), None),
        (json!({"reply":"error","code":"refused","message":"Changed"}), None),
        (
            json!({"reply":"error","code":"refused","message":"Removed"}),
            Some(json!([])),
        ),
        (
            json!({"reply":"error","code":"refused","message":"Archived"}),
            Some(json!([{"id":"p","name":"Project",
            "primary":"/project","archive":"a2"}])),
        ),
    ] {
        assert_eq!(host.phone.lever(archive.clone())["message"], "Waiting on desktop");
        end["request"] = host.person.action("archive-project")["request"].clone();
        assert_eq!(host.phone.lever(archive.clone())["message"], "Waiting on desktop");
        host.person.quiet();
        if let Some(hidden) = &listed {
            host.person
                .event(json!({"event":"projects","projects":[],"hidden":hidden}));
            events += 1;
        }
        host.person.event(end);
        assert_eq!(
            host.phone.lever(json!({"type":"mark_unread","thread":"t"}))["type"],
            "ok"
        );
        host.person.action("mark-unread");
        events += 1;
    }
    let mut last = before;
    for _ in 0..events {
        let Frame::Event { cursor, .. } = live.read() else {
            panic!("the stream restarted")
        };
        assert!(cursor.follows(&last));
        last = cursor;
    }
}

#[test]
fn folders_are_listed_and_opened_only_inside_the_home() {
    let host = start();
    let home = host.dir.path().canonicalize().unwrap();
    for path in ["work/book", "work/art", ".private/keys"] {
        fs::create_dir_all(home.join(path)).unwrap();
    }
    std::os::unix::fs::symlink("/usr", home.join("work/out")).unwrap();
    std::os::unix::fs::symlink("../.private/keys", home.join("work/keys")).unwrap();
    for path in [
        "..",
        "work/../..",
        "/usr",
        "work/out",
        "work/keys",
        ".private",
        "~",
        "work/",
        "missing",
    ] {
        for request in [
            json!({"type":"list_folders","path":path}),
            json!({"type":"open_project","path":path,"project":null}),
            json!({"type":"open_project","path":path,"project":"p"}),
            json!({"type":"create_project","parent":path,"name":"new"}),
        ] {
            host.reader.refused(request.clone(), 403);
            let reply = host.phone.lever(request);
            assert_eq!(
                reply["message"], "Choose a folder in your home that is not hidden.",
                "{path}"
            );
        }
    }
    let work = home.join("work");
    let identity = |path: &Path| DirectoryIdentity::at(path).unwrap().0;
    let listing = during(&host.phone, json!({"type":"list_folders","path":"work"}), || {
        let mut peer = person::connect(&host.listener);
        let request = asked(&mut peer, "list-dirs");
        assert_eq!(request["path"], work.to_str().unwrap());
        assert_eq!(request["exact"], true);
        let entry = |name: &str| json!({"name":name,"path":work.join(name)});
        let entries = ["art", "book", "keys", "out"].map(entry);
        say(
            &mut peer,
            json!({"reply":"dirs","path":work,"home":home,"repository":home,"identity":identity(&work),
            "entries":entries}),
        );
    });
    assert_eq!(
        listing,
        json!({"type":"folders","path":"work","folders":["art","book"],"repository":false,"more":false})
    );
    let book = work.join("book");
    let opened = during(
        &host.phone,
        json!({"type":"open_project","path":"work/book","project":null}),
        || {
            let mut peer = person::connect(&host.listener);
            let request = asked(&mut peer, "open-project");
            assert_eq!(request["path"], book.to_str().unwrap());
            assert_eq!(request["expected_identity"], identity(&book));
            assert!(request.get("create").is_none());
            say(&mut peer, json!({"reply":"project-saved","project":"new"}));
        },
    );
    assert_eq!(opened, json!({"type":"project_saved","project":"new"}));
    let made = json!({"type":"create_project","parent":"work","name":"garden"});
    let refused = during(&host.phone, made, || {
        let mut peer = person::connect(&host.listener);
        let request = asked(&mut peer, "open-project");
        assert_eq!(request["path"], work.join("garden").to_str().unwrap());
        assert_eq!(request["create"], true);
        let message = format!("Could not create {}. No space left.", work.join("garden").display());
        say(&mut peer, json!({"reply":"error","message":message}));
    });
    assert_eq!(refused["message"], "Could not create ~/work/garden. No space left.");
    host.person.quiet();
}

#[test]
fn a_copy_being_made_does_not_hold_stop_and_the_thread_starts_in_it() {
    let host = start();
    let prepare = json!({"type":"prepare_copy","project":"p","key":KEY,"start":{"type":"branch","name":"main"}});
    host.reader.refused(prepare.clone(), 403);
    let copy = during(&host.phone, prepare.clone(), || {
        let mut peer = person::connect(&host.listener);
        let request = asked(&mut peer, "create-project-copy");
        assert_eq!(request["key"], KEY);
        assert_eq!(request["start"], json!({"branch":"main"}));
        assert_eq!(host.phone.lever(prepare)["type"], "preparing");
        assert_eq!(
            host.phone.lever(json!({"type":"stop","thread":"t","turn":"1"}))["type"],
            "ok"
        );
        host.person.action("stop");
        let folder = |path: &str| json!({"path":path,"identity":"i"});
        say(
            &mut peer,
            json!({"reply":"project-copy","copy":{"id":"c","project":"p","key":KEY,"source":folder("/project"),
            "working":folder("/copies/c"),"start":"current","created_at":1,"files":1,"bytes":1,"exclusions":[],
            "git":{"branch":"lever/c","source_branch":null,"source_revision":null,"base_revision":null}}}),
        );
    });
    assert_eq!(
        copy,
        json!({"type":"copy","copy":{"id":"c","branch":"lever/c","unavailable":null}})
    );
    let send = |place: Value, project: Value| {
        json!({"type":"send","text":"Start","target":{"type":"new","project":project,"instance":"h",
            "model":"m","effort":null,"mode":"ask","place":place}})
    };
    let place = json!({"type":"copy","id":"c","key":KEY});
    let sent = during(&host.phone, send(place.clone(), json!("p")), || {
        let mut peer = person::connect(&host.listener);
        let request = asked(&mut peer, "launch-thread");
        assert_eq!(
            request,
            json!({"op":"launch-thread","project":"p","workspace":{"type":"existing_copy","id":"c"},"message":"Start",
                "instance":"h","model":"m","mode":"ask","request_id":KEY})
        );
        assert_eq!(host.phone.lever(send(place, json!("p")))["type"], "preparing");
        say(
            &mut peer,
            json!({"reply":"thread-launched","thread_id":"new","title":"Start","link":"","project_id":"p","cwd":"/copies/c",
                "instance":"h","harness_name":"Demo","model":"m","mode":"ask","state":"working"}),
        );
    });
    assert_eq!(sent, json!({"type":"sent","thread":"new"}));
    let sent = during(&host.phone, send(json!({"type":"folder"}), json!("p")), || {
        let mut peer = person::connect(&host.listener);
        let request = asked(&mut peer, "send");
        assert_eq!(request["workspace"], json!({"type":"root"}));
        assert_eq!(
            (&request["project"], &request["cwd"]),
            (&json!("p"), &json!("/project"))
        );
        assert_eq!(
            host.phone.lever(json!({"type":"stop","thread":"t","turn":"1"}))["type"],
            "ok"
        );
        host.person.action("stop");
        say(&mut peer, json!({"reply":"sent","thread":"new","turn":1}));
    });
    assert_eq!(sent, json!({"type":"sent","thread":"new"}));
    for (place, project) in [
        (json!({"type":"copy","id":"c","key":"short"}), json!("p")),
        (json!({"type":"copy","id":"c","key":KEY}), Value::Null),
        (json!({"type":"folder"}), Value::Null),
    ] {
        assert_eq!(host.phone.lever(send(place, project))["type"], "error");
    }
    host.person.quiet();
}

#[test]
fn an_action_answers_with_its_run_and_keeps_its_connection_until_it_ends() {
    let host = start();
    negotiate(&host.phone);
    let mut live = host.phone.subscribe(None);
    live.snapshot();
    let request = json!({"type":"run_action","project":"p","action":"test","revision":"r1","copy":null});
    let mut held = None;
    let started = during(&host.phone, request.clone(), || {
        let mut peer = person::connect(&host.listener);
        assert_eq!(asked(&mut peer, "projects")["watch"], true);
        say(&mut peer, json!({"reply":"projects","projects":[]}));
        let run_request = asked(&mut peer, "run-project-script");
        assert_eq!(run_request["expected_revision"], "r1");
        assert_eq!(run_request["setup"], false);
        let mut ours = run("starting", 0);
        ours["request_id"] = run_request["request_id"].clone();
        say(&mut peer, event("project-script", ours));
        held = Some(peer);
    });
    assert_eq!(started, json!({"type":"run","run":"a-1"}));
    assert_eq!(
        host.phone.lever(json!({"type":"stop_action","run":"a-1"}))["type"],
        "ok"
    );
    assert_eq!(host.person.action("cancel-project-script")["run_id"], "a-1");
    assert_eq!(host.phone.lever(request)["message"], "This action is already running.");
    for (status, elapsed) in [("starting", 0), ("running", 10), ("running", 250), ("running", 500)] {
        host.person.event(event("project-script", run(status, elapsed)));
    }
    let mut published = |status: &str, output: &str| {
        let Frame::Event {
            event: Event::ProjectRun { run },
            ..
        } = live.read()
        else {
            panic!("expected a run")
        };
        let run = serde_json::to_value(run).unwrap();
        assert_eq!((&run["status"], &run["stdout"]), (&json!(status), &json!(output)));
    };
    published("starting", "");
    published("running", "");
    assert_eq!(
        host.phone.lever(json!({"type":"stop_action","run":"a-1"}))["type"],
        "ok"
    );
    assert_eq!(host.person.action("cancel-project-script")["run_id"], "a-1");
    let mut peer = held.unwrap();
    peer.set_nonblocking(true).unwrap();
    let open = std::io::Read::read(&mut peer, &mut [0]).unwrap_err();
    assert_eq!(open.kind(), std::io::ErrorKind::WouldBlock);
    host.person.event(event("project-script", run("stopped", 600)));
    published("stopped", "Passed");
    let actions = during(&host.phone, json!({"type":"project_actions","project":"p"}), || {
        let mut peer = person::connect(&host.listener);
        assert_eq!(asked(&mut peer, "list-projects")["search"], "p");
        say(&mut peer, json!({"reply":"project-list","projects":[],"cursor":16}));
        assert_eq!(asked(&mut peer, "list-projects")["cursor"], 16);
        say(&mut peer, project_list());
    });
    assert_eq!(actions["revision"], "p");
    let setup = actions["actions"].as_array().unwrap().iter();
    let setup: Vec<_> = setup.map(|action| (&action["id"], &action["copy_setup"])).collect();
    assert_eq!(setup, [(&json!("test"), &json!(true)), (&json!("far"), &json!(false))]);
    assert_eq!(actions["runs"][0]["status"], "stopped");
}

#[test]
fn the_desktops_run_of_the_same_action_is_never_taken_for_the_phones() {
    let host = start();
    negotiate(&host.phone);
    let mut live = host.phone.subscribe(None);
    live.snapshot();
    let mut asked_with = Vec::new();
    for (action, desktop) in [("test", Value::Null), ("far", json!("desktop-1"))] {
        let (theirs, own) = (format!("a-desktop-{action}"), format!("a-phone-{action}"));
        let event = |id: &str, request: &Value| {
            let mut run = run("starting", 0);
            run["run_id"] = id.into();
            run["script_id"] = action.into();
            run["request_id"] = request.clone();
            event("project-script", run)
        };
        let request = json!({"type":"run_action","project":"p","action":action,"revision":"r1","copy":null});
        let started = during(&host.phone, request, || {
            let mut peer = person::connect(&host.listener);
            asked(&mut peer, "projects");
            say(&mut peer, json!({"reply":"projects","projects":[]}));
            let request = asked(&mut peer, "run-project-script")["request_id"].take();
            for (id, request) in [(&theirs, &desktop), (&own, &request)] {
                say(&mut peer, event(id, request));
                host.person.event(event(id, request));
            }
            asked_with.push(request);
        });
        assert_eq!(started, json!({"type":"run","run":own}));
        assert_eq!(
            host.phone.lever(json!({"type":"stop_action","run":started["run"]}))["type"],
            "ok"
        );
        assert_eq!(host.person.action("cancel-project-script")["run_id"], own);
        for id in [&theirs, &own] {
            let Frame::Event {
                event: Event::ProjectRun { run },
                ..
            } = live.read()
            else {
                panic!("expected a run")
            };
            let run = serde_json::to_value(run).unwrap();
            assert_eq!(run["id"], *id);
            assert_eq!(run.get("request_id"), None);
        }
    }
    let gone = "Choose an action listed for this project.";
    let request = json!({"type":"run_action","project":"p","action":"gone","revision":"r1","copy":null});
    let refused = during(&host.phone, request, || {
        let mut peer = person::connect(&host.listener);
        asked(&mut peer, "projects");
        say(&mut peer, json!({"reply":"projects","projects":[]}));
        asked(&mut peer, "run-project-script");
        say(
            &mut peer,
            json!({"reply":"error","code":"invalid-request","message":gone}),
        );
    });
    assert_eq!(refused, json!({"type":"error","message":gone}));
    let [Value::String(first), Value::String(second)] = &asked_with[..] else {
        panic!("{asked_with:?}")
    };
    assert_ne!(first, second);
}

#[test]
fn an_action_can_run_in_each_copy_at_once_and_keeps_a_result_for_each() {
    let host = start();
    let mut held = Vec::new();
    for id in ["c1", "c2"] {
        let request = json!({"type":"run_action","project":"p","action":"test","revision":"r1","copy":id});
        let started = during(&host.phone, request.clone(), || {
            let mut peer = person::connect(&host.listener);
            assert_eq!(asked(&mut peer, "project-copies")["id"], id);
            say(&mut peer, json!({"reply":"project-copies","copies":[copy_status(id)]}));
            asked(&mut peer, "projects");
            say(&mut peer, json!({"reply":"projects","projects":[]}));
            let folder = format!("/state/copies/{id}");
            let run_request = asked(&mut peer, "run-project-script");
            assert_eq!(run_request["copy_path"], folder.as_str());
            let mut run = run("starting", 0);
            run["request_id"] = run_request["request_id"].clone();
            run["run_id"] = format!("a-{id}").into();
            run["cwd"] = folder.into();
            say(&mut peer, event("project-script", run.clone()));
            run["status"] = "succeeded".into();
            held.push((peer, run));
        });
        assert_eq!(started["run"], format!("a-{id}"), "{started}");
        assert_eq!(host.phone.lever(request)["message"], "This action is already running.");
    }
    for (_, run) in &held {
        host.person.event(event("project-script", run.clone()));
    }
    host.phone.lever(json!({"type":"seen","thread":"t"}));
    let actions = during(&host.phone, json!({"type":"project_actions","project":"p"}), || {
        let mut peer = person::connect(&host.listener);
        asked(&mut peer, "list-projects");
        say(&mut peer, project_list());
    });
    let runs = actions["runs"].as_array().unwrap().iter();
    let runs: Vec<_> = runs.map(|run| (&run["copy"], &run["status"])).collect();
    let done = json!("succeeded");
    assert_eq!(runs, [(&json!("c1"), &done), (&json!("c2"), &done)]);
}

#[test]
fn folders_that_never_answer_leave_other_project_requests_working() {
    let host = start();
    let list = json!({"type":"list_folders","path":""});
    std::thread::scope(|scope| {
        let waiting = [(); 2].map(|()| scope.spawn(|| host.phone.lever(list.clone())));
        let mut peers = [(); 2].map(|()| person::connect(&host.listener));
        for peer in &mut peers {
            asked(peer, "list-dirs");
        }
        let busy = host.phone.lever(list.clone());
        assert_eq!(busy["message"], "Other folders are slow to answer. Try again.");
        let start = during(&host.phone, json!({"type":"project_start","project":"p"}), || {
            let mut peer = person::connect(&host.listener);
            asked(&mut peer, "check-work-folder");
            say(
                &mut peer,
                json!({"reply":"work-folder","project":"p","folder":"/project"}),
            );
        });
        assert_eq!(start["type"], "project_start");
        for peer in &mut peers {
            say(peer, json!({"reply":"error","message":"Slow"}));
        }
        for reply in waiting {
            assert_eq!(reply.join().unwrap()["message"], "Slow");
        }
    });
}

#[test]
fn a_restored_project_answers_after_the_desktop_archived_it_while_it_waited() {
    let host = start();
    let thread = json!({"type":"archive","thread":"w","archived":true});
    assert_eq!(host.phone.lever(thread)["message"], "Waiting on desktop");
    host.person.action("archive");
    let same_id = json!({"type":"archive_project","project":"w","revision":"wait"});
    assert_eq!(host.phone.lever(same_id)["message"], "Waiting on desktop");
    assert_eq!(host.person.action("archive-project")["project"], "w");
    let waits = json!({"type":"archive_project","project":"p","revision":"wait"});
    assert_eq!(host.phone.lever(waits)["message"], "Waiting on desktop");
    host.person.action("archive-project");
    host.person.event(json!({"event":"projects","projects":[],
        "hidden":[{"id":"p","name":"Project","primary":"/project","archive":"a2"}]}));
    assert_eq!(
        host.phone.lever(json!({"type":"restore_project","project":"p"}))["type"],
        "ok"
    );
    assert_eq!(host.person.action("restore-project")["archive"], "a2");
    host.person
        .event(json!({"event":"projects","projects":[{"id":"p","name":"Project","primary":"/project"}]}));
    host.phone
        .lever(json!({"type":"archive_project","project":"p","revision":"wait"}));
    assert_eq!(host.person.action("archive-project")["project"], "p");
}
