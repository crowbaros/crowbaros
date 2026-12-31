use super::super::acts::{PowerAct, ResolvedAct, SoftwareAct};
use super::super::fulcrum::{AskOutcome, ask_fulcrum_on_socket};
use super::super::plan::ResolvedPlan;
use super::super::update::UpdatePlan;
use super::clean_up::StandIn;
use super::yolo::{Linked, Rig, UNTIL, UNTIL_OFF_RULE, UNTIL_RULE, accept_link, next_request};
use super::{FakeBackend, TempSocket, wait_until};
use crowbar_ipc::frames::FramedStream;
use crowbar_ipc::root_helper::{AskAct, CallerIdentity, FULCRUM_ASK_VERSION, MAX_REQUEST_FRAME, YoloMode};
use serde_json::{Value, json};
use std::os::unix::net::UnixListener;
use std::sync::atomic::Ordering;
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

fn act_of(message: &Value) -> AskAct {
    serde_json::from_value(message["act"].clone()).unwrap()
}

fn install_tree() -> ResolvedAct {
    ResolvedAct::Software(SoftwareAct::install(vec!["tree".into()], false))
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
        assert_eq!(stated, json!({ "version": FULCRUM_ASK_VERSION }));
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
    let outcome = ask_fulcrum_on_socket(&socket.0, &|| caller_went, &act_of(ask), &caller_of(ask));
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
fn a_delegate_needs_the_persons_own_yes_to_the_exact_selection() {
    let request = ask_contract!("ask.delegate.request");
    let yes = ask_contract!("ask.yes.delegate.reply");
    let answer = |reply| ask_a_fulcrum_that_answers(&request, Some(reply), true).outcome;
    assert_eq!(answer(yes.clone()), AskOutcome::Approved);
    for reason in ["root-allowance", "yolo-mode"] {
        let mut automatic = yes.clone();
        automatic["reason"] = json!(reason);
        assert_eq!(answer(automatic), AskOutcome::MismatchedAct);
    }
    let mut other = yes;
    other["act"].as_object_mut().unwrap().remove("require_person");
    assert_eq!(answer(other), AskOutcome::MismatchedAct);
}

#[test]
fn the_root_helper_words_each_act_as_fulcrums_ask_contract_writes_it() {
    assert_eq!(
        ResolvedPlan::Single(install_tree()).ask_act(),
        act_of(&ask_contract!("ask.person.request"))
    );
    assert_eq!(
        ResolvedPlan::Batch(vec![install_tree(), ResolvedAct::Power(PowerAct::Restart)]).ask_act(),
        act_of(&ask_contract!("ask.batch.request"))
    );
    let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
    backend.update_snapshots = Ok([
        "update-20261209-184800",
        "update-20261215-090000",
        "update-20261220-090000",
    ]
    .map(String::from)
    .to_vec());
    let system = StandIn::new();
    for version in ["6.18.60_1", "6.18.69_1"] {
        system.kernel(version);
    }
    system.unneeded("libmid", &["/usr/lib/libmid.so.1"]);
    backend.system = Some(system);
    let request = json!({
        "snapshot": true, "system": true, "clean_up": {"keep": []},
        "apps": [{"name": "spotify", "packages": ["nss"]}],
    });
    assert_eq!(
        ResolvedPlan::Update(UpdatePlan::resolve(&request, &backend).unwrap()).ask_act(),
        act_of(&ask_contract!("ask.update.request"))
    );

    let batch = ask_contract!("ask.batch.request");
    let mut yes = ask_contract!("ask.yes.reply");
    yes["act"] = batch["act"].clone();
    let asked = ask_a_fulcrum_that_answers(&batch, Some(yes.clone()), true);
    assert_eq!(asked.outcome, AskOutcome::Approved);
    let [sent] = asked.sent.as_slice() else {
        panic!("more than the ask was sent: {:?}", asked.sent);
    };
    assert_eq!(with_id(sent.clone(), &batch["id"]), batch);

    let mut reordered = yes;
    reordered["act"]["acts"].as_array_mut().unwrap().reverse();
    let asked = ask_a_fulcrum_that_answers(&batch, Some(reordered), true);
    assert_eq!(asked.outcome, AskOutcome::MismatchedAct);
}

#[test]
fn a_yes_to_an_act_that_differs_in_any_byte_from_the_one_sent_approves_nothing() {
    let persons = ask_contract!("ask.person.request");
    let yes = ask_contract!("ask.yes.reply");
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut answer = yes.clone();
        change(&mut answer["act"]);
        answer
    };
    for answer in [
        changed(&|act| act["rows"][0]["value"] = json!("tre")),
        changed(&|act| act["rows"][0]["value"] = json!("tree ")),
        changed(&|act| act["rows"][1]["value"] = json!("/usr/bin/xbps-install -y -- tree\u{202e}")),
        changed(&|act| act["rows"][0]["machine"] = json!(false)),
        changed(&|act| act["rows"][0]["label"] = json!("Package")),
        changed(&|act| act["title"] = json!("Remove software")),
        changed(&|act| act["sentence"] = json!("Nothing happens.")),
        changed(&|act| {
            act["rows"].as_array_mut().unwrap().pop();
        }),
        changed(&|act| {
            act["rows"].as_array_mut().unwrap().reverse();
        }),
        changed(&|act| *act = json!({"title": "1 act as root", "acts": [act.clone()]})),
    ] {
        let asked = ask_a_fulcrum_that_answers(&persons, Some(answer.clone()), true);
        assert_eq!(asked.outcome, AskOutcome::MismatchedAct, "{answer}");
    }

    for answer in [
        changed(&|act| act["rows"][0]["bold"] = json!(true)),
        changed(&|act| *act = json!("Install software\nPackages: tree")),
    ] {
        let asked = ask_a_fulcrum_that_answers(&persons, Some(answer.clone()), true);
        assert!(
            matches!(asked.outcome, AskOutcome::FulcrumUnavailable(_)),
            "{answer}: {:?}",
            asked.outcome
        );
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

#[test]
fn the_root_helper_tells_fulcrum_its_record_as_fulcrums_yolo_contract_writes() {
    for (placed, request) in [
        (None, ask_contract!("yolo.off.request")),
        (
            Some(YoloMode::Timed { until: UNTIL }),
            ask_contract!("yolo.timed.request"),
        ),
        (Some(YoloMode::UntilOff), ask_contract!("yolo.until-off.request")),
    ] {
        let rig = Rig::new();
        let record = rig.record();
        if let Some(mode) = placed {
            record.set(mode, UNTIL - 3600).unwrap();
        }
        let socket = TempSocket::new("yolo-told");
        let listener = UnixListener::bind(&socket.0).unwrap();
        let _link = Linked::start(&socket.0, record, UNTIL - 3600, &rig.logs);

        let mut fulcrum = accept_link(&listener);

        assert_eq!(next_request(&mut fulcrum), request);
        fulcrum.write_frame(&ask_contract!("yolo.reply")).unwrap();
    }
}

#[test]
fn each_yolo_event_of_fulcrums_contract_is_recorded_and_the_record_told_back() {
    let rig = Rig::new();
    let socket = TempSocket::new("yolo-events");
    let listener = UnixListener::bind(&socket.0).unwrap();
    let _link = Linked::start(&socket.0, rig.record(), UNTIL - 3600, &rig.logs);
    let mut fulcrum = accept_link(&listener);
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.off.request"));

    for (event, request, rule) in [
        (
            ask_contract!("yolo.timed.event"),
            ask_contract!("yolo.timed.request"),
            Some(UNTIL_RULE),
        ),
        (
            ask_contract!("yolo.until-off.event"),
            ask_contract!("yolo.until-off.request"),
            Some(UNTIL_OFF_RULE),
        ),
        (ask_contract!("yolo.off.event"), ask_contract!("yolo.off.request"), None),
    ] {
        fulcrum.write_frame(&event).unwrap();

        assert_eq!(next_request(&mut fulcrum), request, "{event}");
        assert_eq!(rig.text().as_deref(), rule, "{event}");
        fulcrum.write_frame(&ask_contract!("yolo.reply")).unwrap();
    }
}

#[test]
fn a_yolo_event_the_record_refuses_changes_nothing_and_fulcrum_is_told_the_record() {
    let rig = Rig::new();
    let socket = TempSocket::new("yolo-refused");
    let listener = UnixListener::bind(&socket.0).unwrap();
    let _link = Linked::start(&socket.0, rig.record(), UNTIL - 3 * 24 * 3600, &rig.logs);
    let mut fulcrum = accept_link(&listener);
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.off.request"));

    fulcrum.write_frame(&ask_contract!("yolo.timed.event")).unwrap();
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.off.request"));
    fulcrum
        .write_frame(&json!({ "event": "yolo", "state": "off", "until": UNTIL }))
        .unwrap();
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.off.request"));

    assert_eq!(rig.text(), None);
    let logs = rig.logs();
    assert_eq!(
        logs.iter()
            .filter(|line| line.contains("op=yolo.set outcome=refused"))
            .count(),
        2,
        "{logs:?}"
    );
}

#[test]
fn a_timed_rule_is_removed_at_its_deadline_with_nothing_sent_and_fulcrums_off_is_answered_off() {
    let rig = Rig::new();
    let record = rig.record();
    record.set(YoloMode::Timed { until: UNTIL }, UNTIL - 60).unwrap();
    let socket = TempSocket::new("yolo-deadline");
    let listener = UnixListener::bind(&socket.0).unwrap();
    let link = Linked::start(&socket.0, record, UNTIL - 60, &rig.logs);
    let mut fulcrum = accept_link(&listener);
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.timed.request"));

    link.clock.store(UNTIL, Ordering::Relaxed);

    let until = Instant::now() + Duration::from_secs(20);
    while rig.text().is_some() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rig.text(), None);
    let unasked = fulcrum.read_frame_before::<Value>(Instant::now() + Duration::from_millis(200));
    assert!(unasked.is_err(), "nothing is sent at the deadline: {unasked:?}");

    fulcrum.write_frame(&ask_contract!("yolo.off.event")).unwrap();
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.off.request"));
    let unasked = fulcrum.read_frame_before::<Value>(Instant::now() + Duration::from_millis(200));
    assert!(unasked.is_err(), "one record answers the event: {unasked:?}");
}

#[test]
fn the_link_waits_for_fulcrum_and_connects_again_when_it_goes() {
    let rig = Rig::new();
    let record = rig.record();
    record.set(YoloMode::UntilOff, UNTIL).unwrap();
    let socket = TempSocket::new("yolo-again");
    let _link = Linked::start(&socket.0, record, UNTIL, &rig.logs);
    wait_until(|| rig.logs().iter().any(|line| line.contains("connect_failed")));
    std::thread::sleep(Duration::from_millis(150));
    let listener = UnixListener::bind(&socket.0).unwrap();

    let mut fulcrum = accept_link(&listener);
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.until-off.request"));
    drop(fulcrum);

    let mut fulcrum = accept_link(&listener);
    assert_eq!(next_request(&mut fulcrum), ask_contract!("yolo.until-off.request"));
    let downs = rig
        .logs()
        .iter()
        .filter(|line| line.contains("outcome=down detail=connect_failed"))
        .count();
    assert_eq!(downs, 1, "a long wait for Fulcrum leaves one line: {:?}", rig.logs());
}
