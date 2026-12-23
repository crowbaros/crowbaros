use super::*;

fn api_retry(attempt: u64, status: Value, error: &str) -> Value {
    json!({"step":"emit","message":{"type":"system","subtype":"api_retry","attempt":attempt,"max_retries":10,
        "retry_delay_ms":500,"error_status":status,"error":error}})
}

fn api_error(text: &str, fields: &Value) -> [Value; 2] {
    let mut said = json!({"type":"assistant","parent_tool_use_id":null,"is_api_error_message":true,
        "message":{"role":"assistant","model":"<synthetic>","content":[{"type":"text","text":text}]}});
    let mut result = json!({"subtype":"success","is_error":true,"terminal_reason":"api_error","result":text});
    for (name, value) in fields.as_object().unwrap() {
        said[name] = value.clone();
        if name != "error" {
            result[name] = value.clone();
        }
    }
    [
        json!({"step":"emit","message":said}),
        json!({"step":"end_with","result":result}),
    ]
}

fn ended(steps: &Value) -> (Value, Value) {
    let dir = TempDir::new();
    let config = dir.0.join("claude-cfg");
    write_stub_account(&config, "person@example.org");
    let script = common::write_script(&dir.0, &json!({"default_steps":steps}));
    let instance = claude_instance_json("claude-code", "Claude Code", &script, None, Some(&config));
    let settings = write_claude_settings(&dir.0, json!([instance]));
    let args = ["--settings".into(), settings.to_str().unwrap().into()];
    let lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &args, &[]);
    let mut person = handshake(&lever.person);
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "hello", &dir.0);
    let events = turn_events(&mut person, &thread, turn);
    let record = resume(&mut person, &thread);
    (events.last().unwrap().clone(), record["turns"][0].clone())
}

#[test]
fn claude_stops_trying_after_a_few_seconds_without_a_network() {
    let mut steps: Vec<Value> = (1..=5).map(|n| api_retry(n, Value::Null, "unknown")).collect();
    steps.push(json!({"step":"sleep_ms","ms":60_000}));
    let (end, turn) = ended(&json!(steps));
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["failure"]["cause"], "unreachable", "{end}");
    assert_eq!(turn["answer"], "");
    assert_eq!(end["retry"], json!({}));

    let mut steps: Vec<Value> = (1..=5).map(|n| api_retry(n, json!(500), "server_error")).collect();
    steps.push(json!({"step":"text","text":"Back again","stream":false}));
    let (end, turn) = ended(&json!(steps));
    assert_eq!(
        end["event"], "done",
        "a busy server is Claude Code's to wait for: {end}"
    );
    assert_eq!(turn["answer"], "Back again");
}

#[test]
fn an_answer_after_claude_gave_up_forgets_the_network_as_the_cause() {
    let answered_late = |last: Option<Value>, result: Value| {
        let mut sent: Vec<Value> = (1..=5)
            .map(|n| api_retry(n, Value::Null, "unknown")["message"].clone())
            .collect();
        sent.push(
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Back again"}]}}),
        );
        sent.extend(last);
        ended(&json!([{"step":"end_with","result":result},{"step":"emit","message":sent}]))
    };
    let limit = json!({"error":"rate_limit","api_error_status":429,"api_error_type":"rate_limit_error"});
    let [said, result] = api_error("API Error: Request rejected (429)", &limit);
    let (end, turn) = answered_late(Some(said["message"].clone()), result["result"].clone());
    assert_eq!(turn["answer"], "Back again", "{turn}");
    assert_eq!(end["failure"]["cause"], "usage-limit", "{end}");
    assert_eq!(end["message"], "API Error: Request rejected (429)");

    let cut = json!({"subtype":"error_during_execution","is_error":true,"errors":["[ede_diagnostic] aborted"]});
    let (end, _) = answered_late(Some(said["message"].clone()), cut.clone());
    assert_eq!(
        end["failure"]["cause"], "usage-limit",
        "the newest trouble is the cause: {end}"
    );
    let mut named = cut.clone();
    named["api_error_status"] = json!(429);
    let (end, _) = answered_late(None, named);
    assert_eq!(end["failure"]["cause"], "usage-limit", "{end}");
    let (end, _) = answered_late(None, cut);
    assert_eq!(end["event"], "failed", "{end}");
    assert!(end.get("failure").is_none(), "{end}");
    assert_eq!(
        end["message"],
        "Lever ended this turn after Claude Code tried too many times to reach its Model."
    );
}

