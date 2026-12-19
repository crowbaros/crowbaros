use super::*;
use crowbar_ipc::frames;
use crowbar_lever::channel::{Channel, Peer};
use crowbar_lever::harness::{HarnessEvent, TurnOutcome};
use crowbar_lever::service::Broadcast;
use crowbar_protocol::launcher::{self, PersonRequest};
use crowbar_protocol::lever::{MAX_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE};
use std::io::{BufRead, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::thread::JoinHandle;

fn fixture(bytes: Vec<u8>) -> (Caller, JoinHandle<()>) {
    let (url, gate, server) = slow_fixture_server(bytes);
    let mut caller = Caller::new("full-access", &url);
    caller
        .svc
        .set_image_launcher_for_test(caller.dir.0.join("launcher.sock"));
    gate.0.lock().unwrap().1 = true;
    (caller, server)
}

fn generate(caller: &mut Caller, server: JoinHandle<()>) -> (PathBuf, Vec<Broadcast>, Value) {
    let path = caller.dir.0.join("private file.png");
    let outcome = caller.generate(json!({"prompt":"landscape","output_path":path}));
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let effects = caller.svc.on_wake(&mut caller.log);
        events.extend(
            effects
                .broadcasts
                .into_iter()
                .filter(|event| event.message["kind"] == "generate_image"),
        );
        if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == PEER) {
            server.join().unwrap();
            assert_eq!(reply.message["ok"], true, "{}", reply.message["text"]);
            let meta: Value = serde_json::from_str(reply.message["text"].as_str().unwrap()).unwrap();
            assert_eq!(meta["path"], path.to_str().unwrap());
            return (path, events, reply.message);
        }
        assert!(Instant::now() < deadline, "image worker never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn surface_resume(svc: &mut Service, log: &mut Log, thread: &str) -> (Peer, UnixStream, Value) {
    let (server, mut client) = UnixStream::pair().unwrap();
    server.set_nonblocking(true).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let channel = Channel {
        peer: "surface",
        whose: "surface",
        uid: crowbar_ipc::current_euid(),
        is_person: false,
        is_tool: false,
    };
    let mut peer = Peer::new(13, server, channel);
    let hello = json!({"version":frames::VERSION_1});
    client.write_all(&frames::encode_frame(&hello)).unwrap();
    client
        .write_all(&frames::encode_frame(&json!({"op":"resume","thread":thread})))
        .unwrap();
    assert!(peer.on_readable(svc, log).0);
    assert_eq!(
        frames::read_frame::<Value>(&mut client, frames::DEFAULT_MAX_FRAME).unwrap(),
        hello
    );
    let resumed: Value = frames::read_frame(&mut client, frames::DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(resumed["reply"], "resumed");
    assert!(peer.is_subscribed(thread));
    (peer, client, resumed)
}

#[test]
fn surface_receives_one_preview_on_the_right_act_and_restores_it_without_the_original() {
    for subagent in [false, true] {
        let png = sample_png(720, 360);
        let digest = format!("{:x}", Sha256::digest(&png));
        let (mut caller, server) = fixture(png);
        let thread = caller.thread.clone();
        let (mut peer, mut client, _) = surface_resume(&mut caller.svc, &mut caller.log, &thread);
        let helper = |state: &str| HarnessEvent::SubagentUpdated {
            thread_id: thread.clone(),
            harness_subagent_id: "helper".into(),
            title: Some("Illustrator".into()),
            state: Some(state.into()),
            error: None,
            from_launcher: false,
        };
        if subagent {
            caller.harness.register_subagent("helper", None);
            caller.harness.push_event(helper("working"));
            caller.call["meta_session"] = json!("helper");
        } else {
            caller.harness.push_event(HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: "Here.".into(),
            });
        }
        caller.svc.on_harness_readable(&mut caller.log);
        let (path, events, _) = generate(&mut caller, server);
        let [event] = events.as_slice() else {
            panic!("expected exactly one completed act")
        };
        assert_eq!(event.thread_id, thread);
        assert!(peer.queue_event(&event.message, 7));
        assert!(peer.on_writable());
        let live: Value = frames::read_frame(&mut client, frames::DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(live["event"], if subagent { "subagent-act" } else { "act" });
        assert_eq!(live["title"], "Generate image");
        assert_eq!(live["state"], "done");
        if !subagent {
            assert_eq!(live["at"], 5);
        }
        assert_eq!(live["seq"], 7);
        assert!(live.get("detail").is_none());
        let preview = &live["generated_image"];
        let saved = caller
            .dir
            .0
            .join("attachments")
            .join(&thread)
            .join("generated")
            .join(format!("{}.png", preview["id"].as_str().unwrap()));
        assert_eq!(preview["source"], json!({"provider":"Local pictures"}));
        assert_eq!(preview["model"], "gpt-image-1");
        assert_eq!(preview["mime_type"], "image/png");
        assert_eq!(preview["width"], 720);
        assert_eq!(preview["height"], 360);
        let thumb = base64::engine::general_purpose::STANDARD
            .decode(preview["thumbnail_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), thumb);
        assert!(thumb.len() <= MAX_THUMBNAIL_PNG_BYTES);
        let png = image::load_from_memory_with_format(&thumb, ImageFormat::Png).unwrap();
        assert_eq!(
            (png.width(), png.height()),
            (THUMBNAIL_MAX_EDGE, THUMBNAIL_MAX_EDGE / 2)
        );
        if subagent {
            caller.harness.push_event(helper("done"));
        }
        caller.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        caller.svc.on_harness_readable(&mut caller.log);
        caller.check_private();
        drop(caller.svc);
        drop(caller.db);
        std::fs::remove_file(&path).unwrap();
        let (mut svc, mut log) = build_service(&caller.dir, LeverSettings::default(), caller.keyring);
        svc.set_image_launcher_for_test(caller.dir.0.join("launcher.sock"));
        let (mut peer, mut client, resumed) = surface_resume(&mut svc, &mut log, &thread);
        let turn = &resumed["turns"][0];
        client
            .write_all(&frames::encode_frame(
                &json!({"op":"read-turns","thread":thread,"before":2}),
            ))
            .unwrap();
        assert!(peer.on_readable(&mut svc, &mut log).0);
        let page: Value = frames::read_frame(&mut client, frames::DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(page["turns"][0], *turn);
        let owner = if subagent { &turn["subagents"][0] } else { turn };
        let acts = owner["acts"].as_array().unwrap();
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0]["generated_image"], *preview);
        assert_eq!(acts[0]["order"], live["order"]);
        assert_eq!(acts[0]["act"], live["act"]);
        let mut read = json!({"op":"read-text","thread":thread,"turn":1,"text":live["event"],"act":live["act"]});
        if subagent {
            assert_eq!(owner["subagent"], live["subagent"]);
            read["subagent"] = live["subagent"].clone();
        }
        let reply = svc.handle_request(14, false, false, &read, &mut log).reply.unwrap();
        assert_eq!(reply["reply"], "error");
        for frame in [&live, &resumed, &page, &reply] {
            let bytes = frame.to_string();
            assert!(!bytes.contains("private file"));
            assert!(!bytes.contains(&digest));
        }
        let request = json!({"op":"open-generated-image","id":preview["id"],"thread":thread,"target":"viewer"});
        client.write_all(&frames::encode_frame(&request)).unwrap();
        assert!(peer.on_readable(&mut svc, &mut log).0);
        assert!(!peer.wants_read());
        let missing = wait_for_peer_reply(&mut svc, &mut log, peer.id());
        assert_eq!(missing["status"], "missing");
        assert_eq!(missing["id"], preview["id"]);
        let attachment = json!({"op":"read-attachment","thread":thread,"id":preview["id"]});
        let refused = svc
            .handle_request(14, false, false, &attachment, &mut log)
            .reply
            .unwrap();
        assert_eq!(refused["reply"], "error");
        let delete = json!({"op":"delete","thread":thread});
        let deleted = svc.handle_request(14, true, false, &delete, &mut log).reply.unwrap();
        assert_eq!(deleted["reply"], "deleted", "{deleted}");
        assert!(!saved.exists());
    }
}

#[test]
fn refusing_the_image_rolls_back_the_act_and_emits_no_preview() {
    let (mut caller, server) = fixture(sample_png(40, 32));
    caller
        .db
        .execute_batch(
            "CREATE TRIGGER reject_image BEFORE INSERT ON generated_images BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
    let (path, events, _) = generate(&mut caller, server);
    assert!(path.exists());
    assert!(events.is_empty());
    assert!(!caller.dir.0.join("attachments").exists());
    let count: i64 = caller
        .db
        .query_row(
            "SELECT (SELECT count(*) FROM acts) + (SELECT count(*) FROM generated_images)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn the_surface_gets_a_compact_preview_even_when_the_original_is_too_large_for_mcp() {
    let mut state = 19u64;
    let rgb = ImageBuffer::from_fn(800, 600, |_, _| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        Rgb([(state >> 32) as u8, (state >> 40) as u8, (state >> 48) as u8])
    });
    let mut data = Cursor::new(Vec::new());
    rgb.write_to(&mut data, ImageFormat::Png).unwrap();
    let bytes = data.into_inner();
    assert!(bytes.len() > 1024 * 1024);
    let (mut caller, server) = fixture(bytes);
    let (_, events, reply) = generate(&mut caller, server);
    assert!(reply.get("image").is_none());
    let [event] = events.as_slice() else {
        panic!("missing generated image")
    };
    let thumbnail = event.message["generated_image"]["thumbnail_base64"].as_str().unwrap();
    let png = base64::engine::general_purpose::STANDARD.decode(thumbnail).unwrap();
    assert!(png.len() <= MAX_THUMBNAIL_PNG_BYTES);
    let preview = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
    assert_eq!((preview.width(), preview.height()), (240, 180));
    caller.check_private();
}

fn accept_launcher(listener: &UnixListener, response: &Value) -> PersonRequest {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "missing launcher request");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("{error}"),
        }
    };
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).unwrap();
    writeln!(stream, "{response}").unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn only_a_verified_record_can_launch_viewer_or_reveal_in_files_and_a_retry_recovers() {
    let (mut caller, server) = fixture(sample_png(40, 32));
    let (path, events, _) = generate(&mut caller, server);
    let [event] = events.as_slice() else {
        panic!("missing generated image")
    };
    let id = &event.message["generated_image"]["id"];
    let Caller {
        mut svc,
        mut log,
        thread,
        dir,
        ..
    } = caller;
    let listener = UnixListener::bind(dir.0.join("launcher.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let request = json!({"op":"open-generated-image","thread":thread,"id":id,"target":"viewer"});
    for (person, tool) in [(true, false), (false, true)] {
        assert_eq!(
            svc.handle_request(2, person, tool, &request, &mut log).reply.unwrap()["reply"],
            "error"
        );
    }
    assert_eq!(
        svc.handle_thread_request(2, false, &thread, &request, &mut log)
            .reply
            .unwrap()["reply"],
        "error"
    );
    for (key, value, expected) in [
        ("thread", "other", "missing"),
        ("thread", "../other", "error"),
        ("id", "image-unknown", "missing"),
        ("id", "../outside", "error"),
        ("target", "terminal", "error"),
        ("path", "other", "error"),
    ] {
        let mut invalid = request.clone();
        invalid[key] = json!(value);
        let reply = svc.handle_request(2, false, false, &invalid, &mut log).reply.unwrap();
        assert_eq!(
            reply["status"].as_str().or_else(|| reply["reply"].as_str()),
            Some(expected)
        );
    }
    let bytes = std::fs::read(&path).unwrap();
    let original = dir.0.join("moved.png");
    std::fs::rename(&path, &original).unwrap();
    for expected in ["missing", "changed", "changed"] {
        assert!(svc.handle_request(2, false, false, &request, &mut log).reply.is_none());
        let reply = wait_for_peer_reply(&mut svc, &mut log, 2);
        assert_eq!(reply["status"], expected);
        assert_eq!(&reply["id"], id);
        assert_eq!(reply["thread"], thread);
        if expected == "missing" {
            std::os::unix::fs::symlink(&original, &path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
            std::fs::write(&path, vec![0; bytes.len()]).unwrap();
        }
    }
    assert!(listener.accept().is_err());
    std::fs::write(&path, bytes).unwrap();
    for (target, desktop, success) in [
        ("viewer", launcher::VIEWER_DESKTOP, false),
        ("viewer", launcher::VIEWER_DESKTOP, true),
        ("files", launcher::FILES_DESKTOP, true),
    ] {
        let mut open = request.clone();
        open["target"] = json!(target);
        assert!(svc.handle_request(2, false, false, &open, &mut log).reply.is_none());
        let response = if success {
            json!({"ok":true})
        } else {
            json!({"ok":false,"error":path})
        };
        let PersonRequest::Launch { desktop: app, args } = accept_launcher(&listener, &response) else {
            panic!("expected a launch")
        };
        assert_eq!(app, desktop);
        assert_eq!(args, [path.to_str().unwrap()]);
        let reply = wait_for_peer_reply(&mut svc, &mut log, 2);
        assert_eq!(reply["reply"], "generated-image-launch");
        assert_eq!(reply["status"], if success { "opened" } else { "unavailable" });
        assert!(!reply.to_string().contains("private file"));
    }
    assert!(listener.accept().is_err());
}
