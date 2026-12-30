#[path = "project/alternatives.rs"]
mod alternatives;
#[path = "project/capacity.rs"]
mod capacity;
#[path = "project/integration.rs"]
mod integration;
#[path = "project/ordering.rs"]
mod ordering;
#[path = "project/routing.rs"]
mod routing;
#[path = "project/status.rs"]
mod status;

use super::*;

fn person(lab: &Lab) -> impl FnMut(Value) -> Value {
    let mut socket = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    write_framed(&mut socket, &json!({"version":1}));
    assert_eq!(read_framed(&mut socket)["version"], 1);
    move |request| {
        write_framed(&mut socket, &request);
        read_framed(&mut socket)
    }
}

fn books() -> Lab {
    let mut lab = Lab::empty();
    for folder in ["one/Book", "two/Book", "Notes"] {
        fs::create_dir_all(lab.directory.join("home").join(folder)).unwrap();
    }
    let turn = json!({"steps":[{"kind":"text","text":"Read "},{"kind":"text","text":"{prompt}"}]});
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"writer",
            "modes":true,
            "turns":[turn,turn,turn]
        })),
    );
    lab
}

#[test]
fn a_terminal_project_opens_quietly_streams_into_one_conversation_and_replays_a_lost_receipt() {
    let lab = books();
    let mut query = person(&lab);
    let [one, two, notes] = ["one/Book", "two/Book", "Notes"].map(|folder| {
        let path = lab.directory.join("home").join(folder);
        let reply = query(json!({"op":"open-project","path":path}));
        assert_eq!(reply["reply"], "project-saved", "{reply}");
        reply["project"].as_str().unwrap().to_owned()
    });
    let ambiguous = lab.run(&["project", "Book", "Do not guess"], "");
    assert_eq!(ambiguous.status, 1, "{ambiguous:?}");
    assert!(ambiguous.err.contains(&one) && ambiguous.err.contains(&two));
    let read = lab.run(&["project", &two], "/resend\n");
    assert!(read.err.contains("no unsent message"), "{read:?}");
    assert_eq!(read.status, 0, "{read:?}");
    assert!(read.err.contains("two/Book") && read.err.contains("Access"), "{read:?}");
    assert!(query(json!({"op":"list"}))["threads"].as_array().unwrap().is_empty());
    assert!(lab.rpc_messages().is_empty());
    let first = [
        "project",
        "Notes",
        "--key",
        "index",
        "--model",
        "writer",
        "--effort",
        "high",
        "the index",
    ];
    let reply = lab.run(&first, "");
    assert_eq!(reply.status, 0, "{reply:?}");
    assert_eq!(reply.out, "Read the index\n");
    assert!(reply.err.contains("--key index") && reply.err.contains("Access") && reply.err.contains("/Notes"));
    let thread = only_thread(&lab);
    let before = lab.rpc_messages();
    let read = lab.run(&["project", &notes], "");
    assert_eq!(read.status, 0, "{read:?}");
    assert!(read.out.contains("Read the index"), "{read:?}");
    let retry = lab.run(&first, "");
    assert_eq!(retry.status, 0, "{retry:?}");
    assert!(retry.err.contains("already accepted"), "{retry:?}");
    assert_eq!(
        lab.run(&["project", &notes, "--key", "index", "Different"], "").status,
        1
    );
    assert_eq!(lab.rpc_messages(), before);
    let update = query(json!({"op":"update-project","project":notes,"name":"Manual"}));
    assert_eq!(update["reply"], "project-updated", "{update}");
    let next = lab.run(&["project", "Manual"], "the cover\nthe ending\n");
    assert_eq!(next.status, 0, "{next:?}");
    assert!(
        next.out.contains("Read the cover") && next.out.contains("Read the ending"),
        "{next:?}"
    );
    assert_eq!(only_thread(&lab), thread);
    let list = query(json!({"op":"list"}));
    let row = &list["threads"][0];
    assert_eq!(row["conversation"], true);
    assert_eq!(row["project"], notes);
    assert_eq!(row["turns"], 3);
    assert_eq!(row["model"], "writer");
    assert_eq!(row["effort"], "high");
    let fresh = lab.run(&["launch", "Manual", "--title", "Separate work"], "");
    assert_eq!(fresh.status, 0, "{fresh:?}");
    let list = query(json!({"op":"list"}));
    let rows = list["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r["thread"] != thread && r["conversation"] != true));
    let open = lab.run(&["project", "Manual"], "");
    assert!(
        open.err.contains(&thread) && open.out.contains("Read the ending"),
        "{open:?}"
    );
}

#[test]
fn a_terminal_conversation_makes_a_copy_only_on_send_and_keeps_it_on_return() {
    let lab = books();
    let mut query = person(&lab);
    let folder = lab.directory.join("home/Notes");
    fs::write(folder.join("draft"), "original").unwrap();
    let project = query(json!({"op":"open-project","path":folder}))["project"].clone();
    let read = lab.run(&["project", "Notes", "--copy", "current"], "");
    assert_eq!(read.status, 0, "{read:?}");
    assert!(read.err.contains("Separate copy on first send"));
    assert_eq!(
        query(json!({"op":"project-copies","project":project}))["copies"],
        json!([])
    );
    assert!(lab.rpc_messages().is_empty());
    let args = [
        "project",
        "Notes",
        "--key",
        "copy-notes",
        "--copy",
        "current",
        "the draft",
    ];
    let first = lab.run(&args, "");
    assert_eq!(first.status, 0, "{first:?}");
    let list = query(json!({"op":"list"}));
    let row = &list["threads"][0];
    let path = row["copy_path"].as_str().unwrap();
    assert_eq!(row["cwd"], path);
    assert_eq!(row["copy_source"], json!(folder));
    assert!(first.err.contains(path));
    assert_eq!(lab.run(&args, "").status, 0);
    let second = lab.run(&["project", "Notes", "the title"], "");
    assert_eq!(second.status, 0, "{second:?}");
    assert!(second.err.contains(path) && second.err.contains("Access"), "{second:?}");
    assert_eq!(
        lab.run(&["project", "Notes", "--copy", "none", "Do not move"], "")
            .status,
        1
    );
    assert_eq!(
        query(json!({"op":"project-copies","project":project}))["copies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(query(json!({"op":"list"}))["threads"][0]["turns"], 2);
    assert_eq!(only_thread(&lab), row["thread"]);
}

#[test]
fn a_terminal_retry_after_a_lost_reply_follows_the_original_turn_until_it_finishes() {
    let mut lab = Lab::empty();
    let go = lab.directory.join("go");
    let folder = lab.directory.join("home/Book");
    fs::create_dir_all(&folder).unwrap();
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer"}],
            "default_model":"writer",
            "turns":[{"steps":[{"kind":"await_file","path":go},{"kind":"text","text":"The index is ready."}]}]
        })),
    );
    let mut query = person(&lab);
    let saved = query(json!({"op":"open-project","path":folder}));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let relay = Lab::empty();
    let socket = relay.directory.join("runtime/crowbar-lever");
    fs::create_dir(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let client = relay.agent(&["project", "Book", "Check the index"]).spawn().unwrap();
    let (mut connection, _) = listener.accept().unwrap();
    assert_eq!(read_framed(&mut connection), json!({"version":1}));
    write_framed(&mut connection, &json!({"version":1}));
    let request = loop {
        let frame = read_framed(&mut connection);
        if frame["op"] == "send" {
            break frame;
        }
        let reply = query(frame);
        assert_ne!(reply["reply"], "error", "{reply}");
        write_framed(&mut connection, &reply);
    };
    assert_eq!(request["conversation"], saved["project"]);
    let accepted = query(request.clone());
    assert_eq!(accepted["reply"], "sent", "{accepted}");
    drop(connection);
    drop(query);
    let lost = Ran::of(client.wait_with_output().unwrap());
    assert_ne!(lost.status, 0, "{lost:?}");
    let key = request["draft_key"].as_str().unwrap();
    let id = saved["project"].as_str().unwrap();
    assert!(lost.err.contains(&format!("project {id} --key {key}")), "{lost:?}");
    let mut attached = Running::start(lab.agent(&["project", "Book", "--key", key, "Check the index"]));
    attached.wait_for_err("already accepted");
    attached.wait_for_out("> Check the index");
    fs::write(go, "").unwrap();
    attached.wait_for_out("The index is ready.");
    assert_eq!(attached.ended(), 0);
    assert_eq!(only_thread(&lab), accepted["thread"]);
    let list = person(&lab)(json!({"op":"list"}));
    assert_eq!(list["threads"][0]["turns"], 1);
}

