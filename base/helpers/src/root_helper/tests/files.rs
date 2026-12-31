use super::super::files::Files;
use super::super::fulcrum::AskOutcome;
use super::{FakeBackend, PERSON_UID, exchange_pair, exchange_stream, person_cred, spawn_mock_fulcrum, thread_cred};
use crowbar_ipc::root_helper::{
    AppliedChanges, AppliedRecords, AppliedState, AskAct, CallerIdentity, FulcrumAskDecision, FulcrumAskReply,
    FulcrumAskRequest, RootAct, RootErrorCode, RootReply, RootRequest, SystemCopyEdit, SystemCopyFile,
};
use serde_json::{Value, json};
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use tempfile::TempDir;

const THREAD: &str = "0::/crowbar-lever/threads/t-0123456789ab\n";
const PERSON: &str = "0::/user.slice/user-1003.slice\n";

fn machine(cgroup: &str) -> (TempDir, FakeBackend) {
    let dir = tempfile::tempdir().unwrap();
    let etc = dir.path().join("root/etc");
    fs::create_dir_all(&etc).unwrap();
    for folder in [etc.parent().unwrap(), &etc] {
        fs::set_permissions(folder, Permissions::from_mode(0o755)).unwrap();
    }
    let mut backend = FakeBackend::new(cgroup);
    backend.files = Files::under(dir.path());
    put(&dir, "motd", "welcome\n");
    put(&dir, "issue", "old\n");
    (dir, backend)
}

fn at(dir: &TempDir, name: &str) -> PathBuf {
    dir.path().join("root/etc").join(name)
}

fn put(dir: &TempDir, name: &str, text: &str) {
    fs::write(at(dir, name), text).unwrap();
    fs::set_permissions(at(dir, name), Permissions::from_mode(0o644)).unwrap();
}

fn both(dir: &TempDir) -> [String; 2] {
    ["motd", "issue"].map(|name| fs::read_to_string(at(dir, name)).unwrap())
}

fn act(act: RootAct) -> RootRequest {
    RootRequest::Act { act, thread_id: None }
}

fn change_both() -> RootAct {
    let change = |name: &str, before: &str, after: &str| {
        let file = |text: &str| {
            Some(SystemCopyFile {
                mode: "0644".into(),
                text: text.into(),
            })
        };
        SystemCopyEdit {
            path: format!("/etc/{name}"),
            before: file(before),
            after: file(after),
        }
    };
    RootAct::system_copy_apply(&[
        change("motd", "welcome\n", "hello\n"),
        change("issue", "old\n", "new\n"),
    ])
}

const BEFORE: [&str; 2] = ["welcome\n", "old\n"];
const AFTER: [&str; 2] = ["hello\n", "new\n"];

fn code_of(reply: &RootReply) -> RootErrorCode {
    match reply {
        RootReply::Error { code, .. } => *code,
        other => panic!("not refused: {other:?}"),
    }
}

fn result(reply: RootReply) -> Value {
    match reply {
        RootReply::Ok { result } => result,
        other => panic!("not done: {other:?}"),
    }
}

