use super::*;

#[test]
fn antigravity_says_it_had_no_network_in_a_reply_and_lever_records_a_failure() {
    let notice = "\n⚠ There was a network issue connecting to the server, please try again.\n";
    for (texts, event, answer) in [
        (json!([notice]), "failed", ""),
        (json!(["The first half", notice]), "failed", "The first half"),
        (json!([notice, "Back again"]), "done", "Back again"),
        (
            json!(["Try the network issue page"]),
            "done",
            "Try the network issue page",
        ),
    ] {
        let dir = TempDir::new();
        let steps: Vec<Value> = texts
            .as_array()
            .unwrap()
            .iter()
            .map(|text| json!({"kind":"text","text":text}))
            .collect();
        let script = write_script(
            &dir.0,
            &json!({
                "agent_info":{"name":"Antigravity ACP Server","version":"1.6.1"},
                "modes":true,"mode_values":["default","accept-edits","auto","plan"],
                "models":[{"id":"gemini-4-neon","name":"Example"}],
                "turns":[{"steps":steps}]
            }),
        );
        let lever = start_antigravity_stub(&dir, &script);
        let mut peer = handshake(&lever.person);
        let (thread, turn) = common::send(&mut peer, None, "hello");
        let events = common::turn_events(&mut peer, &thread, turn);
        let end = events.last().unwrap();
        assert_eq!(end["event"], event, "{end}");
        assert_eq!(resume(&mut peer, &thread)["turns"][0]["answer"], answer);
        if event == "failed" {
            assert_eq!(end["failure"]["cause"], "unreachable", "{end}");
            assert_eq!(end["message"], notice.trim());
        }
    }
}