#[test]
fn a_terminal_leaves_the_conversation_when_its_thread_moves_away() {
    use crowbar_protocol::lever::DirectoryIdentity;
    let lab = books();
    let mut query = person(&lab);
    let mut place = |folder: &str| {
        let path = lab.directory.join("home").join(folder);
        let opened = query(json!({"op":"open-project","path":path}));
        assert_eq!(opened["reply"], "project-saved", "{opened}");
        json!({"project":opened["project"], "cwd":path, "folder_identity":DirectoryIdentity::at(&path).unwrap()})
    };
    let from = place("Notes");
    let to = place("one/Book");
    let sent = lab.run(&["project", "Notes", "--key", "review", "the title"], "");
    assert_eq!(sent.status, 0, "{sent:?}");
    let thread = only_thread(&lab);
    let mut reading = Running::start(lab.agent(&["project", "Notes"]));
    reading.wait_for_out("Read the title");
    let moved = query(json!({"op":"move-to-project","thread":thread,"turns":1,"from":from,"to":to}));
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    reading.wait_for_err("Open the project again");
    assert_eq!(reading.ended(), 0);
    for name in ["Notes", "Book"] {
        let read = lab.run(&["project", name], "");
        assert_eq!(read.status, 0, "{read:?}");
        assert!(read.out.is_empty(), "{read:?}");
    }
    let old = lab.run(&["project", "Notes", "--key", "review", "the title"], "");
    assert_eq!(old.status, 1, "{old:?}");
    assert!(old.out.is_empty(), "{old:?}");
    assert_eq!(only_thread(&lab), thread);
}

fn project_connection(lab: &Lab, args: &[&str]) -> (Running, UnixStream) {
    client_connection(lab, || Running::start(lab.agent(args)))
}

fn client_connection<T>(lab: &Lab, start: impl FnOnce() -> T) -> (T, UnixStream) {
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let client = start();
    let (mut connection, _) = listener.accept().unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(read_framed(&mut connection), json!({"version":1}));
    write_framed(&mut connection, &json!({"version":1}));
    (client, connection)
}

#[test]
fn the_terminal_remembers_a_codex_choice_before_the_first_message_when_auto_is_unavailable() {
    let lab = Lab::empty();
    let (mut keys, screen) = terminal();
    let (mut child, mut connection) = client_connection(&lab, || {
        lab.agent(&[])
            .stdin(screen.try_clone().unwrap())
            .stderr(screen)
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    });
    let request = read_framed(&mut connection);
    assert_eq!(request["op"], "models");
    write_framed(
        &mut connection,
        &json!({"reply":"models","instance":"fixture","supported":true,
            "default":"reader","models":[{"id":"writer"},{"id":"reader"}],
            "modes":[{"id":"read-only","name":"Read only"},{"id":"workspace-write","name":"Workspace write"},
                     {"id":"unrestricted","name":"Full access"}]}),
    );
    assert_eq!(read_framed(&mut connection)["op"], "instances");
    write_framed(
        &mut connection,
        &json!({"reply":"instances","instances":[
            {"kind":"codex","id":"fixture","name":"Fixture","program":"harness","enabled":true,"state":"signed-in"}
        ]}),
    );
    let mut shown = Vec::new();
    screen_until(&mut keys, &mut shown, "Mode: ");
    let prompt = String::from_utf8_lossy(&shown);
    for choice in [
        "read-only  Read only",
        "workspace-write  Workspace write",
        "unrestricted  Full access",
    ] {
        assert!(prompt.contains(choice), "{prompt}");
    }
    assert!(
        !prompt.contains("workspace-write+automatic") && !prompt.contains("> "),
        "{prompt}"
    );
    keys.write_all(b"remember-read-only\n").unwrap();
    assert_eq!(
        read_framed(&mut connection),
        json!({"op":"remember-mode","instance":"fixture","cwd":request["cwd"],"model":"reader","mode":"read-only"})
    );
    write_framed(&mut connection, &json!({"reply":"ok"}));
    screen_until(&mut keys, &mut shown, "> ");
    keys.write_all(b"Check the references\n").unwrap();
    let send = read_framed(&mut connection);
    assert_eq!(send["op"], "send", "{send}");
    assert_eq!(send["text"], "Check the references");
    assert_eq!(send["mode"], "read-only");
    write_framed(&mut connection, &json!({"reply":"sent","thread":"t-1","turn":1}));
    write_framed(&mut connection, &json!({"event":"done","thread":"t-1","turn":1}));
    shown.clear();
    screen_until(&mut keys, &mut shown, "> ");
    keys.write_all(&[4]).unwrap();
    assert_eq!(connection.read(&mut [0]).unwrap(), 0);
    assert!(child.wait().unwrap().success());
}

#[test]
fn the_terminal_checks_inherited_auto_before_taking_a_message() {
    for (project, settings) in [
        (json!({"mode":"auto","model":"reader"}), json!({"mode":"full-access"})),
        (
            json!({"instance":"other","mode":"plan","model":"writer"}),
            json!({"remembered_modes":{"fixture":"auto"}}),
        ),
        (json!({}), json!({"mode":"auto"})),
        (json!({}), json!({})),
    ] {
        let lab = Lab::empty();
        let (mut client, mut connection) = project_connection(&lab, &[]);
        assert_eq!(read_framed(&mut connection)["op"], "models");
        writeln!(client.child.stdin.as_mut().unwrap(), "Check the references").unwrap();
        write_framed(
            &mut connection,
            &json!({"reply":"models","instance":"fixture","supported":true,"project_start":project,
                "default":"writer","models":[{"id":"writer"},{"id":"reader","auto_unavailable":true}],
                "modes":[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"}]}),
        );
        assert_eq!(read_framed(&mut connection)["op"], "instances");
        write_framed(
            &mut connection,
            &json!({"reply":"instances","instances":[
                {"kind":"claude-code","id":"fixture","name":"Fixture","program":"harness","enabled":true,"state":"signed-in"}
            ],"new_thread":settings,"last_pick":{"instance":"fixture","model":"reader"}}),
        );
        client.wait_for_err("Choose an available mode with --mode.");
        assert_eq!(client.ended(), 1);
        let err = client.err.lock().unwrap();
        assert!(err.contains(crowbar_protocol::lever::MODEL_WITHOUT_AUTO), "{err}");
        assert!(err.contains("plan  Plan"), "{err}");
    }
}

#[test]
fn the_terminal_checks_auto_only_on_the_effective_model_when_models_are_hidden() {
    for (args, project, default, blocked) in [
        (&["--model", "reader"][..], json!({}), "writer", true),
        (&[][..], json!({"model":"reader"}), "writer", true),
        (&[][..], json!({}), "reader", true),
        (&[][..], json!({}), "writer", false),
    ] {
        let lab = Lab::empty();
        let (mut client, mut connection) = project_connection(&lab, args);
        assert_eq!(read_framed(&mut connection)["op"], "models");
        writeln!(client.child.stdin.take().unwrap(), "Check the references").unwrap();
        let mut offer = json!({"reply":"models","instance":"fixture","supported":true,"project_start":project,
            "default":default,"models":[{"id":"writer"}],
            "modes":[{"id":"auto","name":"Auto"},{"id":"plan","name":"Plan"}]});
        if !blocked || default == "reader" {
            offer["models"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"other","auto_unavailable":true}));
        }
        write_framed(&mut connection, &offer);
        let request = read_framed(&mut connection);
        assert_eq!(request["op"], "instances", "{request}");
        write_framed(
            &mut connection,
            &json!({"reply":"instances","instances":[
                {"kind":"claude-code","id":"fixture","name":"Fixture","program":"harness","enabled":true,
                 "state":"signed-in","models":{"hidden":["reader"]}}
            ],"new_thread":{"remembered_modes":{"fixture":"auto"}},"last_pick":{"instance":"fixture","model":"reader"}}),
        );
        let request = read_framed(&mut connection);
        if blocked {
            assert_eq!(request["op"], "models", "{request}");
            assert_eq!(request["include_hidden"], true, "{request}");
            offer["models"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"reader","auto_unavailable":true}));
            write_framed(&mut connection, &offer);
            client.wait_for_err("Choose an available mode with --mode.");
            assert_eq!(client.ended(), 1);
            let err = client.err.lock().unwrap();
            assert!(err.contains(crowbar_protocol::lever::MODEL_WITHOUT_AUTO), "{err}");
        } else {
            assert_eq!(request["op"], "send", "{request}");
            assert_eq!(request["text"], "Check the references");
            assert!(request.get("model").is_none(), "{request}");
            write_framed(&mut connection, &json!({"reply":"sent","thread":"t-1","turn":1}));
            write_framed(&mut connection, &json!({"event":"done","thread":"t-1","turn":1}));
            assert_eq!(client.ended(), 0);
        }
    }
}