#[test]
fn a_delegated_selection_names_its_copy_and_only_changes_the_file_shown_after_a_yes() {
    let (dir, mut backend) = machine(THREAD);
    let RootAct::Action { args, .. } = change_both() else {
        panic!()
    };
    let changes: Vec<SystemCopyEdit> = serde_json::from_value(args["changes"].clone()).unwrap();
    let selected = |id| act(RootAct::delegated_system_copy_apply(id, &changes[..1]));
    let call = |backend: &FakeBackend, id| {
        exchange_stream(thread_cred(), PERSON_UID, backend, selected(id))
            .unwrap()
            .1
    };
    assert_eq!(code_of(&call(&backend, "bad")), RootErrorCode::InvalidInput);
    assert!(backend.asked_acts.lock().unwrap().is_empty());
    let id = "c-1a2B3c4D";
    backend.ask_outcome = AskOutcome::Refused;
    assert_eq!(code_of(&call(&backend, id)), RootErrorCode::PermissionDenied);
    assert_eq!(both(&dir), BEFORE);
    let expected: Value = serde_json::from_str(include_str!(
        "../../../../../compositor/tests/fixtures/root-helper-ask/ask.delegate.request.json"
    ))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&backend.asked_acts.lock().unwrap()[0]).unwrap(),
        expected["act"]
    );
    backend.ask_outcome = AskOutcome::Approved;
    let checked = |current| {
        use crowbar_ipc::frames::FramedStream;
        use crowbar_ipc::root_helper::{Exchange, MAX_REPLY_FRAME};
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let req = selected(id);
        let reply = std::thread::spawn(move || {
            let mut link = Exchange::begin(
                FramedStream::from_stream(client, MAX_REPLY_FRAME),
                &req,
                super::patience(),
            )
            .unwrap();
            let RootReply::CheckSelection { record } = link.next_reply().unwrap() else {
                panic!()
            };
            assert!(crowbar_ipc::root_helper::is_valid_applied_record(&record));
            link.answer_selection(current, super::patience()).unwrap();
            let mut reply = link.next_reply().unwrap();
            if current {
                assert_eq!(reply, RootReply::Running);
                reply = link.next_reply().unwrap();
                let RootReply::Ok { result } = &reply else {
                    panic!("{reply:?}")
                };
                assert_eq!(result["record"], record);
            }
            reply
        });
        super::super::session::serve_connection(server, thread_cred(), PERSON_UID, &backend);
        reply.join().unwrap()
    };
    assert_eq!(code_of(&checked(false)), RootErrorCode::Conflict);
    assert_eq!(both(&dir), BEFORE);
    assert!(matches!(call(&backend, id), RootReply::CheckSelection { .. }));
    assert_eq!(both(&dir), BEFORE);
    let changed: AppliedChanges = serde_json::from_value(result(checked(true))).unwrap();
    assert_eq!(changed.changed, ["/etc/motd"]);
    assert_eq!(both(&dir), [AFTER[0], BEFORE[1]]);
    assert_eq!(code_of(&call(&backend, id)), RootErrorCode::Conflict);
    assert_eq!(backend.asked_acts.lock().unwrap().len(), 4);
}

#[test]
fn a_yes_changes_the_files_the_ask_showed_and_an_undo_is_asked_for_too() {
    let (dir, mut backend) = machine(THREAD);
    backend.ask_outcome = AskOutcome::Approved;
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, act(change_both())).unwrap();
    let changed: AppliedChanges = serde_json::from_value(result(reply)).unwrap();
    assert_eq!(changed.changed, ["/etc/issue", "/etc/motd"]);
    assert_eq!(both(&dir), AFTER);
    let shown = backend.asked_acts.lock().unwrap()[0].text();
    assert_eq!(
        shown,
        "Change 2 files under /etc\n\
1. What changes\n   \
   The files change now. Programs may use them at once or when they next start. An undo gives back the files, not what a running program did with them.\n   \
   Changes: /etc/issue\n   Changes: /etc/motd\n\
2. Change a file\n   File: /etc/issue\n   Removes line 1: old\n   Adds line 1: new\n\
3. Change a file\n   File: /etc/motd\n   Removes line 1: welcome\n   Adds line 1: hello"
    );

    let applied = |backend: &FakeBackend| -> AppliedRecords {
        let reply = exchange_pair(person_cred(), PERSON_UID, backend, act(RootAct::system_copy_applied())).unwrap();
        serde_json::from_value(result(reply)).unwrap()
    };
    let records = applied(&backend).records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].thread.as_deref(), Some("t-0123456789ab"));
    assert_eq!(
        (&records[0].record, records[0].state),
        (&changed.record, AppliedState::Applied)
    );

    let undo = || act(RootAct::system_copy_undo(&changed.record));
    backend.ask_outcome = AskOutcome::Refused;
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, undo()).unwrap();
    assert_eq!(code_of(&reply), RootErrorCode::PermissionDenied);
    assert_eq!(both(&dir), AFTER);
    backend.ask_outcome = AskOutcome::Approved;
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, undo()).unwrap();
    result(reply);
    assert_eq!(both(&dir), BEFORE);
    assert_eq!(backend.asked_acts.lock().unwrap().len(), 3);
    let records = applied(&backend).records;
    assert_eq!(records[0].undoes.as_ref(), Some(&changed.record));
    assert_eq!(records[1].state, AppliedState::Undone);
    let ops: Vec<_> = backend
        .events()
        .into_iter()
        .map(|event| (event.op, event.outcome))
        .collect();
    assert!(ops.contains(&("act:system-copy.apply".into(), "ok".into())), "{ops:?}");
    assert!(ops.contains(&("act:system-copy.undo".into(), "ok".into())), "{ops:?}");
    assert!(
        ops.contains(&("act:system-copy.applied".into(), "ok".into())),
        "{ops:?}"
    );
}