#[test]
fn half_a_reply_claude_code_hands_over_when_lever_interrupts_it_is_not_an_answer() {
    let half = json!({"type":"assistant","message":{"id":"msg_cut_m","type":"message","role":"assistant",
        "model":"claude-opus-5-5","content":[{"type":"text","text":"Half an answer","citations":null}],
        "stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1},"context_management":null},
        "parent_tool_use_id":null,"timestamp":"2026-12-23T17:55:30.273Z","aborted":true});
    let cut = json!({"subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming",
        "errors":["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null"]});
    let stream =
        |event: Value| json!({"type":"stream_event","event":event,"parent_tool_use_id":null,"api_message_id":"m"});
    let begun = [
        stream(json!({"type":"message_start","message":{"id":"m","type":"message","role":"assistant","content":[]}})),
        stream(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})),
        stream(json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Half an answer"}})),
        stream(json!({"type":"content_block_stop","index":0})),
        stream(json!({"type":"message_stop"})),
    ];
    let mut steps = vec![json!({"step":"emit","message":begun})];
    steps.extend((1..=5).map(|n| api_retry(n, Value::Null, "unknown")));
    steps.push(json!({"step":"emit","message":half}));
    steps.push(json!({"step":"end_with","result":cut}));
    let (end, turn) = ended(&json!(steps));
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["failure"]["cause"], "unreachable", "{end}");
    assert_eq!(
        end["retry"]["ask"],
        "This turn had begun its reply. Retry starts it over."
    );
    assert_eq!(turn["answer"], "Half an answer", "it is said once: {turn}");
}

#[test]
fn what_claude_code_reports_becomes_the_cause_and_is_never_taken_for_the_reply() {
    for (text, fields, cause) in [
        (
            "Not logged in · Please run /login",
            json!({"error":"authentication_failed","api_error":"no_credential"}),
            json!("not-signed-in"),
        ),
        (
            "Invalid API key · Fix external API key",
            json!({"error":"authentication_failed","api_error_status":401,"api_error_type":"authentication_error"}),
            json!("not-signed-in"),
        ),
        (
            "API Error: Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED)",
            json!({"error":"server_error","api_error":"connection_failed"}),
            json!("unreachable"),
        ),
        (
            "API Error: Request rejected (429)",
            json!({"error":"rate_limit","api_error_status":429,"api_error_type":"rate_limit_error"}),
            json!("usage-limit"),
        ),
        (
            "Credit balance is too low",
            json!({"error":"billing_error","api_error_status":400,"api_error_type":"invalid_request_error"}),
            json!("usage-limit"),
        ),
        (
            "There's an issue with the selected model",
            json!({"error":"model_not_found","api_error_status":404,"api_error_type":"not_found_error"}),
            json!("model-unavailable"),
        ),
        (
            "API Error: 403 Your account does not have access.",
            json!({"error":"authentication_failed","api_error_status":403,"api_error":"request_forbidden"}),
            Value::Null,
        ),
    ] {
        let (end, turn) = ended(&json!(api_error(text, &fields)));
        assert_eq!(end["event"], "failed", "{end}");
        assert_eq!(end["message"], text);
        assert_eq!(end["failure"]["cause"], cause, "{end}");
        assert_eq!(turn["answer"], "", "{turn}");
        assert_eq!(end["retry"], json!({}), "{end}");
    }
}