fn codex_start(
    lab: &Lab,
    args: &[&str],
    project: Value,
    settings: Value,
    auto: bool,
    blocked_model: bool,
) -> (Running, UnixStream) {
    let (mut client, mut connection) = project_connection(lab, args);
    assert_eq!(read_framed(&mut connection)["op"], "models");
    writeln!(client.child.stdin.as_mut().unwrap(), "Check the references").unwrap();
    let mut modes = vec![
        json!({"id":"read-only","name":"Read only"}),
        json!({"id":"workspace-write","name":"Workspace write"}),
    ];
    if auto {
        modes.push(json!({"id":"workspace-write+automatic","name":"Auto"}));
    }
    write_framed(
        &mut connection,
        &json!({"reply":"models","instance":"fixture","supported":true,"project_start":project,
            "default":"writer","models":[{"id":"writer","auto_unavailable":blocked_model}],"modes":modes}),
    );
    assert_eq!(read_framed(&mut connection)["op"], "instances");
    write_framed(
        &mut connection,
        &json!({"reply":"instances","instances":[
            {"kind":"codex","id":"fixture","name":"Codex","program":"codex","enabled":true,"state":"signed-in"}
        ],"new_thread":settings}),
    );
    (client, connection)
}

#[test]
fn codex_auto_requires_an_offered_alternative_before_the_terminal_sends() {
    for (args, project, settings, blocked_model) in [
        (&[][..], json!({}), json!({}), false),
        (&[][..], json!({"mode":"auto"}), json!({}), false),
        (&[][..], json!({}), json!({"mode":"auto"}), false),
        (
            &["--mode", "workspace-write+automatic"][..],
            json!({}),
            json!({}),
            false,
        ),
        (&[][..], json!({}), json!({}), true),
    ] {
        let lab = Lab::empty();
        let (mut client, mut connection) = codex_start(&lab, args, project, settings, blocked_model, blocked_model);
        assert_eq!(connection.read(&mut [0]).unwrap(), 0);
        assert_eq!(client.ended(), 1);
        let err = client.err.lock().unwrap();
        let reason = if blocked_model {
            crowbar_protocol::lever::MODEL_WITHOUT_AUTO
        } else {
            crowbar_protocol::lever::HARNESS_WITHOUT_AUTO
        };
        assert!(err.contains(reason), "{err}");
        assert!(
            err.contains("read-only  Read only") && err.contains("workspace-write  Workspace write"),
            "{err}"
        );
        assert!(
            !err.contains("unrestricted") && !err.contains("workspace-write+automatic"),
            "{err}"
        );
        assert!(err.contains("Choose an available mode with --mode."), "{err}");
    }
}

#[test]
fn codex_auto_is_not_substituted_when_the_harness_has_only_generic_auto() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["--mode", "workspace-write+automatic"]);
    assert_eq!(read_framed(&mut connection)["op"], "models");
    writeln!(client.child.stdin.take().unwrap(), "Check the references").unwrap();
    write_framed(
        &mut connection,
        &json!({"reply":"models","instance":"claude","supported":true,
            "default":"writer","models":[{"id":"writer"}],"modes":[{"id":"auto","name":"Auto"}]}),
    );
    assert_eq!(connection.read(&mut [0]).unwrap(), 0);
    assert_eq!(client.ended(), 1);
    let err = client.err.lock().unwrap();
    assert!(err.contains("Choose a mode offered by this harness."), "{err}");
}

#[test]
fn codex_auto_uses_the_offered_id_for_an_explicit_terminal_choice() {
    for (instance, modes) in [("claude", json!([{"id":"auto","name":"Auto"}])), ("acp", json!([]))] {
        let lab = Lab::empty();
        let (mut client, mut connection) = codex_start(
            &lab,
            &["--mode", "auto"],
            json!({}),
            json!({"mode":"ask-first"}),
            true,
            false,
        );
        let send = read_framed(&mut connection);
        assert_eq!(send["op"], "send", "{send}");
        assert_eq!(send["text"], "Check the references");
        assert_eq!(send["mode"], "workspace-write+automatic");
        write_framed(
            &mut connection,
            &json!({"reply":"error","code":"project-error","message":"The project changed."}),
        );
        client.wait_for_err("The project changed.");
        writeln!(client.child.stdin.take().unwrap(), "Check the index").unwrap();
        assert_eq!(read_framed(&mut connection)["op"], "models");
        write_framed(
            &mut connection,
            &json!({"reply":"models","instance":instance,"supported":true,"project_start":{"instance":instance},
            "default":"writer","models":[{"id":"writer"}],"modes":modes}),
        );
        let next = read_framed(&mut connection);
        assert_eq!(next["op"], "send", "{next}");
        assert_eq!(next["text"], "Check the index");
        assert_eq!(next["mode"], "auto");
        write_framed(&mut connection, &json!({"reply":"sent","thread":"t-1","turn":1}));
        write_framed(&mut connection, &json!({"event":"done","thread":"t-1","turn":1}));
        assert_eq!(client.ended(), 0);
    }
}

fn project_list(connection: &mut UnixStream, threads: Value) {
    for (op, reply) in [
        (
            "projects",
            json!({"reply":"projects","projects":[{"id":"book","name":"Book","primary":"/book"}]}),
        ),
        ("list", json!({"reply":"list","threads":threads})),
    ] {
        assert_eq!(read_framed(connection)["op"], op);
        write_framed(connection, &reply);
    }
}