#[test]
fn anything_but_a_yes_to_this_very_act_changes_nothing_and_leaves_no_record() {
    for outcome in [
        AskOutcome::Refused,
        AskOutcome::Stopped,
        AskOutcome::CallerDisconnected,
        AskOutcome::MismatchedAct,
        AskOutcome::FulcrumUnavailable("no trusted font".into()),
    ] {
        let (dir, mut backend) = machine(THREAD);
        backend.ask_outcome = outcome.clone();
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, act(change_both())).unwrap();
        code_of(&reply);
        assert_eq!(both(&dir), BEFORE, "{outcome:?}");
        assert!(backend.files.applied().unwrap().records.is_empty(), "{outcome:?}");
    }
}

#[test]
fn a_file_changed_while_the_ask_waits_leaves_every_file_as_it_is() {
    let (dir, mut backend) = machine(THREAD);
    let changed = at(&dir, "issue");
    let (socket, fulcrum) = spawn_mock_fulcrum(move |mut framed, request| {
        let FulcrumAskRequest::Ask { id, act, .. } = request else {
            panic!("expected an ask, got {request:?}");
        };
        fs::write(changed, "edited meanwhile\n").unwrap();
        let yes = FulcrumAskReply::Ask {
            id,
            decision: FulcrumAskDecision::Yes,
            reason: None,
            act,
        };
        framed.write_frame(&yes).unwrap();
    });
    backend.fulcrum_socket = Some(socket.0.clone());
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, act(change_both())).unwrap();
    fulcrum.join().unwrap();
    let RootReply::Error { code, message } = reply else {
        panic!("{reply:?}");
    };
    assert_eq!(code, RootErrorCode::Conflict);
    assert!(
        message.starts_with("Nothing changed.") && message.contains("/etc/issue"),
        "{message}"
    );
    assert_eq!(both(&dir), ["welcome\n", "edited meanwhile\n"]);
    assert!(backend.files.applied().unwrap().records.is_empty());
}

#[test]
fn an_act_already_applied_or_stale_is_a_conflict_before_any_ask() {
    let (dir, mut backend) = machine(THREAD);
    backend.ask_outcome = AskOutcome::Approved;
    let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, act(change_both())).unwrap();
    result(reply);
    for _ in 0..2 {
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, act(change_both())).unwrap();
        assert_eq!(code_of(&reply), RootErrorCode::Conflict);
    }
    assert_eq!(backend.asked_as().len(), 1);
    assert_eq!(both(&dir), AFTER);
    assert_eq!(backend.files.applied().unwrap().records.len(), 1);
}

#[test]
fn of_the_same_act_sent_many_times_at_once_one_takes_effect() {
    let (dir, mut backend) = machine(PERSON);
    backend.ask_outcome = AskOutcome::Approved;
    let backend = &backend;
    let done = std::thread::scope(|scope| {
        let sent: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(move || {
                    exchange_stream(person_cred(), PERSON_UID, backend, act(change_both()))
                        .unwrap()
                        .1
                })
            })
            .collect();
        let replies = sent.into_iter().map(|sent| sent.join().unwrap());
        replies
            .filter(|reply| match reply {
                RootReply::Ok { .. } => true,
                refused => {
                    assert_eq!(code_of(refused), RootErrorCode::Conflict);
                    false
                }
            })
            .count()
    });
    assert_eq!(done, 1);
    assert_eq!(both(&dir), AFTER);
    let records = backend.files.applied().unwrap().records;
    assert_eq!((records.len(), records[0].state), (1, AppliedState::Applied));
}

