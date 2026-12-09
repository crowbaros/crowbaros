use super::super::fulcrum::{AskOutcome, ask_fulcrum_on_socket};
use super::TempSocket;
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::root_helper::{CallerIdentity, MAX_REQUEST_FRAME, PROTOCOL_VERSION};
use serde_json::{Value, json};
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

macro_rules! ask_contract {
    ($message:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/root-helper-ask/",
            $message,
            ".json"
        )))
        .unwrap()
    };
}

fn caller_of(ask: &Value) -> CallerIdentity {
    match ask["caller"].as_str().unwrap() {
        "person" => CallerIdentity::Person,
        "thread" => CallerIdentity::Thread {
            thread_id: ask["thread"].as_str().unwrap().into(),
        },
        other => panic!("the contract's ask names the caller {other:?}"),
    }
}

fn with_id(mut message: Value, id: &Value) -> Value {
    if let Some(named) = message.get_mut("id") {
        *named = id.clone();
    }
    message
}

struct Asked {
    outcome: AskOutcome,
    sent: Vec<Value>,
}

fn ask_a_fulcrum_that_answers(ask: &Value, answer: Option<Value>, echo_the_asks_id: bool) -> Asked {
    let socket = TempSocket::new("contract");
    let listener = UnixListener::bind(&socket.0).unwrap();
    let caller_went = answer.is_none();
    let fulcrum = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
        let stated: Value = framed.read_frame_before(deadline).unwrap();
        assert_eq!(stated, json!({ "version": PROTOCOL_VERSION }));
        framed.write_frame_before(&stated, deadline).unwrap();
        let asked: Value = framed.read_frame_before(deadline).unwrap();
        match answer {
            Some(answer) if echo_the_asks_id => {
                framed
                    .write_frame_before(&with_id(answer, &asked["id"]), deadline)
                    .unwrap();
                vec![asked]
            }
            Some(answer) => {
                framed.write_frame_before(&answer, deadline).unwrap();
                vec![asked]
            }
            None => {
                let cancelled: Value = framed.read_frame_before(deadline).unwrap();
                vec![asked, cancelled]
            }
        }
    });
    let outcome = ask_fulcrum_on_socket(
        &socket.0,
        &|| caller_went,
        ask["act"].as_str().unwrap(),
        &caller_of(ask),
    );
    Asked {
        outcome,
        sent: fulcrum.join().unwrap(),
    }
}

#[test]
fn each_answer_of_fulcrums_ask_contract_is_the_outcome_it_stands_for() {
    let persons = ask_contract!("ask.person.request");
    let threads = ask_contract!("ask.thread.request");
    let refusal = ask_contract!("error.reply");

    for (ask, answer, outcome) in [
        (&persons, ask_contract!("ask.yes.reply"), AskOutcome::Approved),
        (&persons, ask_contract!("ask.no.refused.reply"), AskOutcome::Refused),
        (&threads, ask_contract!("ask.no.stopped.reply"), AskOutcome::Stopped),
        (
            &persons,
            ask_contract!("ask.no.no-trusted-fonts.reply"),
            AskOutcome::Refused,
        ),
        (&persons, ask_contract!("ask.yes.yolo-mode.reply"), AskOutcome::Approved),
        (
            &threads,
            ask_contract!("ask.yes.root-allowance.reply"),
            AskOutcome::Approved,
        ),
        (
            &persons,
            refusal.clone(),
            AskOutcome::FulcrumUnavailable(refusal["message"].as_str().unwrap().into()),
        ),
    ] {
        let asked = ask_a_fulcrum_that_answers(ask, Some(answer.clone()), true);

        assert_eq!(asked.outcome, outcome, "{answer}");
        let [sent] = asked.sent.as_slice() else {
            panic!("more than the ask was sent: {:?}", asked.sent);
        };
        let numbered = format!("rh-{}-", std::process::id());
        assert!(sent["id"].as_str().unwrap().starts_with(&numbered), "{sent}");
        assert_eq!(with_id(sent.clone(), &ask["id"]), *ask);
    }
}

#[test]
fn a_yes_that_names_another_ask_approves_nothing() {
    let persons = ask_contract!("ask.person.request");

    let asked = ask_a_fulcrum_that_answers(&persons, Some(ask_contract!("ask.yes.reply")), false);

    assert_eq!(asked.outcome, AskOutcome::MismatchedAct);
}

#[test]
fn an_ask_whose_caller_went_is_cancelled_as_fulcrums_ask_contract_writes() {
    let persons = ask_contract!("ask.person.request");

    let asked = ask_a_fulcrum_that_answers(&persons, None, true);

    assert_eq!(asked.outcome, AskOutcome::CallerDisconnected);
    let [ask, cancel] = asked.sent.as_slice() else {
        panic!("an ask and its cancel were not what was sent: {:?}", asked.sent);
    };
    assert_eq!(cancel["id"], ask["id"]);
    assert_eq!(with_id(cancel.clone(), &persons["id"]), ask_contract!("cancel.request"));
}