fn configured_project(connection: &mut UnixStream) -> Value {
    project_list(connection, json!([]));
    for (op, reply) in [
        (
            "check-work-folder",
            json!({"reply":"work-folder","project":"book","folder":"/book"}),
        ),
        (
            "instances",
            json!({"reply":"instances","instances":[
                {"kind":"codex","id":"fixture","name":"Fixture","program":"harness","enabled":true,"state":"signed-in"}
            ]}),
        ),
    ] {
        assert_eq!(read_framed(connection)["op"], op);
        write_framed(connection, &reply);
    }
    json!({"reply":"models","instance":"fixture","supported":true,"access_source":"user",
        "default":"writer","models":[{"id":"writer","name":"Writer"}],
        "modes":[{"id":"unrestricted","name":"Full access"},{"id":"read-only","name":"Read only"}]})
}

#[test]
fn the_terminal_stops_before_taking_a_message_when_codex_requires_a_mode_but_offers_none() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &[]);
    assert_eq!(read_framed(&mut connection)["op"], "models");
    writeln!(client.child.stdin.take().unwrap(), "Check the references").unwrap();
    write_framed(
        &mut connection,
        &json!({"reply":"models","instance":"fixture","supported":true,
            "default":"writer","models":[{"id":"writer"}],"requires_mode":true,"modes":[]}),
    );
    let mut byte = [0];
    assert_eq!(connection.read(&mut byte).unwrap(), 0);
    assert_eq!(client.ended(), 1);
    let err = client.err.lock().unwrap();
    assert!(err.contains("Codex offers no access modes in this folder."), "{err}");
}

#[test]
fn the_terminal_holds_a_project_message_until_the_person_has_seen_the_folders_configured_access() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book"]);
    let offer = configured_project(&mut connection);
    client.wait_for_err("Access  Harness settings");
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "Check the references").unwrap();
    let check = read_framed(&mut connection);
    assert_eq!(check["op"], "models");
    assert_eq!(check["cwd"], "/book");
    write_framed(&mut connection, &offer);
    client.wait_for_err("Access  Full access");
    client.wait_for_err("/resend");
    assert!(!client.err.lock().unwrap().contains("--key"));
    writeln!(input, "/resend").unwrap();
    let mut send = read_framed(&mut connection);
    if send["op"] == "models" {
        write_framed(&mut connection, &offer);
        send = read_framed(&mut connection);
    }
    assert_eq!(send["op"], "send");
    assert_eq!(send["text"], "Check the references");
    assert_eq!(send["expected_mode"], "unrestricted");
    write_framed(&mut connection, &json!({"reply":"sent","thread":"t-1","turn":1}));
    write_framed(&mut connection, &json!({"event":"done","thread":"t-1","turn":1}));
    drop(input);
    assert_eq!(client.ended(), 0);
}

#[test]
fn a_terminal_reviews_project_access_changed_in_the_drawer_before_sending_again() {
    let lab = books();
    let mut query = person(&lab);
    let folder = lab.directory.join("home/Notes");
    assert_eq!(
        query(json!({"op":"open-project","path":folder}))["reply"],
        "project-saved"
    );
    let begun = lab.run(&["project", "Notes", "--mode", "ask-first", "the index"], "");
    assert_eq!(begun.status, 0, "{begun:?}");
    let thread = only_thread(&lab);
    let mut client = Running::start(lab.agent(&["project", "Notes"]));
    client.wait_for_out("Read the index");
    client.wait_for_err("Access  Ask first");
    let changed = query(json!({"op":"set-mode","thread":thread,"mode":"full-access"}));
    assert_eq!(changed["reply"], "mode-set", "{changed}");
    client.wait_for_err("Access  Full access");
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "the ending").unwrap();
    client.wait_for_err("/resend");
    assert_eq!(person(&lab)(json!({"op":"list"}))["threads"][0]["turns"], 1);
    writeln!(input, "/resend").unwrap();
    drop(input);
    client.wait_for_out("Read the ending");
    assert_eq!(client.ended(), 0);
    let row = &person(&lab)(json!({"op":"list"}))["threads"][0];
    assert_eq!(row["turns"], 2);
    assert_eq!(row["mode"], "full-access");
}

#[test]
fn a_terminal_retry_of_the_second_project_line_omits_first_message_options() {
    let lab = books();
    let folder = lab.directory.join("home/Notes");
    let saved = person(&lab)(json!({"op":"open-project","path":folder}));
    let id = saved["project"].as_str().unwrap();
    let relay = Lab::empty();
    let (mut client, mut connection) =
        project_connection(&relay, &["project", "Notes", "--copy", "current", "--model", "writer"]);
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "the index").unwrap();
    let mut service = UnixStream::connect(lab.directory.join("runtime/crowbar-lever/person")).unwrap();
    service.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write_framed(&mut service, &json!({"version":1}));
    assert_eq!(read_framed(&mut service)["version"], 1);
    loop {
        let ask = read_framed(&mut connection);
        write_framed(&mut service, &ask);
        let reply = read_framed(&mut service);
        assert_ne!(reply["reply"], "error", "{reply}");
        write_framed(&mut connection, &reply);
        if ask["op"] == "send" {
            assert_eq!(ask["model"], "writer");
            break;
        }
    }
    loop {
        let event = read_framed(&mut service);
        write_framed(&mut connection, &event);
        if event["event"] == "done" {
            break;
        }
    }
    client.wait_for_out("Read the index");
    writeln!(input, "the ending").unwrap();
    let second = read_framed(&mut connection);
    assert_eq!(second["op"], "send");
    assert!(second["model"].is_null() && second["cwd"].is_null());
    let thread = &person(&lab)(json!({"op":"list"}))["threads"][0];
    assert_eq!(
        second["workspace"],
        json!({"type":"existing_copy","id":thread["copy_id"],"path":thread["cwd"]})
    );
    let accepted = person(&lab)(second.clone());
    assert_eq!(accepted["reply"], "sent", "{accepted}");
    drop(connection);
    drop(input);
    assert_ne!(client.ended(), 0);
    let key = second["draft_key"].as_str().unwrap();
    let stderr = client.err.lock().unwrap();
    let hint = stderr
        .lines()
        .find(|s| s.contains(&format!("project {id} --key {key}")))
        .unwrap();
    assert!(
        !hint.contains("same options") && hint.contains("same message"),
        "{hint}"
    );
    let copy = thread["copy_id"].as_str().unwrap();
    assert!(hint.contains(&format!("--use-copy {copy}")), "{hint}");
    let replay = lab.run(&["project", id, "--key", key, "the ending"], "");
    assert_eq!(replay.status, 0, "{replay:?}");
    assert!(replay.err.contains("already accepted"), "{replay:?}");
    wait_for("the second line to finish", || {
        person(&lab)(json!({"op":"list"}))["threads"][0]["state"] == "done"
    });
    let answered = lab.rpc_messages();
    let prompts: Vec<_> = answered
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|request| request["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    let session = prompts[1]["params"]["sessionId"].as_str().unwrap();
    let identity = crowbar_protocol::lever::DirectoryIdentity::at(&folder).unwrap();
    let from = json!({"project":id,"cwd":thread["cwd"],"folder_identity":{folder.to_str().unwrap():identity}});
    let to = json!({"project":id,"cwd":folder,"folder_identity":identity});
    let moved = person(&lab)(json!({"op":"move-to-project","thread":thread["thread"],"turns":2,"from":from,"to":to}));
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    wait_for("the stub to log the moved conversation’s session close", || {
        lab.rpc_messages().strip_prefix(&answered).unwrap().ends_with('\n')
    });
    let before = lab.rpc_messages();
    let close: Value = serde_json::from_str(before.strip_prefix(&answered).unwrap()).unwrap();
    assert_eq!(close["method"], "session/close");
    assert_eq!(close["params"]["sessionId"], session);
    let retry = |key: &str, message: &str| lab.run(&["project", id, "--key", key, "--use-copy", copy, message], "");
    let replay = retry(key, "the ending");
    assert_eq!(replay.status, 0, "{replay:?}");
    assert!(replay.err.contains("already accepted"), "{replay:?}");
    let typo = lab.run(
        &[
            "project",
            id,
            "--key",
            key,
            "--mode",
            "ful-access",
            "--use-copy",
            copy,
            "the ending",
        ],
        "",
    );
    assert_eq!(typo.status, 1, "{typo:?}");
    assert!(
        typo.err.contains("ful-access") && !typo.err.contains("No matching receipt"),
        "{typo:?}"
    );
    let unknown = retry("unknown", "the ending");
    assert_eq!(unknown.status, 1, "{unknown:?}");
    assert!(unknown.err.contains("No matching receipt"), "{unknown:?}");
    let mode = lab.run(
        &[
            "project",
            id,
            "--key",
            "fresh",
            "--mode",
            "full-access",
            "--use-copy",
            copy,
            "the ending",
        ],
        "",
    );
    assert_eq!(mode.status, 1, "{mode:?}");
    assert!(mode.err.contains("No matching receipt"), "{mode:?}");
    assert_eq!(retry(key, "other words").status, 1);
    assert_eq!(lab.run(&["project", id, "--use-copy", copy, "unkeyed"], "").status, 1);
    let row = &person(&lab)(json!({"op":"list"}))["threads"][0];
    assert_eq!(row["turns"], 2);
    assert_ne!(row["queued"], true);
    assert_eq!(row["cwd"], json!(folder));
    assert_eq!(row["mode"], thread["mode"]);
    assert_eq!(lab.rpc_messages(), before);
}

