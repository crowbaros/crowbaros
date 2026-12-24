use super::common::{BIN, TempDir};
use crowbar_ipc::frames::{self, DEFAULT_MAX_FRAME, VERSION_1};
use crowbar_protocol::lever::Reply;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(30);

fn readable(fd: &impl AsFd) {
    let mut fds = [PollFd::new(fd, PollFlags::IN)];
    assert_eq!(poll(&mut fds, Some(&Timespec::try_from(LIMIT).unwrap())).unwrap(), 1);
}

fn accept_call(listener: &UnixListener) -> UnixStream {
    readable(listener);
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    stream.set_write_timeout(Some(LIMIT)).unwrap();
    frames::state_version(&mut stream, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
    let call: Value = frames::read_frame(&mut stream, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(call["op"], "mcp-call");
    assert_eq!(call["tool"], "wait_thread");
    assert_eq!(call["arguments"], json!({"thread_id":"t-target"}));
    assert_eq!(call["meta_session"], "helper");
    stream
}

#[test]
fn wait_thread_bridge_keeps_reading_cancellation_and_closes_pending_sockets_on_eof() {
    let dir = TempDir::new();
    let socket = dir.0.join("tools");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut child = Command::new(BIN)
        .arg("mcp-bridge")
        .env("HOME", &dir.0)
        .env("XDG_CONFIG_HOME", dir.0.join(".config"))
        .env("XDG_DATA_HOME", dir.0.join(".local/share"))
        .env("XDG_RUNTIME_DIR", &dir.0)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("OPENCODE_CONFIG")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("OPENCODE_CONFIG_CONTENT")
        .env_remove("OPENCODE_DB")
        .env("CROWBAR_MCP_SOCKET", &socket)
        .env("CROWBAR_MCP_AUTH", "example")
        .env("CROWBAR_MCP_SESSION", "session")
        .env_remove("CROWBAR_MCP_META_SESSION_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut read = || {
        if output.buffer().is_empty() {
            readable(output.get_ref());
        }
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let wait = |id: Value| {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"wait_thread","arguments":{"thread_id":"t-target"},"_meta":{"sessionId":"helper"}}})
    };
    let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}});
    let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
    let ordinary = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"wait","arguments":{"on":"notification_arrived"}}});
    writeln!(input, "{ordinary}").unwrap();
    readable(&listener);
    let (mut held, _) = listener.accept().unwrap();
    held.set_read_timeout(Some(LIMIT)).unwrap();
    frames::state_version(&mut held, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
    let request: Value = frames::read_frame(&mut held, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(request["tool"], "wait");
    writeln!(input, "{}", wait(json!(4))).unwrap();
    let mut following = accept_call(&listener);
    writeln!(input, "{cancel}\n{ping}").unwrap();
    assert_eq!(held.read(&mut [0]).unwrap(), 0);
    assert_eq!(read()["id"], 2);
    frames::write_frame(
        &mut following,
        &Reply::McpResult {
            ok: true,
            text: "current".into(),
            image: None,
        },
    )
    .unwrap();
    assert_eq!(read()["id"], 4);
    writeln!(input, "{}", wait(json!(1))).unwrap();
    readable(&listener);
    let (mut opening, _) = listener.accept().unwrap();
    opening.set_read_timeout(Some(LIMIT)).unwrap();
    let version: Value = frames::read_frame(&mut opening, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(version, json!({"version": VERSION_1}));
    rustix::net::listen(&listener, 0).unwrap();
    let queued = UnixStream::connect(&socket).unwrap();
    writeln!(input, "{}\n{ping}", wait(json!(99))).unwrap();
    let busy = read();
    assert_eq!(busy["id"], 99);
    assert_eq!(busy["result"]["isError"], true);
    assert_eq!(read()["id"], 2);
    drop(queued);
    drop(listener.accept().unwrap());
    rustix::net::listen(&listener, 8).unwrap();
    writeln!(input, "{cancel}\n{ping}").unwrap();
    assert_eq!(opening.read(&mut [0]).unwrap(), 0);
    assert_eq!(read()["id"], 2);
    writeln!(input, "{}\n{}", wait(json!(1)), wait(json!("1"))).unwrap();
    let mut cancelled = accept_call(&listener);
    let mut other = accept_call(&listener);
    let list = json!({"jsonrpc":"2.0","id":7,"method":"tools/list"});
    let accept_list = || {
        readable(&listener);
        let (mut listing, _) = listener.accept().unwrap();
        listing.set_read_timeout(Some(LIMIT)).unwrap();
        frames::state_version(&mut listing, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
        let request: Value = frames::read_frame(&mut listing, DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(request["op"], "mcp-list-tools");
        listing
    };
    writeln!(input, "{list}").unwrap();
    let mut listing = accept_list();
    writeln!(input, "{cancel}\n{ping}").unwrap();
    assert_eq!(cancelled.read(&mut [0]).unwrap(), 0);
    assert_eq!(read(), json!({"jsonrpc":"2.0","id":2,"result":{}}));
    frames::write_frame(
        &mut listing,
        &Reply::McpTools {
            tools: vec![json!({"name":"example"})],
            complete: false,
        },
    )
    .unwrap();
    let tools = read();
    assert_eq!(tools["id"], 7);
    let names = tools["result"]["tools"].as_array().unwrap();
    assert!(names.iter().any(|tool| tool["name"] == "example"));
    assert!(names.iter().any(|tool| tool["name"] == "wait_thread"));
    writeln!(input, "{list}").unwrap();
    drop(accept_list());
    let tools = read();
    let names = tools["result"]["tools"].as_array().unwrap();
    assert!(names.iter().any(|tool| tool["name"] == "wait_thread"));
    writeln!(input, "{list}").unwrap();
    frames::write_frame(
        &mut accept_list(),
        &Reply::McpTools {
            tools: Vec::new(),
            complete: true,
        },
    )
    .unwrap();
    assert_eq!(read()["result"]["tools"], json!([]));
    frames::write_frame(
        &mut other,
        &Reply::McpResult {
            ok: true,
            text: "finished".into(),
            image: None,
        },
    )
    .unwrap();
    assert_eq!(
        read(),
        json!({"jsonrpc":"2.0", "id":"1", "result":{"content":[{"type":"text","text":"finished"}],"isError":false}})
    );

    let image = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"generate_image","arguments":{"prompt":"cat"}}});
    let accept_image = || {
        readable(&listener);
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        frames::state_version(&mut stream, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
        let request: Value = frames::read_frame(&mut stream, DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(request["tool"], "generate_image");
        stream
    };
    writeln!(input, "{image}").unwrap();
    let mut cancelled_image = accept_image();
    writeln!(input, "{cancel}\n{ping}").unwrap();
    assert_eq!(cancelled_image.read(&mut [0]).unwrap(), 0);
    assert_eq!(read()["id"], 2);
    let mut pending_image = image;
    pending_image["id"] = json!(5);
    writeln!(input, "{pending_image}").unwrap();
    let mut abandoned_image = accept_image();

    writeln!(input, "{}", wait(json!(3))).unwrap();
    let mut abandoned = accept_call(&listener);
    abandoned.write_all(&[0, 0]).unwrap();
    writeln!(input, "{ping}").unwrap();
    assert_eq!(read()["id"], 2);
    writeln!(input, "{ordinary}").unwrap();
    readable(&listener);
    let (mut last, _) = listener.accept().unwrap();
    last.set_read_timeout(Some(LIMIT)).unwrap();
    frames::state_version(&mut last, VERSION_1, DEFAULT_MAX_FRAME).unwrap();
    let request: Value = frames::read_frame(&mut last, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(request["tool"], "wait");
    drop(input);
    assert_eq!(abandoned.read(&mut [0]).unwrap(), 0);
    assert_eq!(abandoned_image.read(&mut [0]).unwrap(), 0);
    frames::write_frame(
        &mut last,
        &Reply::McpResult {
            ok: true,
            text: "ordinary".into(),
            image: None,
        },
    )
    .unwrap();
    let result = read();
    assert_eq!(result["id"], 1);
    assert_eq!(result["result"]["content"][0]["text"], "ordinary");
    readable(output.get_ref());
    assert_eq!(output.read(&mut [0]).unwrap(), 0);
    assert!(child.wait().unwrap().success());
}

#[test]
fn wait_thread_reaches_its_deadline_in_the_service_loop_and_leaves_the_target_working() {
    use super::common::{
        RunningLever, ask_lever, handshake, my_uid, read_until, send, text_of, turn_events, wait_until, write_script,
    };

    let dir = TempDir::new();
    let folder = dir.0.join("Manual");
    std::fs::create_dir(&folder).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"modes":true, "turns":[{"match":"Target","steps":[{"kind":"text","text":"Working"}],"stall":true}]}),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut person = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let project = ask_lever(&mut drawer, json!({"op":"open-project","path":folder}))["project"].clone();
    assert!(project.is_string());
    let start = |peer: &mut UnixStream, message: &str| {
        let sent = ask_lever(peer, json!({"op":"send","text":message,"cwd":folder}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        sent["thread"].as_str().unwrap().to_owned()
    };
    let target = start(&mut person, "Target");
    read_until(&mut person, |f| f["event"] == "text" && f["thread"] == target);
    write_script(
        &dir.0,
        &json!({"modes":true, "turns":[
            {"match":"Caller","steps":[{"kind":"text","text":"Ready"}]},
            {"match":"Check","steps":[{"kind":"mcp_call","id":"check","tool":"wait_thread",
                "arguments":{"thread_id":target,"timeout_ms":80},"reply":"{mcp_result}"}]}
        ]}),
    );
    let mut client = handshake(&lever.person);
    let caller = start(&mut client, "Caller");
    assert_eq!(text_of(&turn_events(&mut client, &caller, 1)), "Ready");
    wait_until("both threads in the project", || {
        let listed = ask_lever(&mut drawer, json!({"op":"list"}));
        listed["threads"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["project"] == project)
            .count()
            == 2
    });
    let mut check = || {
        let (_, turn) = send(&mut client, Some(&caller), "Check");
        let events = turn_events(&mut client, &caller, turn);
        assert!(!events.iter().any(|e| e["event"] == "request"));
        assert_eq!(events.last().unwrap()["event"], "done");
        let text = text_of(&events);
        serde_json::from_str::<Value>(&text).unwrap_or_else(|err| panic!("{text}: {err}"))
    };
    let before = std::time::Instant::now();
    let timeout = check();
    assert!(before.elapsed() >= Duration::from_millis(80));
    assert_eq!(timeout["timed_out"], true);
    assert_eq!(timeout["state"], "working");
    assert_eq!(timeout["thread_id"], target);
    assert!(timeout.get("last_answer_preview").is_none());
    let stopped = ask_lever(&mut drawer, json!({"op":"stop","thread":target}));
    assert_eq!(stopped["reply"], "ok");
    assert_eq!(turn_events(&mut person, &target, 1).last().unwrap()["event"], "stopped");
    let result = check();
    assert_eq!(result["state"], "stopped");
    assert_eq!(result["turn"], 1);
    assert_eq!(result["timed_out"], false);
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
}
