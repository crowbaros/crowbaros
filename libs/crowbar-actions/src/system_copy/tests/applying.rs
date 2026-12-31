use super::super::*;
use super::fixture::{Fixture, fingerprint, put, set_mode};
use crate::error::ErrorKind;
use crowbar_ipc::root_helper::{MAX_APPLIED_FILES, RootAct, SystemCopyEdit};
use serde_json::json;

fn to_apply(fixture: &Fixture, id: &str, paths: &[&str], digest: &str) -> Result<RootAct, ActionError> {
    let args = SystemCopyApplyArgs {
        id: id.into(),
        paths: paths.iter().map(ToString::to_string).collect(),
        digest: digest.into(),
    };
    fixture.copies.to_apply(&args, &|| false)
}

#[test]
fn an_act_holds_the_chosen_files_whole_as_the_changes_gave_them() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    put(&root, "etc/motd", "hello\n");
    put(&root, "etc/issue", "new\n");
    set_mode(root.join("etc/conf.d/limits"), 0o755);
    let real = fingerprint(fixture.system());
    let found = fixture.changes(&id);
    let act = to_apply(&fixture, &id, &["/etc/motd", "/etc/issue"], &found.digest).unwrap();
    let edit = |path: &str| {
        let change = found.changes.iter().find(|change| change.path == path).unwrap();
        SystemCopyEdit {
            path: path.into(),
            before: change.before.clone(),
            after: change.after.clone(),
        }
    };
    let edits = [edit("/etc/motd"), edit("/etc/issue")];
    assert_eq!(edits[0].before.as_ref().unwrap().text, "welcome\n");
    assert_eq!(edits[1].before, None);
    assert_eq!(act, RootAct::system_copy_apply(&edits));
    assert_eq!(fingerprint(fixture.system()), real);
}

#[test]
fn what_changed_since_or_cannot_be_applied_is_a_conflict_with_nothing_to_ask() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    put(&root, "etc/motd", "hello\n");
    put(&root, "etc/passwd", "me::0:0::/:/bin/sh\n");
    set_mode(&root, 0o700);
    let digest = fixture.changes(&id).digest;
    for path in ["/", "/etc/passwd", "/etc/hosts", "/etc/missing", "etc/motd"] {
        let refused = to_apply(&fixture, &id, &["/etc/motd", path], &digest).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Conflict, "{path}");
        let named = format!("{path} cannot be applied.");
        assert!(refused.message.starts_with(&named), "{}", refused.message);
    }
    for paths in [
        &[][..],
        &["/etc/motd", "/etc/motd"],
        &["/etc/motd"; MAX_APPLIED_FILES + 1],
    ] {
        let refused = to_apply(&fixture, &id, paths, &digest).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput);
    }
    assert!(to_apply(&fixture, &id, &["/etc/motd"], &digest).is_ok());
    put(&root, "etc/issue", "another\n");
    let refused = to_apply(&fixture, &id, &["/etc/motd"], &digest).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict);
}

#[test]
fn more_text_than_a_request_holds_is_refused_and_not_cut() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let names = ["a", "b", "c", "d"].map(|name| format!("/etc/{name}"));
    for name in &names {
        put(&fixture.root_of(&id), &name[1..], "a".repeat(32 << 10));
    }
    let digest = fixture.changes(&id).digest;
    let paths: Vec<_> = names.iter().map(String::as_str).collect();
    let refused = to_apply(&fixture, &id, &paths, &digest).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::InvalidInput);
    assert!(refused.message.contains("Choose fewer"), "{}", refused.message);
    assert!(to_apply(&fixture, &id, &paths[..3], &digest).is_ok());
}

#[test]
fn an_answer_the_root_helper_never_gives_is_not_taken_for_one() {
    let read = |answer| serde_json::from_value::<AppliedChanges>(answer);
    assert!(read(json!({"record": "a-0123abcz", "changed": ["/etc/motd"]})).is_ok());
    assert!(read(json!({"ok": true})).is_err());
}

#[test]
fn the_persons_direct_apply_of_a_retained_delegated_copy_still_requires_a_personal_yes() {
    let fixture = Fixture::new();
    let owner = fixture.thread("child");
    let id = owner
        .create_for(SystemCopyCreateArgs { delegated: true }, &|| false)
        .unwrap()
        .id;
    assert!(fixture.copies.list().unwrap().copies[0].delegated);
    put(&fixture.root_of(&id), "etc/motd", "hello\n");
    let digest = fixture.changes(&id).digest;
    let act = to_apply(&fixture, &id, &["/etc/motd"], &digest).unwrap();
    let crowbar_ipc::root_helper::RootAct::Action { args, .. } = act else {
        panic!()
    };
    assert_eq!(args["delegated_copy"], id, "{args}");
}

