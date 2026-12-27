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
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"writer",
            "modes":true,
            "turns":[{"steps":[{"kind":"text","text":"Read "},{"kind":"text","text":"{prompt}"}]}]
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
    let read = lab.run(&["project", &two], "");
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
