// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FramedStream, VERSION_1};
use crowbar_protocol::lever::LEVER_SOCKET_ENV;
use serde_json::json;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

fn invoke(home: &TempHome, thread: Option<&str>, replies: &[Value], args: &[&str]) -> Output {
    let socket = home.root.join("agent");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut env = vec![(LEVER_SOCKET_ENV, socket.to_str().unwrap())];
    if let Some(id) = thread {
        env.push((crowbar_actions::root_helper::ENV_THREAD_ID, id));
    }
    let out = std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            for incoming in listener.incoming() {
                let mut peer = FramedStream::from_stream(incoming.unwrap(), DEFAULT_MAX_FRAME);
                let until = Instant::now() + Duration::from_secs(5);
                let Ok(version) = peer.read_frame_before::<Value>(until) else {
                    break;
                };
                assert_eq!(version, json!({"version":1}));
                peer.write_version_before(VERSION_1, until).unwrap();
                while let Ok(request) = peer.read_frame_before::<Value>(until) {
                    let answer = match request {
                        q if q == json!({"op":"status"}) => &replies[0],
                        q if q == json!({"op":"list"}) => &replies[1],
                        q if q == json!({"op":"commands","thread":thread.unwrap()}) => &replies[2],
                        other => panic!("Unexpected request {other}"),
                    };
                    peer.write_frame_before(answer, until).unwrap();
                }
            }
        });
        let out = home.run_with_env(args, None, &env);
        drop(UnixStream::connect(&socket).unwrap());
        server.join().unwrap();
        out
    });
    fs::remove_file(socket).unwrap();
    out
}

fn available() -> [Value; 3] {
    [
        json!({"reply":"status","version":"1","models_chosen":true,"harness_started":true,
            "harnesses":[{"id":"work","name":"Example","state":"ready"}]}),
        json!({"reply":"list","threads":[
            {"thread":"other","working":true,"model":"different","title":"private note"},
            {"thread":"current","instance":"work","model":"paint","turns":4,"state":"working","working":true,"cwd":"/private-example"}]}),
        json!({"reply":"commands","known":true,"thread":"current","instance":"work",
            "commands":[{"kind":"skill","name":"imagegen","description":"Private example"}]}),
    ]
}

fn success(out: &Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    let text = std::str::from_utf8(&out.stdout).unwrap();
    for hidden in ["private-example", "private note", "Private example", "current", "paint"] {
        assert!(!text.contains(hidden), "{text}");
    }
    serde_json::from_str(text).unwrap()
}

#[test]
fn only_an_active_model_with_an_advertised_image_generator_offers_artwork() {
    let home = TempHome::new("art-offer");
    let query = |thread, replies: &[Value]| success(&invoke(&home, thread, replies, &["theme", "artwork", "--json"]));
    let thread = Some("current");
    let mut replies = available();
    let offer = query(thread, &replies);
    assert_eq!(offer["status"], "offered");
    assert_eq!(offer["offer"].as_str().unwrap().len(), 64);
    assert_eq!(query(None, &replies[..1])["status"], "ask-agent");
    let mut inactive = replies.clone();
    inactive[0]["harnesses"][0]["state"] = json!("locked");
    assert_eq!(query(None, &inactive[..1])["status"], "unavailable");
    assert_eq!(query(thread, &inactive[..1])["status"], "unavailable");
    let mut lost = replies.clone();
    lost[1]["threads"][1]["working"] = json!(false);
    assert_eq!(query(thread, &lost[..2])["status"], "ask-agent");
    lost[1]["threads"][1]["working"] = json!(true);
    lost[2]["instance"] = json!("other");
    assert_eq!(query(thread, &lost)["status"], "unknown");
    lost[2]["instance"] = json!("work");
    lost[2]["thread"] = json!("other");
    assert_eq!(query(thread, &lost)["status"], "unknown");
    replies[2]["commands"] = json!([{"name":"view-image","description":"imagegen"},{"name":"capture"}]);
    assert_eq!(query(thread, &replies)["status"], "unsupported");
    replies[2]["known"] = json!(false);
    assert_eq!(query(thread, &replies)["status"], "unknown");
    replies[1]["threads"][1]["model"] = Value::Null;
    assert_eq!(query(thread, &replies[..2])["status"], "no-model");
    replies[0]["models_chosen"] = json!(false);
    assert_eq!(query(None, &replies[..1])["status"], "no-model");
    let disconnected = home.run_with_env(
        &["theme", "artwork"],
        None,
        &[(LEVER_SOCKET_ENV, home.root.to_str().unwrap())],
    );
    assert!(disconnected.status.success());
    let text = String::from_utf8(disconnected.stdout).unwrap();
    assert!(text.contains("unavailable") && text.contains("Generate"), "{text}");
    assert!(!home.xdg_config.exists());
}