#[test]
fn a_retained_delegated_copy_requires_the_same_owner_and_files_after_approval_and_a_matching_record() {
    use crowbar_ipc::frames::{FramedStream, states_version};
    use crowbar_ipc::root_helper::{MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootRequest, SelectionCheck};
    use std::os::unix::net::UnixListener;

    for case in [
        "approved",
        "changed",
        "owner",
        "early",
        "wrong-record",
        "invalid-id",
        "lost",
    ] {
        let fixture = Fixture::new();
        let owner = fixture.thread("child");
        let id = owner
            .create_for(SystemCopyCreateArgs { delegated: true }, &|| false)
            .unwrap()
            .id;
        let root = fixture.root_of(&id);
        put(&root, "etc/motd", "hello\n");
        let before = fingerprint(fixture.system());
        let args = SystemCopyApplyArgs {
            digest: fixture.changes(&id).digest,
            id: id.clone(),
            paths: vec!["/etc/motd".into()],
        };
        let socket = fixture.dir.path().join("helper.sock");
        let denied = owner.apply(&socket, &args, &|| false, |_, _| {}).unwrap_err();
        assert_eq!(denied.kind, ErrorKind::PermissionDenied);
        let listener = UnixListener::bind(&socket).unwrap();
        let source = fixture.copies.store.join(&id).join(RECORD);
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut io = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let deadline = Instant::now() + Duration::from_secs(20);
            let hello = io.read_frame_bytes_before(deadline).unwrap();
            assert!(states_version(&hello, PROTOCOL_VERSION));
            io.write_frame_before(&json!({"version":PROTOCOL_VERSION}), deadline)
                .unwrap();
            let request: RootRequest = io.read_frame_before(deadline).unwrap();
            assert_eq!(request.delegated_copy(), Some(id.as_str()));
            assert_eq!(request.thread_id(), None);
            let record = if case == "invalid-id" { "invalid" } else { "a-1a2b3c4d" };
            let reply = json!({"reply":"ok","result":{"record":if case == "wrong-record" {"a-01234567"} else {record},
                "changed":["/etc/motd"]}});
            if case == "early" {
                io.write_frame_before(&reply, deadline).unwrap();
                return;
            }
            if case == "changed" {
                put(&root, "etc/motd", "another\n");
            }
            if case == "owner" {
                let mut original: Record = serde_json::from_slice(&std::fs::read(&source).unwrap()).unwrap();
                assert_eq!(original.thread.as_deref(), Some("child"));
                original.thread = Some("other".into());
                std::fs::write(&source, serde_json::to_vec(&original).unwrap()).unwrap();
            }
            io.write_frame_before(&json!({"reply":"check_selection","record":record}), deadline)
                .unwrap();
            let answer: SelectionCheck = io.read_frame_before(deadline).unwrap();
            assert_eq!(answer.current, !matches!(case, "changed" | "owner" | "invalid-id"));
            if answer.current {
                io.write_frame_before(&json!({"reply":"running"}), deadline).unwrap();
                if case != "lost" {
                    io.write_frame_before(&reply, deadline).unwrap();
                }
            }
        });
        let result = fixture.copies.apply(&socket, &args, &|| false, |_, _| {});
        server.join().unwrap();
        match case {
            "approved" => assert_eq!(result.unwrap().changed, ["/etc/motd"]),
            "changed" | "owner" | "invalid-id" => assert_eq!(result.unwrap_err().kind, ErrorKind::Conflict),
            "early" => assert_eq!(result.unwrap_err().kind, ErrorKind::CorruptState),
            _ => assert!(
                result
                    .unwrap_err()
                    .message
                    .contains(crowbar_ipc::root_helper::APPLIED_ANSWER_LOST)
            ),
        }
        assert_eq!(fingerprint(fixture.system()), before);
    }
}

#[test]
fn a_damaged_record_cannot_turn_delegated_files_into_an_ordinary_application() {
    let fixture = Fixture::new();
    let owner = fixture.thread("child");
    let args = SystemCopyCreateArgs { delegated: true };
    assert_eq!(
        fixture.copies.create_for(args, &|| false).unwrap_err().kind,
        ErrorKind::PermissionDenied
    );
    let id = owner.create_for(args, &|| false).unwrap().id;
    put(&fixture.root_of(&id), "etc/motd", "hello\n");
    let digest = fixture.changes(&id).digest;
    let source = fixture.copies.store.join(&id).join(RECORD);
    let mut record: Record = serde_json::from_slice(&std::fs::read(&source).unwrap()).unwrap();
    for owner in [None, Some(String::new()), Some("wrong/owner".into())] {
        record.thread = owner;
        std::fs::write(&source, serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(
            to_apply(&fixture, &id, &["/etc/motd"], &digest).unwrap_err().kind,
            ErrorKind::CorruptState
        );
    }
    std::fs::remove_file(source).unwrap();
    assert_eq!(
        to_apply(&fixture, &id, &["/etc/motd"], &digest).unwrap_err().kind,
        ErrorKind::CorruptState
    );
    let ordinary = owner.create(&|| false).unwrap().id;
    put(&fixture.root_of(&ordinary), "etc/motd", "hello\n");
    let digest = fixture.changes(&ordinary).digest;
    let act = to_apply(&fixture, &ordinary, &["/etc/motd"], &digest).unwrap();
    let RootAct::Action { args, .. } = act else { panic!() };
    assert!(args.get("delegated_copy").is_none());
}
