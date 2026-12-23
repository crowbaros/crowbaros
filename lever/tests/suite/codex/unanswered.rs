use super::*;

const LOST: &str =
    "stream disconnected before completion: Transport error: network error: error decoding response body";
const REFUSED: &str =
    "unexpected status 401 Unauthorized: Incorrect API key provided., url: http://127.0.0.1:1/v1/responses";

fn retry(peer: &mut UnixStream, thread: &str, turn: u64) -> Value {
    call(
        peer,
        json!({"op":"send","thread":thread,"text":"","retry":{"turn":turn}}),
    )
}

#[test]
fn a_codex_turn_that_waits_for_the_network_ends_and_says_so() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "no network");
    let events = turn_events(&mut peer, &thread, turn);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert_eq!(
        failed["failure"],
        json!({"cause":"unreachable","instance":"fixture","harness":"Fixture"})
    );
    assert_eq!(failed["retry"], json!({}));
    let again = retry(&mut peer, &thread, turn);
    assert_eq!(
        (&again["reply"], &again["turn"]),
        (&json!("sent"), &json!(2)),
        "{again}"
    );
    assert_eq!(resume(&mut peer, &thread)["turns"][1]["message"], "no network");
}

#[test]
fn codex_keeps_the_half_it_said_when_the_network_goes_and_goes_on_when_it_returns() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "network returns");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let (thread, turn) = send(&mut peer, None, "network lost");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["failure"]["cause"], "unreachable", "{events:?}");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["answer"], "Half an answer");
    let refused = retry(&mut peer, &thread, turn);
    assert_eq!(refused["code"], "may-repeat", "{refused}");
}

#[test]
fn what_a_command_prints_is_not_the_model_answering_and_an_answer_after_the_end_clears_the_cause() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "noisy command");
    let events = turn_events(&mut peer, &thread, turn);
    let failed = events.last().unwrap();
    assert_eq!(failed["failure"]["cause"], "unreachable", "{events:?}");
    let ask = failed["retry"]["ask"].as_str().unwrap();
    assert!(ask.contains("“serve”"), "{ask}");
    let (thread, turn) = send(&mut peer, None, "late answer");
    let events = turn_events(&mut peer, &thread, turn);
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert!(failed.get("failure").is_none(), "{failed}");
    assert_eq!(
        failed["message"],
        "Lever ended this turn after Codex waited too long for the network."
    );
}

#[test]
fn what_codex_reports_about_a_failed_turn_becomes_its_cause_and_its_words_are_kept() {
    let dir = TempDir::new();
    let lever = start_with_instances(&dir.0, vec![]);
    let mut peer = handshake(&lever.person);
    let http = |kind: &str, status: Value| json!({kind: {"httpStatusCode": status}});
    for (info, message, cause) in [
        (
            json!("usageLimitExceeded"),
            "You’ve hit your usage limit.",
            json!("usage-limit"),
        ),
        (
            json!("modelNotFound"),
            "The model `x` does not exist.",
            json!("model-unavailable"),
        ),
        (
            json!("serverOverloaded"),
            "Selected model is at capacity.",
            json!("model-unavailable"),
        ),
        (
            http("httpConnectionFailed", json!(401)),
            REFUSED,
            json!("not-signed-in"),
        ),
        (json!("other"), LOST, json!("unreachable")),
        (json!("other"), "The network printer is out of paper.", Value::Null),
        (
            json!("internalServerError"),
            "We’re currently experiencing high demand.",
            Value::Null,
        ),
        (
            http("httpConnectionFailed", json!(403)),
            "unexpected status 403",
            Value::Null,
        ),
        (json!({"aLaterKind":{}}), "Something new", Value::Null),
    ] {
        let error = json!({"message":message,"codexErrorInfo":info,"additionalDetails":null,"misalignment":null});
        std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
        let (thread, turn) = send(&mut peer, None, "refused by the Model");
        let events = turn_events(&mut peer, &thread, turn);
        let failed = events.last().unwrap();
        assert_eq!(failed["message"], message, "{failed}");
        assert_eq!(failed["failure"]["cause"], cause, "{failed}");
    }
}

#[test]
fn a_failed_assignment_is_not_the_persons_to_send_again_but_a_later_question_is() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = review_parent(&dir.0);
    let receipt = call(&mut peer, review(&parent, "first", "no network"));
    let child = receipt["child"].as_str().unwrap();
    assert_eq!(review_ended(&mut peer, &receipt)["state"], "failed");
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0]["failure"]["cause"], "unreachable", "{record}");
    assert!(record["turns"][0].get("retry").is_none(), "{record}");
    assert_eq!(retry(&mut peer, child, 1)["code"], "refused");
    let asked = call(&mut peer, json!({"op":"send","thread":child,"text":"network lost"}));
    assert_eq!(asked["turn"], 2, "{asked}");
    turn_events(&mut peer, child, 2);
    let refused = retry(&mut peer, child, 2);
    assert_eq!(refused["code"], "may-repeat", "{refused}");
}
