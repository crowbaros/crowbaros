use super::*;
use crate::common::wait_until;

#[test]
fn only_the_selected_live_child_takes_the_persons_words_and_stop() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "network: helper starts, helper says, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let resume_before = resume(&mut peer, &thread);
    let row = &resume_before["turns"][0]["subagents"][0];
    let controls = &row["controls"];
    assert_eq!(controls["stop"], true, "{row}");
    assert_eq!(controls["steer"], true);
    let mut request = json!({"op":"steer-subagent","thread":thread,"subagent":row["subagent"],"run":controls["run"],"text":"Read chapter two."});
    for (name, bad) in [
        ("thread", json!("other")),
        ("subagent", json!("worker")),
        ("run", json!(0)),
        ("text", json!("  ")),
        ("mode", json!("full-access")),
    ] {
        let mut stale = request.clone();
        stale[name] = bad;
        assert_eq!(call(&mut peer, stale)["reply"], "error", "{name}");
    }
    assert_eq!(call(&mut peer, request.clone())["reply"], "ok");
    request["text"] = json!("wrong turn");
    assert_eq!(call(&mut peer, request.clone())["reply"], "error");
    let live = resume(&mut peer, &thread);
    let turn = &live["turns"][0];
    let messages = &turn["subagents"][0]["messages"];
    assert_eq!(messages[1]["role"], "person", "{messages}");
    assert_eq!(messages[1]["text"], "Read chapter two.");
    assert_eq!(messages.as_array().unwrap().len(), 2);
    assert!(!turn["steers"].to_string().contains("chapter"));
    assert!(!live.to_string().contains("wrong turn"));
    let stop = json!({"op":"stop-subagent","thread":thread,"subagent":row["subagent"],"run":controls["run"]});
    assert_eq!(call(&mut peer, stop.clone())["reply"], "ok");
    wait_until("the parent to hear about its stopped helper", || {
        dir.0.join("notices").exists()
    });
    let notice = std::fs::read_to_string(dir.0.join("notices")).unwrap();
    assert!(notice.contains("stopped") && !notice.contains("chapter"), "{notice}");
    assert_eq!(std::fs::read_to_string(dir.0.join("interrupts")).unwrap(), "helper\n");
    let live = resume(&mut peer, &thread);
    assert_eq!(live["turns"][0]["state"], "working");
    assert_eq!(live["turns"][0]["subagents"][0]["state"], "stopped");
    assert_eq!(call(&mut peer, stop)["reply"], "error");
    assert_eq!(call(&mut peer, request)["reply"], "error");
}
