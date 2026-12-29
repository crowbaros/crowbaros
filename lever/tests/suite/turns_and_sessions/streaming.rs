use super::*;

fn check_shown(turn: &Value, shown: &[Value]) {
    assert_eq!(turn["answer"], text_of(shown));
    assert_eq!(turn["acts"][0]["act"], shown[2]["act"]);
    assert_eq!(turn["acts"][0]["at"], shown[2]["at"]);
    assert_eq!(turn["acts"][0]["order"], shown[2]["order"]);
    assert_eq!(
        turn["thoughts"],
        json!([{
            "thought": shown[3]["thought"],
            "text": format!("{}{}", shown[3]["text"].as_str().unwrap(), shown[4]["text"].as_str().unwrap()),
            "at": shown[3]["at"],
            "order": shown[3]["order"]
        }])
    );
}

#[test]
fn the_drawers_stream_survives_done_stop_harness_exit_and_a_kill_after_the_save_deadline() {
    let dir = TempDir::new();
    let steps = json!([
        {"kind":"text","text":"Ca"},
        {"kind":"text","text":"fé"},
        {"kind":"act","id":"a","tool_kind":"read","title":"Read menu","status":"completed"},
        {"kind":"thought","text":"Looking "},
        {"kind":"thought","text":"closely."},
        {"kind":"text","text":"Found "},
        {"kind":"text","text":"it."}
    ]);
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"finish","steps":steps},
            {"match":"stop","steps":steps,"stall":true},
            {"match":"exit","steps":steps,"crash":true},
            {"match":"kill","steps":steps,"stall":true}
        ]}),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut expected = Vec::new();
    for (word, state) in [
        ("finish", "done"),
        ("stop", "stopped"),
        ("exit", "interrupted"),
        ("kill", "interrupted"),
    ] {
        let mut drawer = handshake(&lever.surface);
        let (thread, turn) = send(&mut drawer, None, word);
        let mut shown = vec![];
        read_until(&mut drawer, |event| {
            if matches!(event["event"].as_str(), Some("act" | "thought" | "text")) {
                shown.push(event.clone());
            }
            event["event"] == "text" && event["text"] == "it."
        });
        let kinds: Vec<_> = shown.iter().map(|e| e["event"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "text", "act", "thought", "thought", "text", "text"]);
        assert_eq!(text_of(&shown), "Café\n\nFound it.");
        assert_eq!(shown[2]["at"], "Café".len());
        assert_eq!(shown[3]["at"], "Café".len());
        assert!(shown[2]["order"].as_u64().unwrap() < shown[3]["order"].as_u64().unwrap());
        assert_eq!(shown[3]["thought"], shown[4]["thought"]);
        assert_eq!(shown[3]["text"], "Looking ");
        assert_eq!(shown[4]["text"], "closely.");
        if word == "stop" || word == "kill" {
            check_shown(&resume(&mut drawer, &thread)["turns"][0], &shown);
        }
        if word == "stop" {
            write_frame(&mut drawer, &json!({"op":"stop","thread":thread,"turn":turn})).unwrap();
        }
        if word == "kill" {
            let db = rusqlite::Connection::open(lever.database()).unwrap();
            wait_within(Duration::from_secs(5), "the idle stream to reach the WAL", || {
                db.query_row(
                    "SELECT count(*) FROM saved_text s JOIN turns t ON t.id=s.turn_id
                     WHERE t.thread_id=?1 AND t.state='working'
                       AND (s.thought='' AND t.answer||s.body=?2 OR s.thought=?3 AND s.body='closely.')",
                    rusqlite::params![thread, text_of(&shown), shown[3]["thought"].as_str().unwrap()],
                    |row| row.get::<_, usize>(0),
                )
                .unwrap()
                    == 2
            });
        } else {
            let rest = turn_events(&mut drawer, &thread, turn);
            assert_eq!(rest.last().unwrap()["event"], state, "{rest:?}");
            assert!(
                !rest
                    .iter()
                    .any(|e| matches!(e["event"].as_str(), Some("text" | "thought")))
            );
        }
        expected.push((thread, state, shown));
    }
    lever.kill_and_wait();
    let restarted = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut drawer = handshake(&restarted.surface);
    for (thread, state, shown) in expected {
        let record = resume(&mut drawer, &thread);
        let turn = &record["turns"][0];
        assert_eq!(turn["state"], state, "{record}");
        check_shown(turn, &shown);
    }
}
