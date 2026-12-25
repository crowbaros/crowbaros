use super::TempHome;
use crowbar_actions::{ActionId, ErrorKind, describe::descriptor_for};
use serde_json::{Value, json};
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

const AS_ROOT: [(ActionId, bool); 3] = [
    (ActionId::SystemCopyApply, true),
    (ActionId::SystemCopyUndo, true),
    (ActionId::SystemCopyApplied, false),
];

const ACTIONS: [(ActionId, bool); 5] = [
    (ActionId::SystemCopyCreate, true),
    (ActionId::SystemCopyList, false),
    (ActionId::SystemCopyRun, true),
    (ActionId::SystemCopyChanges, false),
    (ActionId::SystemCopyDiscard, true),
];

fn code(kind: ErrorKind) -> Option<i32> {
    Some(i32::from(kind.exit_code()))
}

#[test]
fn a_system_copy_action_is_no_act_as_root_on_the_machine() {
    for (id, mutates) in ACTIONS {
        let action = descriptor_for(id);
        assert_eq!((action.mutates, action.needs_root), (mutates, false), "{id:?}");
    }
    for (id, mutates) in AS_ROOT {
        let action = descriptor_for(id);
        assert_eq!((action.mutates, action.needs_root), (mutates, true), "{id:?}");
    }
    let run = descriptor_for(ActionId::SystemCopyRun).summary;
    for part in ["inside a system copy", "no network", "cannot change the real system"] {
        assert!(run.contains(part), "{run}");
    }
}

#[test]
fn system_copy_actions_read_their_words_and_refuse_others() {
    let home = TempHome::new("system-copy-words");
    for (id, _) in ACTIONS.into_iter().chain(AS_ROOT) {
        let help = home.run(&["system-copy", id.act(), "--help"], None);
        let help = String::from_utf8(help.stdout).unwrap();
        assert!(help.contains(&descriptor_for(id).description), "{help}");
    }
    let listed = home.run(&["system-copy", "list", "--json"], None);
    assert!(listed.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&listed.stdout).unwrap(),
        json!({"copies": []})
    );
    let shown = home.run(&["system-copy", "list"], None);
    assert_eq!(
        String::from_utf8(shown.stdout).unwrap(),
        "There are no system copies.\n"
    );

    let id = "c-00000000";
    let absent: [&[&str]; 7] = [
        &["apply", id, "--digest", "d", "--", "/etc/motd"],
        &["apply", id, "--digest", "d", "--prepare", "--", "/etc/motd"],
        &["run", id, "--", "true"],
        &[
            "run",
            id,
            "--cwd",
            "/etc",
            "--timeout-seconds=5",
            "--",
            "sh",
            "--json",
            "--",
        ],
        &["changes", id],
        &["changes", id, "--from", "3"],
        &["discard", id],
    ];
    for words in absent {
        let ended = home.run(&[&["system-copy"], words].concat(), None);
        let said = String::from_utf8(ended.stderr).unwrap();
        assert_eq!(ended.status.code(), code(ErrorKind::InvalidInput), "{words:?}");
        assert!(
            said.contains("There is no system copy c-00000000."),
            "{words:?}: {said}"
        );
    }
    let wrong: [&[&str]; 16] = [
        &["apply", id, "--digest", "d", "/etc/motd"],
        &["apply", id, "--", "/etc/motd"],
        &["apply", id, "--digest", "d", "--"],
        &["undo"],
        &["undo", "a-00000000", "a-00000001"],
        &["applied", "all"],
        &["list", "--prepare"],
        &["create", "extra"],
        &["run", id, "true"],
        &["run", id, "--"],
        &["run", "--", "true"],
        &["run", id, "--timeout-seconds", "0", "--", "true"],
        &["run", id, "--network", "--", "true"],
        &["changes", id, "--from", "-1"],
        &["discard"],
        &["discard", "../../outside"],
    ];
    for words in wrong {
        let ended = home.run(&[&["system-copy"], words].concat(), None);
        let said = String::from_utf8(ended.stderr).unwrap();
        assert_eq!(ended.status.code(), code(ErrorKind::InvalidInput), "{words:?}");
        assert!(!said.contains("There is no system copy"), "{words:?}: {said}");
    }
    assert!(!home.root.join(".local/state/crowbaros/system-copies").exists());
}