#[test]
fn interrupting_a_terminal_receipt_check_leaves_acceptance_unknown() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(
        &lab,
        &["project", "Book", "--key", "ending", "--use-copy", "c-one", "Read it"],
    );
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    let lookup = read_framed(&mut connection);
    assert_eq!(lookup["draft_key"], "ending");
    assert_eq!(lookup["expected_mode"], "choose-access");
    client.signal(libc::SIGINT);
    wait_for("the receipt check to end", || {
        client.child.try_wait().unwrap().is_some()
    });
    assert_eq!(client.ended(), 130);
    let err = client.err.lock().unwrap();
    assert!(
        err.contains("could not confirm") && !err.contains("message was sent"),
        "{err}"
    );
}

#[test]
fn a_terminal_with_a_stale_project_folder_does_not_offer_to_resend_there() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book"]);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut connection)["op"], "resume");
    write_framed(
        &mut connection,
        &json!({"reply":"resumed","thread":"t-1","mode":"ask-first",
            "turns":[{"turn":1,"message":"Check","answer":"Ready."}]}),
    );
    client.wait_for_out("Ready.");
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "Read it").unwrap();
    let send = read_framed(&mut connection);
    assert_eq!(send["workspace"], json!({"type":"root","folder":"/book"}));
    write_framed(
        &mut connection,
        &json!({"reply":"error","code":"project-error","message":"The folder check timed out."}),
    );
    client.wait_for_err("Use /resend");
    writeln!(input, "/resend").unwrap();
    assert_eq!(read_framed(&mut connection), send);
    write_framed(
        &mut connection,
        &json!({"reply":"error","code":"project-changed","message":"Open the project again."}),
    );
    wait_for("the stale project session to close", || {
        client.child.try_wait().unwrap().is_some()
    });
    assert_eq!(client.ended(), 1);
    let err = client.err.lock().unwrap();
    assert!(err.contains("Open the project again"), "{err}");
    assert_eq!(err.matches("/resend").count(), 1, "{err}");
}

#[test]
fn a_replacement_project_message_can_recover_its_receipt_in_the_prepared_copy() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(
        &lab,
        &[
            "project", "Book", "--copy", "current", "--model", "writer", "--key", "first",
        ],
    );
    let offer = configured_project(&mut connection);
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "Check the references").unwrap();
    let create = read_framed(&mut connection);
    assert_eq!(create["op"], "create-project-copy");
    assert_eq!(create["key"], "first");
    write_framed(
        &mut connection,
        &json!({"reply":"project-copy","copy":{
            "id":"c-one","project":"book","key":"first","start":"current",
            "working":{"path":"/copy","identity":"work"},"source":{"path":"/book","identity":"source"},
            "created_at":1,"files":1,"bytes":1,"exclusions":[]
        }}),
    );
    let check = read_framed(&mut connection);
    assert_eq!(check["op"], "models");
    assert_eq!(check["cwd"], "/copy");
    write_framed(&mut connection, &offer);
    client.wait_for_err("Access  Full access");
    client.wait_for_err("/resend");
    writeln!(input, "Read the index").unwrap();
    assert_eq!(read_framed(&mut connection)["op"], "models");
    write_framed(&mut connection, &offer);
    let send = read_framed(&mut connection);
    assert_eq!(send["op"], "send");
    assert_eq!(send["text"], "Read the index");
    assert_eq!(send["workspace"]["id"], "c-one");
    assert_eq!(send["expected_mode"], "unrestricted");
    assert_eq!(send["model"], "writer");
    let key = send["draft_key"].as_str().unwrap();
    assert_ne!(key, "first");
    drop(connection);
    drop(input);
    assert_ne!(client.ended(), 0);
    let command = format!("project book --key {key} --use-copy c-one");
    let err = client.err.lock().unwrap();
    assert!(err.contains(&command), "{err}");

    let replay = Lab::empty();
    let mut args: Vec<_> = command.split_whitespace().collect();
    args.extend(["--model", "writer", "Read the index"]);
    let (mut client, mut connection) = project_connection(&replay, &args);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,
        "cwd":"/copy","copy_id":"c-one","copy_path":"/copy","copy_source":"/book","mode":"unrestricted"}]),
    );
    let retry = read_framed(&mut connection);
    assert_eq!(retry["op"], "send");
    assert_eq!(retry["thread"], "t-1");
    assert_eq!(
        retry["workspace"],
        json!({"type":"existing_copy","id":"c-one","path":"/copy"})
    );
    for field in ["conversation", "draft_key", "model", "text"] {
        assert_eq!(retry[field], send[field], "{field}");
    }
    write_framed(
        &mut connection,
        &json!({"reply":"draft-resolved","key":key,"thread":"t-1"}),
    );
    assert_eq!(
        read_framed(&mut connection),
        json!({"op":"resume","thread":"t-1","conversation":"book"})
    );
    write_framed(
        &mut connection,
        &json!({"reply":"resumed","thread":"t-1","mode":"unrestricted",
        "turns":[{"turn":1,"message":"Read the index","answer":"Done."}]}),
    );
    assert_eq!(client.ended(), 0);
    assert!(client.err.lock().unwrap().contains("already accepted"));
}

#[test]
fn a_project_receipt_in_a_reopened_copy_uses_the_copy_id_after_replacing_a_refused_line() {
    let lab = books();
    let mut query = person(&lab);
    let folder = lab.directory.join("home/Notes");
    fs::write(folder.join("index"), "Draft").unwrap();
    let saved = query(json!({"op":"open-project","path":folder}));
    let id = saved["project"].as_str().unwrap();
    let args = [
        "project", id, "--key", "first", "--copy", "current", "--model", "writer",
    ];
    let first = lab.run(&args, "the index\n");
    assert_eq!(first.status, 0, "{first:?}");
    let list = query(json!({"op":"list"}));
    let copy = list["threads"][0]["copy_id"].as_str().unwrap();
    let next = lab.run(&args, "different text\nthe appendix\n");
    assert_eq!(next.status, 0, "{next:?}");
    assert!(next.err.contains("/resend"), "{next:?}");
    let hint = next.err.lines().rfind(|line| line.contains("--key ")).unwrap();
    let key = hint.split_once("--key ").unwrap().1.split_whitespace().next().unwrap();
    assert_ne!(key, "first");
    assert!(hint.contains(&format!("--use-copy {copy}")), "{hint}");
    let replay = lab.run(
        &[
            "project",
            id,
            "--key",
            key,
            "--use-copy",
            copy,
            "--model",
            "writer",
            "the appendix",
        ],
        "",
    );
    assert_eq!(replay.status, 0, "{replay:?}");
    assert!(replay.err.contains("already accepted"), "{replay:?}");
    assert_eq!(query(json!({"op":"list"}))["threads"][0]["turns"], 2);
}

