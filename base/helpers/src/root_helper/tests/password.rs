use super::super::acts::{ResolvedAct, SoftwareAct};
use super::super::fulcrum::AskOutcome;
use super::super::session::serve_connection;
use super::{FakeBackend, PERSON_UID, TEST_PASSWORD, install_request, patience, person_cred, thread_cred, wait_until};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::peer::PeerCred;
use crowbar_ipc::root_helper::{
    CallerIdentity, MAX_REPLY_FRAME, PROTOCOL_VERSION, RootErrorCode, RootReply, RootRequest,
};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// What a caller answers when the root helper takes the password.
enum Answer {
    Password(&'static [u8]),
    /// A frame that is not a password frame.
    Frame(&'static [u8]),
    HangUp,
}

/// Plays `crowbar` at a terminal: sends `req` as `cred`, answers each
/// password prompt with the next of `answers`, and returns every frame
/// the root helper sent it.
fn at_terminal(backend: &FakeBackend, cred: PeerCred, req: RootRequest, answers: Vec<Answer>) -> Vec<RootReply> {
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || {
        let deadline = patience();
        let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
        framed.write_frame_before(&req, deadline).unwrap();
        let mut answers = answers.into_iter();
        let mut frames = Vec::new();
        while let Ok(frame) = framed.read_frame_before::<RootReply>(deadline) {
            let prompt = matches!(frame, RootReply::Password { .. });
            frames.push(frame);
            if !prompt {
                continue;
            }
            match answers.next() {
                Some(Answer::Password(password)) => {
                    let frame = crowbar_ipc::root_helper::password_frame(password).unwrap();
                    framed.write_secret_frame_before(frame.as_bytes(), deadline).unwrap();
                }
                Some(Answer::Frame(bytes)) => framed.write_secret_frame_before(bytes, deadline).unwrap(),
                Some(Answer::HangUp) | None => break,
            }
        }
        frames
    });
    serve_connection(server_stream, cred, PERSON_UID, backend);
    client.join().unwrap()
}

fn prompts(frames: &[RootReply]) -> Vec<bool> {
    frames
        .iter()
        .filter_map(|frame| match frame {
            RootReply::Password { wrong, .. } => Some(*wrong),
            _ => None,
        })
        .collect()
}

#[test]
fn off_the_desktop_the_persons_act_takes_their_password_and_raises_no_ask() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    backend.ask_outcome = AskOutcome::Approved;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(b"wrong-guess"), Answer::Password(TEST_PASSWORD)],
    );
    assert!(backend.asked_as().is_empty(), "no ask on the local display");
    assert_eq!(prompts(&frames), vec![false, true]);
    let RootReply::Password { act, account, .. } = &frames[0] else {
        panic!("{frames:?}");
    };
    assert_eq!(account, "crowbar");
    assert_eq!(
        act,
        "Install software\nPackages: tree\nCommand: /usr/bin/xbps-install -y -- tree\nThen: /usr/bin/xbps-pkgdb -m manual -- tree"
    );
    assert_eq!(frames[2], RootReply::Running, "{frames:?}");
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(
        backend.executed(),
        vec![ResolvedAct::Software(SoftwareAct::Install {
            packages: vec!["tree".into()],
            sync: false,
        })]
    );
    assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 1);
    assert_eq!(backend.events()[0].outcome, "ok:password:wrong=1");
}

#[test]
fn an_act_that_fails_after_the_password_still_logs_the_password_and_the_wrong_tries() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    backend.fail_on_act = Some(0);
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(b"wrong-guess"), Answer::Password(TEST_PASSWORD)],
    );
    assert!(matches!(frames.last(), Some(RootReply::Error { .. })), "{frames:?}");
    assert_eq!(backend.executed().len(), 1);
    assert_eq!(backend.events()[0].outcome, "error:io-error:password:wrong=1");
}

#[test]
fn three_wrong_passwords_refuse_the_act_and_nothing_runs() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![
            Answer::Password(b"guess-1"),
            Answer::Password(b"guess-2"),
            Answer::Password(b"guess-3"),
            Answer::Password(TEST_PASSWORD),
        ],
    );
    assert_eq!(prompts(&frames), vec![false, true, true], "three tries and no more");
    assert!(
        matches!(
            frames.last(),
            Some(RootReply::Error { code: RootErrorCode::PermissionDenied, message }) if message == "Wrong password, 3 times. Nothing ran."
        ),
        "{frames:?}"
    );
    assert!(backend.executed().is_empty());
    assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 3);
    assert_eq!(backend.events()[0].outcome, "refused:wrong_password");
}