#[test]
fn the_act_is_asked_for_by_itself_and_never_in_a_list() {
    let (dir, mut backend) = machine(PERSON);
    backend.ask_outcome = AskOutcome::Approved;
    for alone in [change_both(), RootAct::system_copy_undo("a-00000000")] {
        let request = RootRequest::Batch {
            acts: vec![RootAct::snapshots_create("before"), alone],
            thread_id: None,
        };
        let reply = exchange_pair(person_cred(), PERSON_UID, &backend, request).unwrap();
        assert_eq!(code_of(&reply), RootErrorCode::InvalidInput);
    }
    let query = RootRequest::Act {
        act: RootAct::Action {
            thing: "system-copy".into(),
            act: "applied".into(),
            args: json!({"all": true}),
        },
        thread_id: None,
    };
    let reply = exchange_pair(person_cred(), PERSON_UID, &backend, query).unwrap();
    assert_eq!(code_of(&reply), RootErrorCode::InvalidInput);
    assert!(backend.asked_as().is_empty());
    assert!(backend.executed().is_empty());
    assert_eq!(both(&dir), BEFORE);
}

#[test]
fn the_persons_own_act_is_asked_for_as_theirs() {
    let (dir, mut backend) = machine(PERSON);
    backend.ask_outcome = AskOutcome::Approved;
    let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, act(change_both())).unwrap();
    result(reply);
    assert_eq!(backend.asked_as(), [CallerIdentity::Person]);
    assert!(matches!(backend.asked_acts.lock().unwrap()[0], AskAct::Batch(_)));
    assert_eq!(both(&dir), AFTER);
    assert_eq!(backend.files.applied().unwrap().records[0].thread, None);
}

#[test]
fn yolo_cannot_approve_a_persons_direct_application_of_a_retained_delegated_copy() {
    for logged_in in [true, false] {
        let (dir, mut backend) = machine(PERSON);
        backend.logged_in = logged_in;
        backend.yolo_on = true;
        backend.ask_outcome = AskOutcome::Refused;
        let RootAct::Action { args, .. } = change_both() else {
            panic!()
        };
        let changes: Vec<SystemCopyEdit> = serde_json::from_value(args["changes"].clone()).unwrap();
        let request = act(RootAct::delegated_system_copy_apply("c-1a2B3c4D", &changes[..1]));
        let (_, reply) = exchange_stream(person_cred(), PERSON_UID, &backend, request).unwrap();
        assert_eq!(code_of(&reply), RootErrorCode::PermissionDenied, "{reply:?}");
        assert_eq!(both(&dir), BEFORE);
        let asks = backend.asked_acts.lock().unwrap();
        assert_eq!(asks.len(), 1);
        assert!(asks[0].requires_person());
    }
}

#[test]
fn a_delegated_first_record_failure_confirms_that_no_files_were_touched() {
    use crowbar_ipc::frames::FramedStream;
    use crowbar_ipc::root_helper::{Exchange, MAX_REPLY_FRAME};
    let (dir, mut backend) = machine(THREAD);
    backend.ask_outcome = AskOutcome::Approved;
    let RootAct::Action { args, .. } = change_both() else {
        panic!()
    };
    let changes: Vec<SystemCopyEdit> = serde_json::from_value(args["changes"].clone()).unwrap();
    let request = act(RootAct::delegated_system_copy_apply("c-1a2B3c4D", &changes));
    let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
    let state = dir.path().join("state");
    let reader = std::thread::spawn(move || {
        let mut link = Exchange::begin(
            FramedStream::from_stream(client, MAX_REPLY_FRAME),
            &request,
            super::patience(),
        )
        .unwrap();
        let RootReply::CheckSelection { .. } = link.next_reply().unwrap() else {
            panic!()
        };
        fs::write(state, "unavailable").unwrap();
        link.answer_selection(true, super::patience()).unwrap();
        assert_eq!(link.next_reply().unwrap(), RootReply::Running);
        serde_json::to_value(link.next_reply().unwrap()).unwrap()
    });
    super::super::session::serve_connection(server, thread_cred(), PERSON_UID, &backend);
    let result = reader.join().unwrap();
    assert_eq!(both(&dir), BEFORE);
    assert_eq!(result["reply"], "error", "{result}");
    assert_eq!(result["code"], "not-applied", "{result}");
    assert!(result["message"].as_str().unwrap().contains("Nothing changed"));
}