#[test]
fn copies_are_kept_in_the_state_folder_and_a_thread_sees_only_its_own() {
    let home = TempHome::new("system-copy-list");
    let state = home.root.join("state");
    let store = state.join("crowbaros/system-copies");
    let record = |id: &str, thread: Option<&str>| {
        fs::create_dir_all(store.join(id)).unwrap();
        let record = json!({"version": 1, "created": 0, "thread": thread});
        fs::write(store.join(id).join("record.json"), record.to_string()).unwrap();
    };
    record("c-11111111", None);
    record("c-22222222", Some("t-0123456789ab"));
    fs::create_dir(store.join("c-33333333.new")).unwrap();
    fs::set_permissions(&store, Permissions::from_mode(0o700)).unwrap();
    let list = |thread: &str| {
        let env = [
            ("XDG_STATE_HOME", state.to_str().unwrap()),
            ("CROWBAR_THREAD_ID", thread),
        ];
        let ended = home.run_with_env(&["system-copy", "list", "--json"], None, &env);
        assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stderr));
        serde_json::from_slice::<Value>(&ended.stdout).unwrap()
    };
    let copy = |id: &str| json!({"id": id, "created": "1970-01-01T00:00:00Z", "in_use": false});
    let mut threads = copy("c-22222222");
    threads["thread"] = json!("t-0123456789ab");
    assert_eq!(
        list(""),
        json!({"copies": [copy("c-11111111"), threads.clone()], "unfinished": ["c-33333333"]})
    );
    assert_eq!(list("t-0123456789ab"), json!({"copies": [threads]}));
    assert_eq!(list("t-other"), json!({"copies": []}));
}

#[test]
fn a_root_helper_that_goes_away_during_an_act_leaves_word_of_where_to_look() {
    use crowbar_ipc::frames::FramedStream;
    use crowbar_ipc::root_helper::{MAX_REQUEST_FRAME, RootRequest};
    let home = TempHome::new("system-copy-lost");
    let socket = home.root.join("root.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let helper = std::thread::spawn(move || {
        let deadline = || std::time::Instant::now() + std::time::Duration::from_secs(20);
        let (stream, _) = listener.accept().unwrap();
        let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
        framed.read_frame_bytes_before(deadline()).unwrap();
        framed.write_version_before(1, deadline()).unwrap();
        framed.read_frame_before::<RootRequest>(deadline()).unwrap();
    });
    let env = [("CROWBAR_ROOT_HELPER_SOCKET", socket.to_str().unwrap())];
    let undo = || {
        let ended = home.run_with_env(&["system-copy", "undo", "a-0123abcz"], None, &env);
        (ended.status.code(), String::from_utf8(ended.stderr).unwrap())
    };
    let (code, lost) = undo();
    helper.join().unwrap();
    assert_eq!(code, Some(4), "{lost}");
    assert!(lost.contains("crowbar system-copy applied"), "{lost}");
    fs::remove_file(&socket).unwrap();
    let (code, never_sent) = undo();
    assert_eq!(code, Some(4), "{never_sent}");
    assert!(!never_sent.contains("system-copy applied"), "{never_sent}");
}

#[test]
fn the_root_helper_is_sent_both_sides_of_the_chosen_files_and_answers_in_words() {
    let home = TempHome::new("system-copy-apply");
    let socket = home.root.join("root.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let helper = std::thread::spawn(move || {
        use crowbar_ipc::frames::FramedStream;
        use crowbar_ipc::root_helper::{MAX_REQUEST_FRAME, RootReply, RootRequest};
        let deadline = || std::time::Instant::now() + std::time::Duration::from_secs(20);
        let answers = [
            json!({"record": "a-0123abcz", "changed": ["/etc/motd"], "left": ["/etc/issue"]}),
            json!({"records": [{
                "record": "a-0123abcz", "created": 0, "state": "partial",
                "files": [{"path": "/etc/motd", "state": "applied"}, {"path": "/etc/issue", "state": "not_applied"}]
            }]}),
        ];
        answers.map(|result| {
            let (stream, _) = listener.accept().unwrap();
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            framed.read_frame_bytes_before(deadline()).unwrap();
            framed.write_version_before(1, deadline()).unwrap();
            let request: RootRequest = framed.read_frame_before(deadline()).unwrap();
            framed
                .write_frame_before(&RootReply::Ok { result }, deadline())
                .unwrap();
            request
        })
    });
    let env = [("CROWBAR_ROOT_HELPER_SOCKET", socket.to_str().unwrap())];
    let said = |words: &[&str]| {
        let ended = home.run_with_env(words, None, &env);
        assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stderr));
        String::from_utf8(ended.stdout).unwrap()
    };
    let undone = said(&["system-copy", "undo", "a-0123abcz"]);
    assert_eq!(
        undone,
        "Back as they were:\n  /etc/motd\nLeft alone, since something else changed them:\n  /etc/issue\n\
         Take this back with: crowbar system-copy undo a-0123abcz\n"
    );
    let listed = said(&["system-copy", "applied"]);
    assert_eq!(
        listed,
        "a-0123abcz  1970-01-01T00:00:00Z  yours  applied in part\n  applied       /etc/motd\n  not applied   /etc/issue\n"
    );
    let sent = helper
        .join()
        .unwrap()
        .map(|request| serde_json::to_value(request).unwrap());
    assert_eq!(sent[0]["act"]["args"], json!({"record": "a-0123abcz"}));
    assert_eq!(sent[1]["act"]["act"], "applied");
}
