// SPDX-License-Identifier: MIT
use super::*;
use std::io::Read;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicUsize, Ordering};

const STATUS: &str = r#"{"reply":"status","version":"0.1.0","harness_started":false,"harnesses":[{"id":"h1","name":"OpenCode"}],"free_hosted_models":false}"#;
const RESUMED: &str = r#"{"reply":"resumed","thread":"t-1","title":"One","cwd":"/tmp"}"#;
const LIST: &str = r#"{"reply":"list","threads":[{"thread":"t-1","title":"One","cwd":"/tmp","started":1,"updated":2,"turns":1,"state":"done","working":false}]}"#;
const NO_THREADS: &str = r#"{"reply":"list","threads":[]}"#;
const AN_EVENT: &str = r#"{"event":"activity","working":["t-1"],"waiting":[]}"#;
const A_LATER_EVENT: &str = r#"{"event":"some-later-event","extra":true}"#;
const A_LATER_REPLY: &str = r#"{"reply":"some-later-reply","extra":true}"#;
const NOT_A_MESSAGE: &str = r#"{"neither":1}"#;
const NOT_JSON: &str = "not json";
const OK: &str = r#"{"reply":"ok"}"#;
const REFUSED: &str = r#"{"reply":"error","code":"invalid-request","message":"No."}"#;
const REFUSED_FOR_A_THREAD: &str = r#"{"reply":"error","code":"no-thread","message":"Gone.","thread":"t-2"}"#;
const NO_THREAD: &str = r#"{"reply":"error","code":"no-thread","message":"Gone."}"#;
const STORAGE_ERROR: &str = r#"{"reply":"error","code":"storage-error","message":"database is locked"}"#;
const NO_WAIT: &str = r#"{"reply":"error","code":"no-wait","message":"There is no wait w-1."}"#;
const TOO_LONG: &str = "\0too long";

const SOON: Duration = Duration::from_millis(250);
const LATER: Duration = Duration::from_secs(5);

fn framed(body: &str) -> Vec<u8> {
    if body == TOO_LONG {
        return u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes().to_vec();
    }
    [&u32::try_from(body.len()).unwrap().to_be_bytes()[..], body.as_bytes()].concat()
}

