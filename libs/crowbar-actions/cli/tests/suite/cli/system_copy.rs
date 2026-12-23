use super::TempHome;
use crowbar_actions::{ActionId, ErrorKind, describe::descriptor_for};
use serde_json::{Value, json};
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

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
    let run = descriptor_for(ActionId::SystemCopyRun).summary;
    for part in ["inside a system copy", "no network", "cannot change the real system"] {
        assert!(run.contains(part), "{run}");
    }
}

#[test]
fn system_copy_actions_read_their_words_and_refuse_others() {
    let home = TempHome::new("system-copy-words");
    for (id, _) in ACTIONS {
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
    let absent: [&[&str]; 5] = [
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
    let wrong: [&[&str]; 9] = [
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