#[test]
fn a_caller_that_hangs_up_or_answers_with_no_password_frame_runs_nothing() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(b"guess-1"), Answer::HangUp],
    );
    assert_eq!(prompts(&frames), vec![false, true]);
    assert!(backend.executed().is_empty());
    assert_eq!(
        backend.events()[0].outcome,
        "cancelled:caller_disconnected_at_password:wrong=1",
        "a guess before a hang-up is counted"
    );

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::HangUp],
    );
    assert_eq!(prompts(&frames), vec![false]);
    assert!(backend.executed().is_empty());
    assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 0);
    assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected_at_password");

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Frame(br#"{"op":"password","password":"test-only-pw"}"#)],
    );
    assert!(
        matches!(
            frames.last(),
            Some(RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            })
        ),
        "{frames:?}"
    );
    assert!(backend.executed().is_empty());
    assert_eq!(backend.events()[0].outcome, "error:not_a_password_frame");
}

#[test]
fn on_the_desktop_the_persons_act_raises_fulcrums_ask_and_takes_no_password() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Approved;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(TEST_PASSWORD)],
    );
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert_eq!(backend.asked_as(), vec![CallerIdentity::Person]);
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(backend.events()[0].outcome, "ok");

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::Refused;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(TEST_PASSWORD)],
    );
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert!(backend.executed().is_empty());

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome = AskOutcome::FulcrumUnavailable("No root-owned system font to draw the ask".into());
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(TEST_PASSWORD)],
    );
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert!(backend.executed().is_empty());
}

#[test]
fn with_fulcrum_away_the_persons_act_on_the_desktop_takes_their_password() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.ask_outcome =
        AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(TEST_PASSWORD)],
    );
    assert_eq!(backend.asked_as(), vec![CallerIdentity::Person]);
    assert_eq!(prompts(&frames), vec![false]);
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(backend.executed().len(), 1);
    assert_eq!(backend.events()[0].outcome, "ok:password");
}

#[test]
fn a_threads_act_never_falls_back_to_a_password() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.logged_in = true;
    backend.ask_outcome =
        AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            let deadline = patience();
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&install_request("tree", None), deadline)
                .unwrap();
            wait_until(|| backend.asked_as().len() >= 2);
            let waited = framed.read_frame_before::<RootReply>(Instant::now() + Duration::from_millis(50));
            assert!(matches!(waited, Err(FrameError::TimedOut)), "{waited:?}");
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, &backend);
        client.join().unwrap();
    });
    assert!(
        backend.asked_as().len() >= 2,
        "it asked Fulcrum again, and only Fulcrum"
    );
    assert!(
        backend
            .asked_as()
            .iter()
            .all(|caller| matches!(caller, CallerIdentity::Thread { .. }))
    );
    assert!(backend.executed().is_empty());
    assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 0);
    assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected");

    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.logged_in = true;
    backend.ask_outcome = AskOutcome::Approved;
    let frames = at_terminal(
        &backend,
        thread_cred(),
        install_request("tree", None),
        vec![Answer::Password(TEST_PASSWORD)],
    );
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(backend.events()[0].outcome, "ok");
}

#[test]
fn a_caller_a_bus_started_or_inside_levers_subtree_but_in_no_threads_group_never_takes_a_password() {
    for cgroup in [
        "0::/crowbar-lever/made-by-a-thread\n",
        "0::/crowbar-lever/threads/not.a.thread\n",
        "0::/crowbar-bus\n",
    ] {
        let mut backend = FakeBackend::new(cgroup);
        backend.logged_in = true;
        backend.ask_outcome =
            AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(TEST_PASSWORD)],
        );
        assert!(prompts(&frames).is_empty(), "{cgroup}: {frames:?}");
        assert_eq!(backend.asked_as(), vec![CallerIdentity::Person], "{cgroup}");
        assert!(backend.executed().is_empty(), "{cgroup}");
        assert!(
            matches!(
                frames.last(),
                Some(RootReply::Error {
                    code: RootErrorCode::Unavailable,
                    ..
                })
            ),
            "{cgroup}: {frames:?}"
        );
    }
}