#[derive(Clone, Copy)]
struct Asked {
    thread: Option<&'static str>,
    list: bool,
    skip: Option<(&'static str, SkipResumeReason)>,
    closes: bool,
    wait: Duration,
}

const FIRST: Asked = Asked {
    thread: None,
    list: false,
    skip: None,
    closes: false,
    wait: LATER,
};
const WITH_A_THREAD: Asked = Asked {
    thread: Some("t-1"),
    ..FIRST
};
const WITH_THE_LIST: Asked = Asked { list: true, ..FIRST };

type Step = (&'static str, Vec<Vec<u8>>);

fn serve_requests(mut peer: UnixStream, script: Vec<Step>, closes: bool) -> Vec<String> {
    let mut ops = Vec::new();
    let steps = script.len();
    for (i, (op, frames)) in script.into_iter().enumerate() {
        let Ok(request) = crowbar_ipc::frames::read_frame::<serde_json::Value>(&mut peer, MAX_FRAME) else {
            return ops;
        };
        if op.starts_with('{') {
            assert_eq!(request, serde_json::from_str::<serde_json::Value>(op).unwrap());
        } else {
            assert_eq!(request["op"], op);
        }
        if closes && i + 1 == steps && !frames.is_empty() {
            peer.shutdown(std::net::Shutdown::Read).unwrap();
        }
        if frames.iter().any(|frame| peer.write_all(frame).is_err()) {
            break;
        }
    }
    if closes {
        return ops;
    }
    while let Ok(request) = crowbar_ipc::frames::read_frame::<serde_json::Value>(&mut peer, MAX_FRAME) {
        ops.push(request["op"].as_str().unwrap_or_default().to_string());
    }
    let _ = peer.read(&mut [0u8; 1]);
    ops
}

#[test]
fn a_failed_reply_still_leaves_the_watch_request_to_read() {
    let (mut shell, peer) = UnixStream::pair().unwrap();
    shell.write_all(&framed(r#"{"op":"resume"}"#)).unwrap();
    shell.write_all(&framed(r#"{"op":"watch"}"#)).unwrap();
    drop(shell);
    let script = vec![("resume", vec![framed(AN_EVENT), framed(OK)])];
    assert_eq!(serve_requests(peer, script, false), ["watch"]);
}

fn bootstrap(asked: Asked, script: &[(&'static str, &[&'static str])]) -> String {
    let selection = asked.thread.map(|id| ThreadSource::Conversation(id.to_owned()));
    bootstrap_from(asked, selection.as_ref(), script)
}

fn bootstrap_timing_out(asked: Asked, script: &[(&'static str, &[&'static str])]) -> String {
    let mut wait = SOON;
    loop {
        let outcome = bootstrap(Asked { wait, ..asked }, script);
        if outcome != "fatal: Timed out waiting for Lever" || wait >= LATER {
            return outcome;
        }
        wait *= 2;
    }
}

fn bootstrap_from(asked: Asked, source: Option<&ThreadSource>, script: &[(&'static str, &[&'static str])]) -> String {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from("/tmp").join(format!(
        "cs-bootstrap-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let script = script
        .iter()
        .map(|(op, frames)| (*op, frames.iter().map(|frame| framed(frame)).collect()))
        .collect();
    let closes = asked.closes;
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let Ok(hello) = crowbar_ipc::frames::read_frame::<serde_json::Value>(&mut peer, MAX_FRAME) else {
            return Vec::new();
        };
        assert_eq!(hello, serde_json::json!({ "version": 1 }));
        if peer
            .write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .is_err()
        {
            return Vec::new();
        }
        serve_requests(peer, script, closes)
    });
    let result = connect_and_bootstrap(&sock, source, asked.list, asked.skip, asked.wait);
    let outcome = match result {
        Ok(connected) => {
            let BootstrapResult {
                stream,
                status,
                resumed,
                preserved_thread,
                resume_error,
            } = connected;
            assert_eq!(stream.read_timeout().unwrap(), None);
            drop(stream);
            format!(
                "connected to {} resumed={:?} preserved={:?} error={:?}",
                status.lever_version,
                resumed.map(|resumed| resumed.thread),
                preserved_thread,
                resume_error
            )
        }
        Err(BootstrapError::ResumeFrameTooLong { thread, bytes }) => {
            format!("resume of {thread} too long: {bytes} bytes")
        }
        Err(BootstrapError::ResumeTimedOut { thread }) => format!("resume of {thread} timed out"),
        Err(BootstrapError::Fatal(err)) => format!("fatal: {err:#}"),
    };
    let ops = server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    if ops.is_empty() {
        outcome
    } else {
        format!("{outcome} then {}", ops.join(","))
    }
}

#[test]
fn the_thread_restored_by_back_reopens_in_its_current_project_or_keeps_the_draft_attached() {
    use crate::agent::{AgentEffect, AgentIntent, ThreadAction, connected_controller, wire::parse_agent_event};
    use serde_json::json;

    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(
        parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"t-1","project":"one","cwd":"/tmp"},
            {"thread":"t-2","project":"two","cwd":"/other"}
        ]}))
        .unwrap(),
    );
    let loaded = |id: &str| {
        let event = parse_agent_event(&json!({"reply":"resumed","thread":id,"cwd":"/tmp","turns":[]})).unwrap();
        let AgentEvent::Resumed(source) = event else {
            unreachable!()
        };
        source
    };
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    ctrl.handle_event(AgentEvent::Resumed(loaded("t-1")));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this answer".into()));
    ctrl.handle_intent(AgentIntent::VisitHistory {
        link: serde_json::from_value(json!({"thread":"t-2","project":"two"})).unwrap(),
        source: Box::new(loaded("t-2")),
    });
    let selection = ctrl
        .handle_intent(AgentIntent::ReturnHistory(Some(Box::new(loaded("t-1")))))
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::RememberThread(selection)) => Some(selection),
            _ => None,
        })
        .unwrap();
    assert_eq!(ctrl.current_draft(), "Keep this answer");
    let timed_out = Asked {
        skip: Some(("t-1", SkipResumeReason::TimedOut)),
        ..FIRST
    };
    let check = |asked, script: &[(&'static str, &[&'static str])]| bootstrap_from(asked, Some(&selection), script);
    let timeout = check(timed_out, &[("status", &[STATUS])]);
    assert!(timeout.contains(r#"preserved=Some("t-1")"#), "{timeout}");
    const MOVED: &str = r#"{"reply":"list","threads":[{"thread":"t-2","project":"two"},{"thread":"t-1","project":"three","cwd":"/tmp","turns":1}]}"#;
    const OPEN: &str = r#"{"op":"open-history","request":0,"link":{"thread":"t-1","project":"three","point":null}}"#;
    const OPENED: &str = r#"{"reply":"history-source","request":0,"source":{"thread":"t-1","cwd":"/tmp","turns":[]}}"#;
    const MISSING: &str = r#"{"reply":"history-source","request":0,"source":null}"#;
    for (answer, expected) in [
        (OPENED, r#"resumed=Some("t-1")"#),
        (MISSING, r#"preserved=Some("t-1")"#),
        (STORAGE_ERROR, r#"preserved=Some("t-1")"#),
    ] {
        let result = check(FIRST, &[("status", &[STATUS]), ("list", &[MOVED]), (OPEN, &[answer])]);
        assert!(result.contains(expected), "{result}");
    }
    let unavailable = check(FIRST, &[("status", &[STATUS]), ("list", &[STORAGE_ERROR])]);
    assert!(unavailable.contains(r#"preserved=Some("t-1")"#), "{unavailable}");
    const ARCHIVED: &str = r#"{"reply":"list","threads":[{"thread":"t-1","archived":true}]}"#;
    for list in [NO_THREADS, ARCHIVED] {
        let gone = check(FIRST, &[("status", &[STATUS]), ("list", &[list])]);
        assert!(
            gone.ends_with("resumed=None preserved=None error=None then watch"),
            "{gone}"
        );
    }
}

#[test]
fn a_pending_sign_in_needs_a_connection_that_can_watch_for_the_answer() {
    const PENDING: &str = r#"{"reply":"status","version":"0.1.0","models_chosen":true,"harnesses":[{"id":"work","kind":"codex","name":"Work","state":"checking-sign-in"}]}"#;
    let script: &[(&str, &[&str])] = &[("status", &[PENDING])];
    let connected = bootstrap(FIRST, script);
    assert!(connected.ends_with("then watch"), "{connected}");
    let failed = bootstrap(Asked { closes: true, ..FIRST }, script);
    assert!(failed.starts_with("fatal: "), "{failed}");
}

#[test]
fn every_outcome_of_the_first_status_is_as_it_was() {
    let outcomes = [
        bootstrap(FIRST, &[("status", &[STATUS])]),
        bootstrap(FIRST, &[("status", &[STATUS, AN_EVENT, OK])]),
        bootstrap(FIRST, &[("status", &[AN_EVENT, STATUS])]),
        bootstrap(FIRST, &[("status", &[A_LATER_EVENT, STATUS])]),
        bootstrap(FIRST, &[("status", &[NOT_A_MESSAGE, STATUS])]),
        bootstrap(FIRST, &[("status", &[OK, STATUS])]),
        bootstrap(FIRST, &[("status", &[A_LATER_REPLY, STATUS])]),
        bootstrap(FIRST, &[("status", &[REFUSED, STATUS])]),
        bootstrap(FIRST, &[("status", &[REFUSED_FOR_A_THREAD, STATUS])]),
        bootstrap(FIRST, &[("status", &[NO_WAIT, STATUS])]),
        bootstrap(FIRST, &[("status", &[NOT_JSON, STATUS])]),
        bootstrap(FIRST, &[("status", &[TOO_LONG])]),
        bootstrap(Asked { closes: true, ..FIRST }, &[("status", &[])]),
        bootstrap(Asked { wait: SOON, ..FIRST }, &[("status", &[])]),
    ];
    assert_eq!(outcomes, EXPECTED_OF_STATUS);
}

#[test]
fn every_outcome_of_resuming_the_thread_that_was_open_is_as_it_was() {
    let resume =
        |frames: &'static [&'static str]| bootstrap(WITH_A_THREAD, &[("status", &[STATUS]), ("resume", frames)]);
    let outcomes = [
        resume(&[RESUMED]),
        resume(&[RESUMED, AN_EVENT, OK]),
        resume(&[AN_EVENT, RESUMED]),
        resume(&[A_LATER_EVENT, RESUMED]),
        resume(&[NOT_A_MESSAGE, RESUMED]),
        resume(&[OK, RESUMED]),
        resume(&[A_LATER_REPLY, RESUMED]),
        resume(&[STATUS, RESUMED]),
        resume(&[NO_THREAD]),
        resume(&[STORAGE_ERROR]),
        resume(&[REFUSED]),
        resume(&[NO_WAIT]),
        resume(&[REFUSED_FOR_A_THREAD]),
        resume(&[NOT_JSON, RESUMED]),
        resume(&[TOO_LONG]),
        bootstrap(
            Asked {
                closes: true,
                ..WITH_A_THREAD
            },
            &[("status", &[STATUS]), ("resume", &[])],
        ),
        bootstrap_timing_out(WITH_A_THREAD, &[("status", &[STATUS]), ("resume", &[])]),
        resume(&[AN_EVENT]),
        bootstrap(
            Asked {
                skip: Some(("t-1", SkipResumeReason::TimedOut)),
                ..WITH_A_THREAD
            },
            &[("status", &[STATUS])],
        ),
        bootstrap(
            Asked {
                skip: Some(("t-2", SkipResumeReason::TimedOut)),
                ..WITH_A_THREAD
            },
            &[("status", &[STATUS]), ("resume", &[RESUMED])],
        ),
        bootstrap(
            Asked {
                skip: Some(("t-1", SkipResumeReason::TooLong)),
                ..WITH_A_THREAD
            },
            &[("status", &[STATUS])],
        ),
    ];
    assert_eq!(outcomes, EXPECTED_OF_RESUME);
}

#[test]
fn every_outcome_of_choosing_a_thread_from_the_list_is_as_it_was() {
    let list = |frames: &'static [&'static str]| bootstrap(WITH_THE_LIST, &[("status", &[STATUS]), ("list", frames)]);
    let then_resume = |asked: Asked, frames: &'static [&'static str]| {
        bootstrap(asked, &[("status", &[STATUS]), ("list", &[LIST]), ("resume", frames)])
    };
    let outcomes = [
        list(&[NO_THREADS]),
        list(&[AN_EVENT, NO_THREADS]),
        list(&[A_LATER_EVENT, NO_THREADS]),
        list(&[NOT_A_MESSAGE, NO_THREADS]),
        list(&[OK, NO_THREADS]),
        list(&[A_LATER_REPLY, NO_THREADS]),
        list(&[REFUSED]),
        list(&[STORAGE_ERROR]),
        list(&[NO_WAIT]),
        list(&[REFUSED_FOR_A_THREAD]),
        list(&[NOT_JSON, NO_THREADS]),
        list(&[TOO_LONG]),
        bootstrap(
            Asked {
                closes: true,
                ..WITH_THE_LIST
            },
            &[("status", &[STATUS]), ("list", &[])],
        ),
        bootstrap(
            Asked {
                wait: SOON,
                ..WITH_THE_LIST
            },
            &[("status", &[STATUS]), ("list", &[])],
        ),
        then_resume(WITH_THE_LIST, &[RESUMED]),
        then_resume(WITH_THE_LIST, &[AN_EVENT, RESUMED]),
        then_resume(WITH_THE_LIST, &[NO_THREAD]),
        then_resume(WITH_THE_LIST, &[STORAGE_ERROR]),
        then_resume(WITH_THE_LIST, &[REFUSED_FOR_A_THREAD]),
        then_resume(WITH_THE_LIST, &[TOO_LONG]),
        bootstrap_timing_out(
            WITH_THE_LIST,
            &[("status", &[STATUS]), ("list", &[LIST]), ("resume", &[])],
        ),
        then_resume(
            Asked {
                closes: true,
                ..WITH_THE_LIST
            },
            &[],
        ),
        bootstrap(
            Asked {
                skip: Some(("t-1", SkipResumeReason::TimedOut)),
                ..WITH_THE_LIST
            },
            &[("status", &[STATUS]), ("list", &[LIST])],
        ),
        bootstrap(
            Asked {
                skip: Some(("t-1", SkipResumeReason::TooLong)),
                ..WITH_THE_LIST
            },
            &[("status", &[STATUS])],
        ),
    ];
    assert_eq!(outcomes, EXPECTED_OF_LIST);
}

const EXPECTED_OF_STATUS: [&str; 14] = [
    "connected to 0.1.0 resumed=None preserved=None error=None then watch",
    "connected to 0.1.0 resumed=None preserved=None error=None then watch",
    "fatal: Unexpected initial status reply from Lever: Some(Activity { working: [\"t-1\"], waiting: [] })",
    "fatal: Unexpected initial status reply from Lever: None",
    "fatal: Unexpected initial status reply from Lever: None",
    "fatal: Unexpected initial status reply from Lever: None",
    "fatal: Unexpected initial status reply from Lever: None",
    "fatal: Unexpected initial status reply from Lever: Some(Error { code: InvalidRequest, message: \"No.\", request: None })",
    "fatal: Unexpected initial status reply from Lever: Some(EndRefused { thread: \"t-2\", code: NoThread, message: \"Gone.\" })",
    "fatal: Unexpected initial status reply from Lever: None",
    "fatal: Invalid JSON frame from Lever: expected ident at line 1 column 2",
    "fatal: Lever frame too long (67108865 bytes)",
    "fatal: Lever closed the surface socket before finishing the frame",
    "fatal: Timed out waiting for Lever",
];
const EXPECTED_OF_RESUME: [&str; 21] = [
    "connected to 0.1.0 resumed=Some(\"t-1\") preserved=None error=None then watch",
    "connected to 0.1.0 resumed=Some(\"t-1\") preserved=None error=None then watch",
    "fatal: Unexpected resume reply from Lever: Some(Activity { working: [\"t-1\"], waiting: [] })",
    "fatal: Unexpected resume reply from Lever: None",
    "fatal: Unexpected resume reply from Lever: None",
    "fatal: Unexpected resume reply from Lever: None",
    "fatal: Unexpected resume reply from Lever: None",
    "fatal: Unexpected resume reply from Lever: Some(Status(StatusInfo { lever_version: \"0.1.0\", harness_started: false, harnesses: [\"OpenCode\"], harness_ids: [\"h1\"], sign_in: SignInChecks { pending: [], unknown: [], ready: false }, free_hosted_models: false, models_chosen: true, default_mode: None, new_thread: NewThreadStart { remembered_modes: {}, instance: None, model: None, effort: None, mode: None, switches: {} }, last_pick: LastPick { instance: None, model: None, effort: None }, settings_error: None }))",
    "connected to 0.1.0 resumed=None preserved=None error=None then watch",
    "connected to 0.1.0 resumed=None preserved=Some(\"t-1\") error=Some(\"Could not load the previous thread right now. Try again in a moment.\") then watch",
    "connected to 0.1.0 resumed=None preserved=Some(\"t-1\") error=Some(\"No.\") then watch",
    "connected to 0.1.0 resumed=None preserved=Some(\"t-1\") error=Some(\"There is no wait w-1.\") then watch",
    "fatal: Unexpected resume reply from Lever: Some(EndRefused { thread: \"t-2\", code: NoThread, message: \"Gone.\" })",
    "fatal: Invalid JSON frame from Lever: expected ident at line 1 column 2",
    "resume of t-1 too long: 67108865 bytes",
    "fatal: Lever closed the surface socket before finishing the frame",
    "resume of t-1 timed out",
    "fatal: Unexpected resume reply from Lever: Some(Activity { working: [\"t-1\"], waiting: [] })",
    "connected to 0.1.0 resumed=None preserved=Some(\"t-1\") error=Some(\"Timed out loading the previous thread's history. Your thread is kept — send a message to continue.\") then watch",
    "connected to 0.1.0 resumed=Some(\"t-1\") preserved=None error=None then watch",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"Could not load the previous thread's history because it is too large. Start a new thread or inspect it from a terminal.\") then watch",
];
const EXPECTED_OF_LIST: [&str; 24] = [
    "connected to 0.1.0 resumed=None preserved=None error=None then watch",
    "fatal: Unexpected list reply from Lever: Some(Activity { working: [\"t-1\"], waiting: [] })",
    "fatal: Unexpected list reply from Lever: None",
    "fatal: Unexpected list reply from Lever: None",
    "fatal: Unexpected list reply from Lever: None",
    "fatal: Unexpected list reply from Lever: None",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"No.\") then watch",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"Could not load the previous thread right now. Try again in a moment.\") then watch",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"There is no wait w-1.\") then watch",
    "fatal: Unexpected list reply from Lever: Some(EndRefused { thread: \"t-2\", code: NoThread, message: \"Gone.\" })",
    "fatal: Invalid JSON frame from Lever: expected ident at line 1 column 2",
    "fatal: Lever frame too long (67108865 bytes)",
    "fatal: Lever closed the surface socket before finishing the frame",
    "fatal: Timed out waiting for Lever",
    "connected to 0.1.0 resumed=Some(\"t-1\") preserved=None error=None then watch",
    "fatal: Unexpected resume reply from Lever: Some(Activity { working: [\"t-1\"], waiting: [] })",
    "connected to 0.1.0 resumed=None preserved=None error=None then watch",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"Could not load the previous thread right now. Try again in a moment.\") then watch",
    "fatal: Unexpected resume reply from Lever: Some(EndRefused { thread: \"t-2\", code: NoThread, message: \"Gone.\" })",
    "resume of t-1 too long: 67108865 bytes",
    "resume of t-1 timed out",
    "fatal: Lever closed the surface socket before finishing the frame",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"Timed out loading the previous thread's history. Send a message to start a new thread.\") then watch",
    "connected to 0.1.0 resumed=None preserved=None error=Some(\"Could not load the previous thread's history because it is too large. Start a new thread or inspect it from a terminal.\") then watch",
];
