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
    let socket = lab.directory.join("runtime/crowbar-lever");
    fs::create_dir(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket.join("person")).unwrap();
    let client = Running::start(lab.agent(args));
    let (mut connection, _) = listener.accept().unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(read_framed(&mut connection), json!({"version":1}));
    write_framed(&mut connection, &json!({"version":1}));
    (client, connection)
}

#[test]
fn the_terminal_holds_a_project_message_until_the_person_has_seen_the_folders_configured_access() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book"]);
    for (op, reply) in [
        (
            "projects",
            json!({"reply":"projects","projects":[{"id":"book","name":"Book","primary":"/book"}]}),
        ),
        ("list", json!({"reply":"list","threads":[]})),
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
        assert_eq!(read_framed(&mut connection)["op"], op);
        write_framed(&mut connection, &reply);
    }
    client.wait_for_err("Access  Harness settings");
    let mut input = client.child.stdin.take().unwrap();
    writeln!(input, "Check the references").unwrap();
    let offer = json!({"reply":"models","instance":"fixture","supported":true,
        "default":"writer","models":[{"id":"writer","name":"Writer"}],
        "modes":[{"id":"unrestricted","name":"Full access"},{"id":"read-only","name":"Read only"}]});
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
    assert!(second["model"].is_null() && second["workspace"].is_null());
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
    let replay = lab.run(&["project", id, "--key", key, "the ending"], "");
    assert_eq!(replay.status, 0, "{replay:?}");
    assert!(replay.err.contains("already accepted"), "{replay:?}");
    assert_eq!(person(&lab)(json!({"op":"list"}))["threads"][0]["turns"], 2);
}