#[test]
fn a_project_send_refused_on_a_harness_change_only_suggests_resend_after_access_changed() {
    for (mode, resend) in [("ask-first", false), ("full-access", true), ("choose-access", false)] {
        let lab = Lab::empty();
        let (mut client, mut connection) =
            project_connection(&lab, &["project", "Book", "--harness", "fixture", "--key", "index"]);
        project_list(
            &mut connection,
            json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
        );
        let resume = |connection: &mut UnixStream, mode: &str| {
            assert_eq!(
                read_framed(connection),
                json!({"op":"resume","thread":"t-1","conversation":"book"})
            );
            write_framed(
                connection,
                &json!({"reply":"resumed","thread":"t-1","mode":mode,
                    "turns":[{"turn":1,"message":"Check","answer":"Ready."}]}),
            );
        };
        resume(&mut connection, "ask-first");
        client.wait_for_out("Ready.");
        let mut input = client.child.stdin.take().unwrap();
        writeln!(input, "Read it").unwrap();
        let send = read_framed(&mut connection);
        assert_eq!(send["expected_mode"], "ask-first");
        assert_eq!(send["draft_key"], "index");
        write_framed(
            &mut connection,
            &json!({"reply":"error","code":"invalid-mode","message":"Check access."}),
        );
        resume(&mut connection, mode);
        drop(input);
        assert_eq!(client.ended(), 1);
        let err = client.err.lock().unwrap();
        assert_eq!(err.contains("/resend"), resend, "{mode}: {err}");
        assert_eq!(err.contains("--mode"), !resend, "{mode}: {err}");
        if !resend {
            assert!(err.contains("--key index"), "{err}");
        }
    }
}

#[test]
fn a_project_receipt_survives_a_pending_choice_of_access_without_selecting_a_mode() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book", "--key", "index", "Read it"]);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"choose-access"}]),
    );
    let retry = read_framed(&mut connection);
    assert_eq!(retry["op"], "send");
    assert_eq!(retry["draft_key"], "index");
    assert_eq!(retry["thread"], "t-1");
    assert_eq!(retry["workspace"], json!({"type":"root","folder":"/book"}));
    assert_eq!(retry["expected_mode"], "choose-access");
    assert!(retry["mode"].is_null());
    write_framed(
        &mut connection,
        &json!({"reply":"draft-resolved","key":"index","thread":"t-1"}),
    );
    assert_eq!(
        read_framed(&mut connection),
        json!({"op":"resume","thread":"t-1","conversation":"book"})
    );
    write_framed(
        &mut connection,
        &json!({"reply":"resumed","thread":"t-1","mode":"choose-access",
        "turns":[{"turn":1,"message":"Read it","answer":"Done."}]}),
    );
    assert_eq!(client.ended(), 0);
    assert!(client.err.lock().unwrap().contains("already accepted"));
}

fn changed_start_before_first_send(project_choice: bool) {
    let lab = books();
    let mut query = person(&lab);
    let folder = lab.directory.join("home/Notes");
    let saved = query(json!({"op":"open-project","path":folder}));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let mut client = Running::start(lab.agent(&["project", "Notes", "--key", "index"]));
    client.wait_for_err("Access  Ask first");
    let changed = query(json!({"op":"set-default-mode","mode":"full-access"}));
    assert_ne!(changed["reply"], "error", "{changed}");
    if project_choice {
        assert_eq!(query(json!({"op":"models","cwd":folder}))["reply"], "models");
        let changed = query(
            json!({"op":"set-project-start","project":saved["project"],"expected":{},
            "start":{"model":"writer","mode":"full-access"}}),
        );
        assert_ne!(changed["reply"], "error", "{changed}");
    }
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "the index").unwrap();
    client.wait_for_err("/resend");
    let seen = client.err.lock().unwrap().clone();
    assert!(seen.contains("Access  Full access"), "{seen}");
    assert_eq!(person(&lab)(json!({"op":"list"}))["threads"], json!([]));
    writeln!(input, "/resend").unwrap();
    drop(input);
    assert_eq!(client.ended(), 0, "{}", client.err.lock().unwrap());
    assert!(client.out.lock().unwrap().contains("Read the index"));
    let threads = person(&lab)(json!({"op":"list"}))["threads"].clone();
    assert_eq!(threads.as_array().unwrap().len(), 1);
    assert_eq!(threads[0]["mode"], "full-access");
    assert_eq!(threads[0]["turns"], 1);
    let receipt = lab.run(&["project", "Notes", "--key", "index", "the index"], "");
    assert_eq!(receipt.status, 0, "{receipt:?}");
    assert!(receipt.err.contains("already accepted"), "{receipt:?}");
}

#[test]
fn the_terminal_refreshes_the_first_project_message_after_default_access_changes() {
    changed_start_before_first_send(false);
}

#[test]
fn the_terminal_refreshes_the_first_project_message_after_project_choices_change() {
    changed_start_before_first_send(true);
}

#[test]
fn a_retry_of_an_unanswered_turn_checks_the_copy_shown_when_the_terminal_opened() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book"]);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,
        "cwd":"/copy","mode":"ask-first","copy_id":"c-one","copy_path":"/copy","copy_source":"/book"}]),
    );
    let resume = |connection: &mut UnixStream| {
        assert_eq!(read_framed(connection)["op"], "resume");
        write_framed(
            connection,
            &json!({"reply":"resumed","thread":"t-1","mode":"ask-first",
            "turns":[{"turn":1,"message":"Find it","state":"failed","error":"Unreachable","retry":{}}]}),
        );
    };
    resume(&mut connection);
    client.wait_for_err("Send it again with");
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "/retry").unwrap();
    resume(&mut connection);
    let retry = read_framed(&mut connection);
    assert_eq!(retry["op"], "send");
    assert_eq!(retry["retry"]["turn"], 1);
    assert_eq!(
        retry["workspace"],
        json!({"type":"existing_copy","id":"c-one","path":"/copy"})
    );
    assert!(retry["cwd"].is_null());
    write_framed(
        &mut connection,
        &json!({"reply":"error","code":"project-changed","message":"Check the folder."}),
    );
    wait_for("the stale retry session to close", || {
        client.child.try_wait().unwrap().is_some()
    });
    assert_eq!(client.ended(), 1);
    assert!(client.err.lock().unwrap().contains("Check the folder."));
}