#[test]
fn the_password_reaches_no_log_no_reply_and_not_fulcrum() {
    const MARKER: &[u8] = b"marker-pw-7f3a";
    let marker_hex: String = MARKER.iter().map(|b| format!("{b:02x}")).collect();
    let leaks = |backend: &FakeBackend, frames: &[RootReply]| {
        let mut seen = format!("{frames:?}{:?}", backend.events());
        for act in backend.asked_acts.lock().unwrap().iter() {
            seen.push_str(&act.text());
        }
        for event in backend.events() {
            seen.push_str(&event.op);
            seen.push_str(&event.outcome);
        }
        seen.contains(std::str::from_utf8(MARKER).unwrap()) || seen.contains(&marker_hex)
    };

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![
            Answer::Password(MARKER),
            Answer::Frame(br#"{"op":"password","password":"marker-pw-7f3a"}"#),
        ],
    );
    assert!(!frames.is_empty());
    assert!(!leaks(&backend, &frames), "{frames:?} {:?}", backend.events());

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.stored_hash = crate::crypt::hash(MARKER).unwrap();
    backend.ask_outcome =
        AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
    let frames = at_terminal(
        &backend,
        person_cred(),
        install_request("tree", None),
        vec![Answer::Password(b"wrong-guess"), Answer::Password(MARKER)],
    );
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert!(!leaks(&backend, &frames), "{frames:?} {:?}", backend.events());
}

#[test]
fn while_yolo_mode_is_on_the_persons_act_off_the_desktop_takes_no_password() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    backend.yolo_on = true;
    let frames = at_terminal(&backend, person_cred(), install_request("tree", None), vec![]);
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert!(backend.asked_as().is_empty(), "no ask on the local display");
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(backend.executed().len(), 1);
    assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 0);
    assert_eq!(backend.events()[0].outcome, "ok:yolo-mode");

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.logged_in = true;
    backend.yolo_on = true;
    backend.fail_on_act = Some(0);
    let frames = at_terminal(&backend, person_cred(), install_request("tree", None), vec![]);
    assert!(matches!(frames.last(), Some(RootReply::Error { .. })), "{frames:?}");
    assert_eq!(backend.events()[0].outcome, "error:io-error:yolo-mode");
}

#[test]
fn while_yolo_mode_is_on_and_fulcrum_is_away_the_persons_act_takes_no_password() {
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.yolo_on = true;
    backend.ask_outcome =
        AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
    let frames = at_terminal(&backend, person_cred(), install_request("tree", None), vec![]);
    assert_eq!(backend.asked_as(), vec![CallerIdentity::Person]);
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
    assert_eq!(backend.events()[0].outcome, "ok:yolo-mode");

    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.yolo_on = true;
    backend.ask_outcome = AskOutcome::Refused;
    let frames = at_terminal(&backend, person_cred(), install_request("tree", None), vec![]);
    assert!(backend.executed().is_empty(), "a no at Fulcrum stays a no: {frames:?}");
    assert_eq!(backend.events()[0].outcome, "refused:person_no");
}

#[test]
fn yolo_mode_opens_nothing_for_a_thread_or_a_caller_that_is_not_the_persons_own() {
    let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
    backend.logged_in = true;
    backend.yolo_on = true;
    backend.ask_outcome = AskOutcome::Refused;
    let frames = at_terminal(&backend, thread_cred(), install_request("tree", None), vec![]);
    assert!(prompts(&frames).is_empty(), "{frames:?}");
    assert_eq!(backend.asked_as().len(), 1);
    assert!(matches!(backend.asked_as()[0], CallerIdentity::Thread { .. }));
    assert!(backend.executed().is_empty());
    assert_eq!(backend.events()[0].outcome, "refused:person_no");

    for cgroup in ["0::/crowbar-lever/made-by-a-thread\n", "0::/crowbar-bus\n"] {
        let mut backend = FakeBackend::new(cgroup);
        backend.logged_in = true;
        backend.yolo_on = true;
        backend.ask_outcome =
            AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
        let frames = at_terminal(&backend, person_cred(), install_request("tree", None), vec![]);
        assert!(backend.executed().is_empty(), "{cgroup}: {frames:?}");
        assert_eq!(backend.events()[0].outcome, "refused:fulcrum_unavailable", "{cgroup}");
    }
}