#[test]
fn a_project_retry_reviews_the_saved_access_and_keeps_the_requested_mode_for_new_work() {
    let lab = Lab::with_script(json!({
        "modes":true,"models":[{"id":"writer","name":"Writer"}],"default_model":"writer",
        "turns":[{"steps":[],"error":{"code":-32603,"message":"It broke"}},
            {"steps":[{"kind":"text","text":"Retried."}]},{"steps":[{"kind":"text","text":"New work."}]}]
    }));
    let folder = lab.directory.join("home/Book");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(
        person(&lab)(json!({"op":"open-project","path":folder}))["reply"],
        "project-saved"
    );
    let failed = lab.run(&["project", "Book", "--mode", "ask-first", "Find it"], "");
    assert_eq!(failed.status, 1, "{failed:?}");
    let thread = only_thread(&lab);
    let mut client = Running::start(lab.agent(&["project", "Book", "--mode", "full-access"]));
    client.wait_for_err("Access  Full access");
    client.wait_for_err("Send it again with");
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "/retry").unwrap();
    client.wait_for_err("Check access and use /retry");
    let seen = client.err.lock().unwrap().clone();
    assert!(seen.contains("Access  Ask first"), "{seen}");
    assert_eq!(person(&lab)(json!({"op":"list"}))["threads"][0]["turns"], 1);
    writeln!(input, "/retry").unwrap();
    client.wait_for_out("Retried.");
    writeln!(input, "Check it").unwrap();
    drop(input);
    assert_eq!(client.ended(), 0, "{}", client.err.lock().unwrap());
    assert!(client.out.lock().unwrap().contains("New work."));
    let resumed = person(&lab)(json!({"op":"resume","thread":thread}));
    let turns = resumed["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 3, "{resumed}");
    assert_eq!(turns[1]["message"], "Find it");
    assert_eq!(turns[1]["mode"], "ask-first");
    assert_eq!(turns[2]["message"], "Check it");
    assert_eq!(turns[2]["mode"], "full-access");
}

#[test]
fn project_status_and_goal_changes_never_prompt_or_start_a_harness() {
    let lab = books();
    let mut query = person(&lab);
    let [first, second, notes] = ["one/Book", "two/Book", "Notes"].map(|folder| {
        let path = lab.directory.join("home").join(folder);
        query(json!({"op":"open-project","path":path}))["project"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let ambiguous = lab.run(&["project", "Book", "--status"], "");
    assert_eq!(ambiguous.status, 1);
    assert!(ambiguous.err.contains(&first) && ambiguous.err.contains(&second));
    let empty = lab.run(&["project", "Notes", "--status"], "Do not send this\n");
    assert_eq!(empty.status, 0, "{empty:?}");
    assert!(empty.out.contains("No project conversation") && empty.out.contains(&notes));
    assert!(query(json!({"op":"list"}))["threads"].as_array().unwrap().is_empty());
    assert!(lab.rpc_messages().is_empty());
    let message = "Check references and compare endings";
    let reply = lab.run(&["project", "Notes", message], "");
    assert_eq!(reply.status, 0, "{reply:?}");
    let thread = only_thread(&lab);
    let before = lab.rpc_messages();
    let key = "00000000000000000000000000000001";
    let add = [
        "project",
        &notes,
        "--add-goal",
        "Check references",
        "--from",
        &thread,
        "1",
        "--key",
        key,
    ];
    let saved = lab.run(&add, "");
    assert_eq!(saved.status, 0, "{saved:?}");
    assert!(saved.err.contains(key));
    let retry = lab.run(&add, "");
    assert_eq!(retry.status, 0, "{retry:?}");
    assert_eq!(retry.out, saved.out);
    assert!(retry.err.contains("Already saved"));
    let next = lab.run(
        &[
            "project",
            "Notes",
            "--add-goal",
            "Compare endings",
            "--from",
            &thread,
            "1",
            "--done-when",
            "Two versions",
            "--stop-when",
            "Before publishing",
        ],
        "",
    );
    assert_eq!(next.status, 0, "{next:?}");
    assert!(next.err.contains("--key "));
    let read = json!({"op":"project-goals","project":notes,"thread":thread,"version":1});
    let page = query(read.clone());
    let goals = page["goals"].as_array().unwrap();
    assert_eq!(goals.len(), 2);
    let id = goals[1]["goal"].as_str().unwrap();
    let edit = [
        "project",
        "Notes",
        "--edit-goal",
        id,
        "--expect",
        "1",
        "Keep the second ending",
        "--done-when",
        "",
    ];
    let corrected = lab.run(&edit, "");
    assert_eq!(corrected.status, 0, "{corrected:?}");
    assert_eq!(lab.run(&edit, "").status, 1);
    assert_eq!(
        lab.run(&["project", &first, "--finish-goal", id, "--expect", "2"], "")
            .status,
        1
    );
    assert_eq!(
        lab.run(
            &["project", "Notes", "--add-goal", "Another", "--from", "t-another", "1"],
            ""
        )
        .status,
        1
    );
    let status = lab.run(&["project", "Notes", "--status"], "");
    assert_eq!(status.status, 0, "{status:?}");
    for expected in [
        "Project delegates · 0 running · 0 waiting",
        "Default in Lever Settings · Estimated cost unknown",
        "Latest turn you started  Turn 1",
        message,
        "Check references",
        "Keep the second ending",
        "Stop when  Before publishing",
        "Revision 2",
        "You in the terminal",
        &format!("crowbar-thread://{thread}#turn-1"),
        id,
    ] {
        assert!(status.out.contains(expected), "missing {expected} in {status:?}");
    }
    assert!(!status.out.contains("Two versions") && !status.out.contains("Compare endings"));
    let history = lab.run(&["project", "Notes", "--goal-history", id], "");
    assert_eq!(history.status, 0, "{history:?}");
    assert!(!history.out.contains("Project delegates"));
    assert!(history.out.contains("Two versions"));
    assert!(history.out.find("Compare endings").unwrap() < history.out.find("Keep the second ending").unwrap());
    let finish = lab.run(&["project", "Notes", "--finish-goal", id, "--expect", "2"], "");
    assert_eq!(finish.status, 0, "{finish:?}");
    assert!(finish.out.contains("Finished") && finish.out.contains("Revision 3"));
    let reopen = lab.run(&["project", "Notes", "--reopen-goal", id, "--expect", "3"], "");
    assert_eq!(reopen.status, 0, "{reopen:?}");
    assert!(reopen.out.contains("Open") && reopen.out.contains("Revision 4"));
    let current = query(read);
    assert_eq!(current["goals"][0], goals[0]);
    assert_eq!(current["goals"][1]["revision"], 4);
    assert_eq!(query(json!({"op":"list"}))["threads"][0]["turns"], 1);
    assert_eq!(lab.rpc_messages(), before);
}

fn two_goals_with_one_working() -> (Lab, Value, Value, Running) {
    let mut lab = Lab::empty();
    let path = lab.directory.join("home/Notes");
    fs::create_dir_all(&path).unwrap();
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"writer",
            "modes":true,
            "turns":[
                {"steps":[{"kind":"text","text":"Ready."}]},
                {"steps":[{"kind":"text","text":"Reading the references"}],"stall":true},
                {"steps":[{"kind":"text","text":"New message only."}]}
            ]
        })),
    );
    let mut query = person(&lab);
    let project = query(json!({"op":"open-project","path":path}))["project"].clone();
    let source = lab.run(&["project", "Notes", "Read the references and the ending"], "");
    assert_eq!(source.status, 0, "{source:?}");
    let thread = only_thread(&lab);
    let read = json!({"op":"project-goals","project":project,"thread":thread,"version":1});
    for text in ["Read the references", "Read the ending"] {
        let saved = lab.run(&["project", "Notes", "--add-goal", text, "--from", &thread, "1"], "");
        assert_eq!(saved.status, 0, "{saved:?}");
    }
    let initial = query(read.clone());
    let goal = initial["goals"][0]["goal"].as_str().unwrap();
    let active = Running::start(lab.agent(&[
        "project",
        "Notes",
        "--for-goal",
        goal,
        "--expect",
        "1",
        "--key",
        "check-index",
        "Read the index",
    ]));
    active.wait_for_out("Reading the references");
    active.wait_for_err("Stop covers this whole turn");
    drop(query);
    (lab, read, initial, active)
}

#[test]
fn goal_review_ctrl_c_discloses_that_it_also_drops_another_goals_queue() {
    let (lab, read, initial, mut active) = two_goals_with_one_working();
    let goal = initial["goals"][0]["goal"].as_str().unwrap();
    let project = read["project"].as_str().unwrap();
    let next = json!({"op":"send","thread":read["thread"],"conversation":project,
        "workspace":{"type":"root","folder":lab.directory.join("home/Notes")},
        "draft_key":"ending","text":"Read the ending","expected_mode":"ask-first",
        "goal":{"goal":initial["goals"][1]["goal"],"expected_revision":1}});
    let queued = person(&lab)(next);
    assert_eq!(queued["reply"], "queued", "{queued}");
    let before = person(&lab)(read.clone());
    assert_eq!(before["goals"][1]["scope"]["queued"], 1, "{before}");
    let warning = active.err.lock().unwrap().clone();
    active.signal(libc::SIGINT);
    assert_eq!(active.ended(), 130);
    let mut after = person(&lab)(read.clone());
    let routes = after["goals"][0].as_object_mut().unwrap().remove("routes").unwrap();
    assert_eq!(routes.as_array().unwrap().len(), 1);
    assert_eq!(routes[0]["destination"], json!({"thread":read["thread"],"turn":2}));
    assert_eq!(routes[0]["sent"], true);
    assert_eq!(after["goals"], initial["goals"], "{after}");
    for part in ["Ctrl-C", "thread", "queued messages", "waits", "goal stays open"] {
        assert!(warning.contains(part), "{part}: {warning}");
    }
    assert!(
        warning.contains(&format!("project {project} --stop-goal {goal} --expect 1")),
        "{warning}"
    );
}

#[test]
fn goal_review_terminal_distinguishes_work_outside_a_goals_stop_scope() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut connection)["op"], "project-goals");
    write_framed(
        &mut connection,
        &json!({
            "reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":false,"session_jobs":true,"unmatched_helpers":2,
            "goals":[{"goal":"g-one","revision":1,"turn":1,"source":"Read","text":"Read the index",
                "state":"open","actor":"terminal","change":"add","changed":1}]
        }),
    );
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    assert!(out.contains("No work attached"), "{out}");
    assert!(out.contains("Scheduled jobs continue. Stop thread ends them."), "{out}");
    assert!(
        out.contains("2 helpers have no confirmed goal. Stop thread includes them."),
        "{out}"
    );
}

#[test]
fn stop_goal_names_the_live_turn_and_resume_only_accepts_new_work() {
    let (lab, read, initial, mut active) = two_goals_with_one_working();
    let mut query = person(&lab);
    let goal = initial["goals"][0]["goal"].as_str().unwrap();
    let status = lab.run(&["project", "Notes", "--status"], "");
    assert_eq!(status.status, 0, "{status:?}");
    assert!(status.out.contains("Stop scope  Turn 2"), "{status:?}");
    assert!(status.out.contains("No work attached") && status.out.contains("may already have taken effect"));
    let wrong = lab.run(&["project", "Notes", "--stop-goal", goal, "--expect", "2"], "");
    assert_eq!(wrong.status, 1);
    assert!(active.child.try_wait().unwrap().is_none());
    let stop = [
        "project",
        "Notes",
        "--stop-goal",
        goal,
        "--expect",
        "1",
        "--key",
        "000000000000000000000000000000ab",
    ];
    let stopped = lab.run(&stop, "");
    assert_eq!(stopped.status, 0, "{stopped:?}");
    assert!(stopped.out.contains("Stopped") && stopped.out.contains("Revision 2"));
    active.wait_for_err("Stopped.");
    assert_eq!(active.ended(), 130);
    let before = lab.rpc_messages();
    let replay = lab.run(&stop, "");
    assert!(replay.err.contains("Already saved"));
    let saved = query(read.clone());
    assert_eq!(saved["goals"][1], initial["goals"][1]);
    assert_eq!(saved["goals"][0]["state"], "stopped");
    let old = ["project", "Notes", "--for-goal", goal, "--expect", "1", "Start again"];
    assert_eq!(lab.run(&old, "").status, 1);
    let resumed = lab.run(&["project", "Notes", "--resume-goal", goal, "--expect", "2"], "");
    assert_eq!(resumed.status, 0, "{resumed:?}");
    assert!(resumed.out.contains("Nothing restarted") && resumed.out.contains("Revision 3"));
    assert_eq!(lab.run(&old, "").status, 1);
    assert_eq!(lab.rpc_messages(), before);
    let fresh = lab.run(
        &[
            "project",
            "Notes",
            "--for-goal",
            goal,
            "--expect",
            "3",
            "Check the last page",
        ],
        "",
    );
    assert_eq!(fresh.status, 0, "{fresh:?}");
    assert_eq!(fresh.out, "New message only.\n");
    assert_eq!(query(read)["goals"][0]["state"], "open");
    assert_eq!(query(json!({"op":"list"}))["threads"][0]["turns"], 3);
}

#[test]
fn the_terminal_lists_resumes_and_confirms_independence_for_a_side_in_a_managed_copy() {
    let lab = books();
    let mut query = person(&lab);
    let source = lab.directory.join("home/Notes");
    let project = query(json!({"op":"open-project","path":source}))["project"].clone();
    let launched = lab.run(
        &[
            "launch",
            "Notes",
            "--copy",
            "current",
            "--effort",
            "high",
            "Read the notes",
        ],
        "",
    );
    assert_eq!(launched.status, 0, "{launched:?}");
    wait_for("the parent to finish", || {
        !lab.run(&["--list"], "").out.contains("(working)")
    });
    let parent = only_thread(&lab);
    let record = query(json!({"op":"resume","thread":parent}));
    let path = record["cwd"].as_str().unwrap();
    assert_ne!(path, source.to_str().unwrap());
    let mut drawer = UnixStream::connect(lab.directory.join("surface")).unwrap();
    write_framed(&mut drawer, &json!({"version":1}));
    assert_eq!(read_framed(&mut drawer)["version"], 1);
    write_framed(
        &mut drawer,
        &json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"Check a date",
        "source":{"thread":parent,"instance":record["instance"],"cwd":path,"model":record["model"],
        "effort":record["effort"],"project":project}}),
    );
    let sent = read_framed(&mut drawer);
    assert_eq!(sent["reply"], "sent", "{sent} {record}");
    let side = sent["thread"].as_str().unwrap();
    wait_for("Side to finish", || !lab.run(&["--list"], "").out.contains("(working)"));
    let listed = lab.run(&["--list"], "");
    assert!(
        listed.out.contains(&format!("Side of {parent} · turn 1 · shared copy")),
        "{listed:?}"
    );
    let resumed = lab.run(&["--resume", side], "");
    assert_eq!(resumed.status, 0, "{resumed:?}");
    assert!(resumed.err.contains(&format!("Shared copy  {path}")), "{resumed:?}");
    let no = lab.run(&["promote", side], "no\n");
    assert_ne!(no.status, 0);
    assert!(no.err.contains("same copy") && no.err.contains(path), "{no:?}");
    assert!(
        no.err.contains("asks first and only reads until you pick another mode"),
        "{no:?}"
    );
    assert!(lab.run(&["--list"], "").out.contains("Side of"));
    let yes = lab.run(&["promote", side], "yes\n");
    assert_eq!(yes.status, 0, "{yes:?}");
    assert!(yes.out.contains("is independent"), "{yes:?}");
    let after = person(&lab)(json!({"op":"resume","thread":side}));
    assert_eq!(after["copy_id"], record["copy_id"]);
    assert_eq!(after["cwd"], path);
    assert_eq!(after["side"]["independent"], true);
    assert_eq!(after["turns"][0]["state"], "done");
    let independent = lab.run(&["--resume", side], "");
    assert_eq!(independent.status, 0, "{independent:?}");
    assert!(
        independent.err.contains(&format!("Managed copy  {path}")),
        "{independent:?}"
    );
    assert_eq!(
        lab.run(&["--list"], "")
            .out
            .matches("Independent · started in Side")
            .count(),
        1
    );
}
