//! Captures of windows a thread opened show on their acts. Captures of
//! anything else leave no picture.

use super::*;

const OWN: &str = "0x7";
const PERSONS: &str = "0x1";
const DISPLAY: &str = "Virtual-1";
const SIZE: (u32, u32) = (320, 200);

fn listed(id: &str, thread: Option<&str>) -> Value {
    let mut window = json!({
        "id":id, "app_id":"com.crowbaros.Editor", "title":"notes.md", "workspace":1, "display":DISPLAY,
        "mode":"floating", "rect":{"x":0,"y":0,"width":SIZE.0,"height":SIZE.1}, "attention":false
    });
    if let Some(thread) = thread {
        window["thread"] = json!(thread);
    }
    window
}

fn list_windows(fulcrum: &FakeShareFulcrum, windows: &[Value]) {
    fulcrum.set_snapshot(json!({
        "reply":"snapshot", "workspace":1, "active":PERSONS, "locked":false, "pointer_display":DISPLAY,
        "windows":windows, "displays":[{"name":DISPLAY,"width":400,"height":300,"x":0,"y":0,"scale":120}]
    }));
}

fn paint(fulcrum: &FakeShareFulcrum, window: &str, seed: u8) {
    let pixels = (0..SIZE.0 * SIZE.1).flat_map(|at| [seed, (at % 251) as u8, seed.wrapping_mul(7), 0xff]);
    fulcrum.set_window_capture_pixels(window, pixels.collect());
}

fn at_work() -> (FakeShareFulcrum, Viewing) {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    list_windows(&fulcrum, &[listed(PERSONS, None), listed(OWN, None)]);
    for id in [PERSONS, OWN] {
        fulcrum.set_window_capture(id, window(id));
    }
    let caps = HarnessCapabilities {
        supports_prompt_images: true,
        ..full_capabilities()
    };
    let viewing = Viewing::over(dir, caps, Some(&fulcrum), &json!({"op":"send","text":"Look around"}));
    fulcrum.set_owner(OWN, &viewing.thread);
    (fulcrum, viewing)
}

impl Viewing {
    fn tool(&self, session: Option<&str>, tool: &str, arguments: &Value) -> Value {
        let (auth, token) = mcp_credentials(&self.handle, &self.thread);
        let mut call = json!({"op":"mcp-call","auth":auth,"session":token,"tool":tool,"arguments":arguments});
        if let Some(session) = session {
            call["meta_session"] = json!(session);
        }
        call
    }

    fn capture_by(&mut self, session: Option<&str>, tool: &str, arguments: &Value) -> Value {
        let call = self.tool(session, tool, arguments);
        let (reply, broadcasts, _) = request_with_capture(&mut self.svc, 70, false, true, &call, &mut self.log);
        self.hear(&broadcasts);
        let reply = reply.unwrap_or_else(|| panic!("{tool} waits"));
        assert_eq!(reply["ok"], true, "{tool} {reply}");
        reply
    }

    fn capture(&mut self, tool: &str, arguments: &Value) -> Value {
        self.capture_by(None, tool, arguments)
    }

    fn wait_and_capture(&mut self, session: Option<&str>) -> Value {
        let call = self.tool(session, "wait", &json!({"id":OWN,"wait_ms":1,"capture":true}));
        let mut reply = self.svc.handle_request(70, false, true, &call, &mut self.log).reply;
        let deadline = Instant::now() + Duration::from_secs(10);
        while reply.is_none() {
            assert!(Instant::now() < deadline, "the wait did not end");
            let mut effects = vec![self.svc.on_wake(&mut self.log)];
            if self.svc.capture_worker_fd().is_some() && capture_ready(&self.svc, 5) {
                effects.push(self.svc.on_capture_ready(&mut self.log));
            }
            for effects in effects {
                self.hear(&effects.broadcasts);
                reply = reply.or_else(|| effects.replies.into_iter().map(|reply| reply.message).next());
            }
        }
        let reply = reply.unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        reply
    }

    fn report(&mut self, call: &str, title: &str, said: Option<&str>) {
        let mut act = self.act(call, "other", title, "done");
        if let HarnessEvent::Act { detail, .. } = &mut act {
            *detail = said.map(str::to_owned);
        }
        self.tell([act]);
    }

    fn helper_report(&mut self, call: &str, said: Option<&str>) {
        let mut act = self.helper_act(call, "done");
        if let HarnessEvent::SubagentAct {
            detail, title, kind, ..
        } = &mut act
        {
            *detail = said.map(str::to_owned);
            *title = Some("crowbar_capture_window".into());
            *kind = Some("other".into());
        }
        self.tell([act]);
    }

    fn finish(&mut self, turn: u64, outcome: TurnOutcome) {
        let thread_id = self.thread.clone();
        self.tell([HarnessEvent::PromptFinished {
            thread_id,
            turn,
            outcome,
        }]);
    }

    /// Ends the first turn and has the harness begin the next one itself.
    fn wake_by_helper(&mut self) {
        let helper = |viewing: &Self, state: &str| HarnessEvent::SubagentUpdated {
            thread_id: viewing.thread.clone(),
            harness_subagent_id: HELPER.into(),
            title: Some("Helper".into()),
            state: Some(state.into()),
            error: None,
            from_launcher: false,
        };
        let helped = [helper(self, "working"), helper(self, "done")];
        self.tell(helped);
        self.finish(1, TurnOutcome::Done);
        let woken = [HarnessEvent::TextChunk {
            thread_id: self.thread.clone(),
            text: "The helper is done.".into(),
        }];
        self.tell(woken);
    }

    fn count(&self, table: &str) -> i64 {
        self.db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))
            .unwrap()
    }

    fn shows(&mut self, act: &Value, captures: &[&Value]) {
        let shown = act["viewed_images"].as_array().unwrap();
        assert_eq!(shown.len(), captures.len(), "{act}");
        for (shown, capture) in shown.iter().zip(captures) {
            assert!(shown.get("name").is_none(), "{shown}");
            assert!(!thumbnail(shown).into_bytes().is_empty());
            let larger = self.read(&shown["id"]);
            assert_eq!(larger["original"], false);
            assert_eq!(larger_copy(&larger).to_rgb8(), pixels(capture));
        }
    }
}

fn pixels(capture: &Value) -> RgbImage {
    let bytes = STANDARD.decode(capture["image"]["data"].as_str().unwrap()).unwrap();
    image::load_from_memory(&bytes).unwrap().to_rgb8()
}

fn said(capture: &Value) -> Option<&str> {
    capture["text"].as_str()
}

fn capture_calls(id: &str) -> [(&'static str, Value); 7] {
    [
        ("capture_window", json!({"id":id})),
        ("capture", json!({"id":id,"fresh":true})),
        ("zoom", json!({"id":id,"x":10,"y":10,"width":100,"height":80})),
        ("click", json!({"id":id,"x":30,"y":40,"capture":true})),
        ("type", json!({"id":id,"text":"hello","capture":true})),
        ("key", json!({"id":id,"key":"Return","capture":true})),
        ("scroll", json!({"id":id,"x":30,"y":40,"dx":0,"dy":3,"capture":true})),
    ]
}

fn is_input(tool: &str) -> bool {
    !matches!(tool, "capture_window" | "capture" | "zoom")
}

#[test]
fn a_capture_of_a_window_the_thread_opened_shows_on_its_act_whichever_tool_took_it() {
    let (fulcrum, mut viewing) = at_work();
    let mut shown = Vec::new();
    for (at, (tool, arguments)) in capture_calls(OWN).into_iter().enumerate() {
        paint(&fulcrum, OWN, 20 + at as u8);
        let title = format!("crowbar_{tool}");
        let working = [viewing.act(tool, "other", &title, "working")];
        viewing.tell(working);
        let capture = viewing.capture(tool, &arguments);
        viewing.report(tool, &title, said(&capture));
        let echo = [viewing.images(None, tool, vec![returned(&png(9, 50, 50))])];
        viewing.tell(echo);
        let act = viewing.next_with_pictures();
        assert_eq!((&act["event"], &act["state"]), (&json!("act"), &json!("done")));
        if is_input(tool) {
            assert_eq!(act["kind"], "input");
        } else {
            let audit: Value = serde_json::from_str(act["detail"].as_str().unwrap()).unwrap();
            assert_eq!((&audit["kind"], &audit["target"]), (&json!("window"), &json!(OWN)));
        }
        viewing.shows(&act, &[&capture]);
        shown.push((act["act"].clone(), act["viewed_images"].clone()));
    }
    paint(&fulcrum, OWN, 60);
    let waited = viewing.wait_and_capture(None);
    let act = viewing.next_with_pictures();
    assert_eq!((&act["event"], &act["kind"]), (&json!("act"), &json!("input")));
    viewing.shows(&act, &[&waited]);
    shown.push((act["act"].clone(), act["viewed_images"].clone()));
    let resumed = viewing.resume();
    let acts = resumed["turns"][0]["acts"].as_array().unwrap();
    for (act, images) in &shown {
        let kept = acts.iter().find(|kept| &kept["act"] == act).unwrap();
        assert_eq!(&kept["viewed_images"], images);
    }
    assert_eq!(viewing.count("viewed_images"), shown.len() as i64);
    assert_eq!(viewing.count("act_images"), shown.len() as i64);
    assert_eq!(viewing.files().len(), 2 * shown.len());
    viewing.no_picture_in_the_record();
}

#[test]
fn a_capture_of_anything_the_thread_did_not_open_leaves_no_picture_even_when_allowed() {
    type Arrange = fn(&FakeShareFulcrum, &str);
    let windows: [(&str, Arrange); 4] = [
        ("the person's", |fulcrum, _| {
            list_windows(fulcrum, &[listed(OWN, None)]);
        }),
        ("another thread's", |fulcrum, _| {
            list_windows(fulcrum, &[listed(OWN, Some("another-thread"))]);
        }),
        ("one Fulcrum did not list", |fulcrum, thread| {
            list_windows(fulcrum, &[listed("0x70", Some(thread)), listed("0x17", Some(thread))]);
        }),
        ("one listed for no thread by name", |fulcrum, _| {
            list_windows(fulcrum, &[listed(OWN, Some(""))]);
        }),
    ];
    for (whose, arrange) in windows {
        let dir = TempDir::new();
        let fulcrum = shared_desktop(&dir);
        let mut viewing = Viewing::over(
            dir,
            full_capabilities(),
            Some(&fulcrum),
            &json!({"op":"send","text":"Look around"}),
        );
        let thread = viewing.thread.clone();
        arrange(&fulcrum, &thread);
        fulcrum.set_window_capture(OWN, window(OWN));
        fulcrum.grant_visual(&thread, "window", OWN, "allowance");
        fulcrum.grant_use(&thread, OWN, "allowance");
        for (at, (tool, arguments)) in capture_calls(OWN).into_iter().enumerate() {
            paint(&fulcrum, OWN, 20 + at as u8);
            let capture = viewing.capture(tool, &arguments);
            assert_eq!(
                pixels(&capture).width(),
                if tool == "zoom" { 100 } else { SIZE.0 },
                "{whose}"
            );
            viewing.report(tool, &format!("crowbar_{tool}"), said(&capture));
        }
        viewing.nothing_kept();
        viewing.begin_turn(2);
        viewing.nothing_kept();
        viewing.no_picture_in_the_record();
    }
}

#[test]
fn a_display_leaves_no_picture_even_when_only_the_threads_windows_are_on_it() {
    let (fulcrum, mut viewing) = at_work();
    let thread = viewing.thread.clone();
    list_windows(&fulcrum, &[listed(OWN, Some(&thread)), listed(DISPLAY, Some(&thread))]);
    fulcrum.grant_visual(&thread, "display", DISPLAY, "allowance");
    let capture = viewing.capture("capture_display", &json!({"name":DISPLAY}));
    viewing.report("display", "crowbar_capture_display", said(&capture));
    viewing.nothing_kept();
}

#[test]
fn a_window_seen_only_through_the_new_threads_share_leaves_no_picture() {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    fulcrum.grant_visual("pending:new", "window", PERSONS, "allowance");
    let send = json!({"op":"send","text":"What is this?","shares":[
        {"kind":"window","scope":"allowance","target":PERSONS,"share_thread":"pending:new"}]});
    let mut viewing = Viewing::over(dir, full_capabilities(), Some(&fulcrum), &send);
    list_windows(&fulcrum, &[listed(PERSONS, Some(&viewing.thread))]);
    let capture = viewing.capture("capture_window", &json!({"id":PERSONS,"fresh":true}));
    viewing.report("call", "crowbar_capture_window", said(&capture));
    viewing.nothing_kept();
}

#[test]
fn an_unchanged_window_adds_nothing_and_the_same_picture_again_is_the_same_one() {
    let (_fulcrum, mut viewing) = at_work();
    let first = viewing.capture("capture_window", &json!({"id":OWN}));
    viewing.report("first", "crowbar_capture_window", said(&first));
    let shown = viewing.next_with_pictures()["viewed_images"].clone();

    let unchanged = viewing.capture("capture_window", &json!({"id":OWN}));
    assert!(unchanged["image"].is_null(), "{unchanged}");
    viewing.report("unchanged", "crowbar_capture_window", said(&unchanged));

    let again = viewing.capture("capture_window", &json!({"id":OWN,"fresh":true}));
    assert_eq!(again["image"], first["image"]);
    viewing.report("again", "crowbar_capture_window", said(&again));
    let act = viewing.next_with_pictures();
    assert_eq!(act["viewed_images"], shown);
    assert_eq!((viewing.count("viewed_images"), viewing.count("act_images")), (1, 2));
    assert_eq!(viewing.files().len(), 2);
    let resumed = viewing.resume();
    let pictures: Vec<_> = resumed["turns"][0]["acts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|act| act.get("viewed_images").is_some())
        .collect();
    assert_eq!(pictures, [true, false, true]);
}

#[test]
fn a_cancelled_capture_leaves_no_picture() {
    let (_fulcrum, mut viewing) = at_work();
    for (peer, (tool, arguments)) in (71..).zip([
        ("capture_window", json!({"id":OWN})),
        ("click", json!({"id":OWN,"x":30,"y":40,"capture":true})),
    ]) {
        let call = viewing.tool(None, tool, &arguments);
        let started = viewing.svc.handle_request(peer, false, true, &call, &mut viewing.log);
        assert!(started.reply.is_none(), "{:?}", started.reply);
    }
    let thread = viewing.thread.clone();
    assert_eq!(viewing.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    let mut answered = 0;
    while answered < 2 {
        let effects = wait_capture(&mut viewing.svc, &mut viewing.log);
        viewing.hear(&effects.broadcasts);
        for reply in effects.replies {
            assert_eq!(reply.message["ok"], false, "{}", reply.message);
            answered += 1;
        }
    }
    viewing.report("late", "crowbar_capture_window", None);
    viewing.finish(1, TurnOutcome::Stopped);
    let sent = viewing.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    viewing.nothing_kept();
}

#[test]
fn a_subagents_capture_shows_on_its_own_act() {
    let (fulcrum, mut viewing) = at_work();
    viewing.handle.register_subagent(HELPER, None);
    let working = [HarnessEvent::SubagentUpdated {
        thread_id: viewing.thread.clone(),
        harness_subagent_id: HELPER.into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        from_launcher: false,
    }];
    viewing.tell(working);
    let arguments = json!({"id":OWN,"fresh":true});

    paint(&fulcrum, OWN, 1);
    let named = viewing.capture_by(Some(HELPER), "capture_window", &arguments);
    viewing.helper_report("named", said(&named));
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "subagent-act");
    viewing.shows(&act, &[&named]);

    let zoomed = json!({"id":OWN,"x":10,"y":10,"width":100,"height":80});
    let zoomed = viewing.capture_by(Some(HELPER), "zoom", &zoomed);
    viewing.helper_report("zoomed", None);
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "subagent-act");
    viewing.shows(&act, &[&zoomed]);

    paint(&fulcrum, OWN, 2);
    let click = json!({"id":OWN,"x":30,"y":40,"capture":true});
    let clicked = viewing.capture_by(Some(HELPER), "click", &click);
    let act = viewing.next_with_pictures();
    assert_eq!((&act["event"], &act["kind"]), (&json!("subagent-act"), &json!("input")));
    viewing.shows(&act, &[&clicked]);

    paint(&fulcrum, OWN, 5);
    let waited = viewing.wait_and_capture(Some(HELPER));
    let act = viewing.next_with_pictures();
    assert_eq!((&act["event"], &act["kind"]), (&json!("subagent-act"), &json!("input")));
    viewing.shows(&act, &[&waited]);

    paint(&fulcrum, OWN, 3);
    let unsigned = viewing.capture("capture_window", &arguments);
    viewing.helper_report("unsigned", said(&unsigned));
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "subagent-act");
    viewing.shows(&act, &[&unsigned]);

    paint(&fulcrum, OWN, 4);
    let quoted = viewing.capture_by(Some(HELPER), "capture_window", &arguments);
    viewing.report("quoting", "Ask the helper", said(&quoted));
    viewing.helper_report("quoted", None);
    let done = [HarnessEvent::SubagentUpdated {
        thread_id: viewing.thread.clone(),
        harness_subagent_id: HELPER.into(),
        title: None,
        state: Some("done".into()),
        error: None,
        from_launcher: false,
    }];
    viewing.tell(done);
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "subagent-act");
    viewing.shows(&act, &[&quoted]);
    assert_eq!(viewing.count("act_images WHERE act_id IS NOT NULL"), 0);
}

#[test]
fn captures_whose_acts_cannot_be_told_apart_go_to_those_acts_in_order_when_the_turn_ends() {
    let (fulcrum, mut viewing) = at_work();
    let mut captures = Vec::new();
    for seed in [1, 2, 3] {
        paint(&fulcrum, OWN, seed);
        captures.push(viewing.capture("capture_window", &json!({"id":OWN})));
    }
    let texts: Vec<_> = captures.iter().filter_map(said).collect();
    let wrapped = texts.join(" Then: ");
    for call in ["one", "two"] {
        viewing.report(call, "crowbar_capture_window", Some(&wrapped));
    }
    let failed = [viewing.act("three", "other", "crowbar_capture_window", "failed")];
    viewing.tell(failed);
    assert!(viewing.told.is_empty());
    viewing.finish(1, TurnOutcome::Done);
    let (first, second) = (viewing.next_with_pictures(), viewing.next_with_pictures());
    viewing.shows(&first, &[&captures[0], &captures[1]]);
    viewing.shows(&second, &[&captures[2]]);
    let resumed = viewing.resume();
    let acts = &resumed["turns"][0]["acts"];
    assert_eq!(acts[0]["viewed_images"], first["viewed_images"]);
    assert_eq!(acts[1]["viewed_images"], second["viewed_images"]);
    assert!(acts[2].get("viewed_images").is_none());
}

#[test]
fn a_turn_a_message_ends_gives_its_captures_to_its_acts_too() {
    let (fulcrum, mut viewing) = at_work();
    viewing.wake_by_helper();
    let mut captures = Vec::new();
    for seed in [1, 2] {
        paint(&fulcrum, OWN, seed);
        captures.push(viewing.capture("capture_window", &json!({"id":OWN})));
    }
    let both: Vec<_> = captures.iter().filter_map(said).collect();
    viewing.report("both", "execute", Some(&both.join(" Then: ")));
    assert!(viewing.told.is_empty());
    let thread = viewing.thread.clone();
    let sent = viewing.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
    assert_eq!(sent["turn"], 3, "{sent}");
    let act = viewing.next_with_pictures();
    assert_eq!(act["turn"], 2);
    viewing.shows(&act, &[&captures[0], &captures[1]]);
}

#[test]
fn a_capture_left_over_takes_no_act_from_another() {
    let (fulcrum, mut viewing) = at_work();
    paint(&fulcrum, OWN, 1);
    let kept = viewing.capture("capture_window", &json!({"id":OWN}));
    viewing.report("kept", "crowbar_capture_window", said(&kept));
    viewing.report("echo", "Read the log", said(&kept));
    paint(&fulcrum, OWN, 2);
    viewing.capture("capture_window", &json!({"id":OWN}));
    let failed = [viewing.act("lost", "other", "crowbar_capture_window", "failed")];
    viewing.tell(failed);
    viewing.finish(1, TurnOutcome::Done);
    let act = viewing.next_with_pictures();
    viewing.shows(&act, &[&kept]);
    let thread = viewing.thread.clone();
    let sent = viewing.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    viewing.see("canary", vec![returned(&png(200, 24, 24))]);
    assert_eq!(viewing.count("viewed_images"), 2);
    let resumed = viewing.resume();
    assert_eq!(resumed["turns"][0]["acts"][0]["viewed_images"], act["viewed_images"]);
}

#[test]
fn a_capture_left_over_is_not_shown_on_an_act_that_captured_something_else() {
    for unchanged in [false, true] {
        let (fulcrum, mut viewing) = at_work();
        let thread = viewing.thread.clone();
        let mut kept = 0;
        let window = if unchanged {
            let capture = viewing.capture("capture_window", &json!({"id":OWN}));
            viewing.report("seen", "crowbar_capture_window", said(&capture));
            viewing.next_with_pictures();
            kept = 1;
            OWN
        } else {
            fulcrum.grant_visual(&thread, "window", PERSONS, "allowance");
            PERSONS
        };
        let other = viewing.capture("capture_window", &json!({"id":window}));
        assert_eq!(other.get("image").is_none(), unchanged, "{other}");
        viewing.report("other", "crowbar_capture_window", said(&other));
        paint(&fulcrum, OWN, 2);
        viewing.capture("capture_window", &json!({"id":OWN}));
        let working = [viewing.act("left", "other", "crowbar_capture_window", "working")];
        viewing.tell(working);
        viewing.finish(1, TurnOutcome::Stopped);
        let sent = viewing.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
        assert_eq!(sent["turn"], 2, "{sent}");
        viewing.see("canary", vec![returned(&png(200, 24, 24))]);
        assert_eq!(viewing.count("act_images"), kept + 1, "unchanged: {unchanged}");
    }
}

#[test]
fn a_capture_after_an_inputs_own_shows_at_once_though_its_act_says_nothing() {
    let (fulcrum, mut viewing) = at_work();
    for seed in [1, 2] {
        paint(&fulcrum, OWN, seed);
        let clicked = viewing.capture("click", &json!({"id":OWN,"x":30,"y":40,"capture":true}));
        let act = viewing.next_with_pictures();
        viewing.shows(&act, &[&clicked]);
        paint(&fulcrum, OWN, seed + 10);
        let capture = viewing.capture("capture_window", &json!({"id":OWN}));
        viewing.report(&format!("silent-{seed}"), "crowbar_capture_window", None);
        let act = viewing.next_with_pictures();
        assert_eq!(act["kind"], "other");
        viewing.shows(&act, &[&capture]);
    }
}

#[test]
fn silent_acts_of_two_agents_each_show_their_own_capture_in_any_order() {
    for helper_first in [true, false] {
        for lost in [None, Some(HELPER)] {
            let (fulcrum, mut viewing) = at_work();
            viewing.handle.register_subagent(HELPER, None);
            let working = [HarnessEvent::SubagentUpdated {
                thread_id: viewing.thread.clone(),
                harness_subagent_id: HELPER.into(),
                title: Some("Helper".into()),
                state: Some("working".into()),
                error: None,
                from_launcher: false,
            }];
            viewing.tell(working);
            let arguments = json!({"id":OWN,"fresh":true});
            let mut captures = Vec::new();
            for (seed, agent) in [(1, lost), (2, None), (3, Some(HELPER))] {
                paint(&fulcrum, OWN, seed);
                captures.push(viewing.capture_by(agent, "capture_window", &arguments));
            }
            if lost.is_none() {
                viewing.report("first", "crowbar_capture_window", said(&captures[0]));
                let act = viewing.next_with_pictures();
                viewing.shows(&act, &[&captures[0]]);
            }
            for helper in [helper_first, !helper_first] {
                if helper {
                    let last = lost.map(|_| "lost").into_iter().chain(["helper"]);
                    for (call, capture) in last.zip(if lost.is_some() { vec![0, 2] } else { vec![2] }) {
                        viewing.helper_report(call, None);
                        let act = viewing.next_with_pictures();
                        assert_eq!(act["event"], "subagent-act");
                        viewing.shows(&act, &[&captures[capture]]);
                    }
                } else {
                    viewing.report("main", "crowbar_capture_window", None);
                    let act = viewing.next_with_pictures();
                    assert_eq!(act["event"], "act");
                    viewing.shows(&act, &[&captures[1]]);
                }
            }
        }
    }
}

#[test]
fn an_act_that_failed_to_capture_costs_no_other_agents_act_its_picture() {
    let (fulcrum, mut viewing) = at_work();
    viewing.handle.register_subagent(HELPER, None);
    let helper = |viewing: &Viewing, state: &str| HarnessEvent::SubagentUpdated {
        thread_id: viewing.thread.clone(),
        harness_subagent_id: HELPER.into(),
        title: Some("Helper".into()),
        state: Some(state.into()),
        error: None,
        from_launcher: false,
    };
    let working = [helper(&viewing, "working")];
    viewing.tell(working);
    let arguments = json!({"id":OWN,"fresh":true});
    let main = viewing.capture("capture_window", &arguments);
    viewing.helper_report("failed", None);
    paint(&fulcrum, OWN, 9);
    let helpers = viewing.capture_by(Some(HELPER), "capture_window", &arguments);
    viewing.report("main", "crowbar_capture_window", None);
    assert_eq!(viewing.svc.waiting_captures_for_test(), 2);
    viewing.helper_report("helper", None);
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "subagent-act");
    viewing.shows(&act, &[&helpers]);
    viewing.finish(1, TurnOutcome::Done);
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "act");
    viewing.shows(&act, &[&main]);
}

#[test]
fn a_subagents_last_act_can_come_after_its_end_and_a_harness_that_exits_leaves_nothing_waiting() {
    for exits in [false, true] {
        let (_fulcrum, mut viewing) = at_work();
        viewing.handle.register_subagent(HELPER, None);
        let helper = |viewing: &Viewing, state: &str| HarnessEvent::SubagentUpdated {
            thread_id: viewing.thread.clone(),
            harness_subagent_id: HELPER.into(),
            title: Some("Helper".into()),
            state: Some(state.into()),
            error: None,
            from_launcher: false,
        };
        let working = [helper(&viewing, "working")];
        viewing.tell(working);
        let capture = viewing.capture_by(Some(HELPER), "capture_window", &json!({"id":OWN}));
        let done = [helper(&viewing, "done")];
        viewing.tell(done);
        assert_eq!(viewing.svc.waiting_captures_for_test(), 1);
        if exits {
            viewing.tell([HarnessEvent::Exited]);
            assert_eq!(viewing.count("viewed_images"), 0);
        } else {
            viewing.helper_report("look", None);
            let act = viewing.next_with_pictures();
            assert_eq!(act["event"], "subagent-act");
            viewing.shows(&act, &[&capture]);
        }
        assert_eq!(viewing.svc.waiting_captures_for_test(), 0);
    }
}

#[test]
fn archiving_a_thread_at_work_drops_the_capture_that_waits_for_its_act() {
    let (_fulcrum, mut viewing) = at_work();
    viewing.capture("capture_window", &json!({"id":OWN}));
    let working = [viewing.act("look", "other", "crowbar_capture_window", "working")];
    viewing.tell(working);
    assert_eq!(viewing.svc.waiting_captures_for_test(), 1);
    let thread = viewing.thread.clone();
    let reply = viewing.ask(&json!({"op":"archive","thread":thread,"archived":true}));
    assert_eq!(reply["reply"], "closing", "{reply}");
    assert_eq!(viewing.svc.waiting_captures_for_test(), 1);
    let reply = viewing.ask(&json!({"op":"answer-closing","thread":thread,"revision":reply["revision"],"end":true}));
    assert_eq!(reply["reply"], "archived", "{reply}");
    assert_eq!(viewing.svc.waiting_captures_for_test(), 0);
    assert_eq!(viewing.count("viewed_images"), 0);
}

#[test]
fn a_turn_ended_by_the_next_message_leaves_no_capture_waiting() {
    let (_fulcrum, mut viewing) = at_work();
    viewing.wake_by_helper();
    viewing.capture("capture_window", &json!({"id":OWN}));
    assert_eq!(viewing.svc.waiting_captures_for_test(), 1);
    let thread = viewing.thread.clone();
    let sent = viewing.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
    assert_eq!(sent["turn"], 3, "{sent}");
    assert_eq!(viewing.svc.waiting_captures_for_test(), 0);
}

#[test]
fn a_harness_cannot_take_back_or_replace_a_capture_lever_made_itself() {
    let (_fulcrum, mut viewing) = at_work();
    let capture = viewing.capture("capture_window", &json!({"id":OWN}));
    viewing.report("look", "crowbar_capture_window", said(&capture));
    let act = viewing.next_with_pictures();
    viewing.shows(&act, &[&capture]);
    for images in [Vec::new(), vec![returned(&png(9, 60, 40))]] {
        let later = [viewing.images(None, "look", images)];
        viewing.tell(later);
    }
    viewing.view("after", vec![returned(&png(4, 24, 24))]);
    viewing.next_with_pictures();
    let resumed = viewing.resume();
    let acts = resumed["turns"][0]["acts"].as_array().unwrap();
    let act = acts.iter().find(|each| each["act"] == act["act"]).unwrap().clone();
    viewing.shows(&act, &[&capture]);
}

#[test]
fn an_owned_capture_is_no_share_but_the_same_picture_shared_stays_one() {
    let (fulcrum, mut viewing) = at_work();
    let own = viewing.capture("capture_window", &json!({"id":OWN}));
    viewing.report("own", "crowbar_capture_window", said(&own));
    viewing.next_with_pictures();
    let code = [
        viewing.act("code", "other", "execute", "done"),
        viewing.images(None, "code", vec![returned(&png(3, 60, 40))]),
    ];
    viewing.tell(code);
    assert_eq!(viewing.next_with_pictures()["viewed_images"][0]["width"], 60);
    assert_eq!(viewing.count("viewed_images"), 2);

    let thread = viewing.thread.clone();
    viewing.finish(1, TurnOutcome::Done);
    fulcrum.grant_visual(&thread, "window", OWN, "allowance");
    let send = json!({"op":"send","thread":thread,"text":"And this?","shares":[
        {"kind":"window","scope":"allowance","target":OWN}]});
    paint(&fulcrum, OWN, 90);
    let (sent, ..) = request_with_capture(&mut viewing.svc, 9, false, false, &send, &mut viewing.log);
    assert_eq!(sent.unwrap()["turn"], 2);
    let attached = viewing
        .handle
        .take_calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            RecordedCall::SendPrompt { images, .. } => images.into_iter().next(),
            _ => None,
        })
        .unwrap();
    let bytes = STANDARD.decode(&attached.data_base64).unwrap();
    viewing.view("shared", vec![returned(&bytes)]);
    viewing.see("canary", vec![returned(&png(201, 24, 24))]);
    assert_eq!(viewing.count("viewed_images"), 3);

    let own = viewing.capture("capture_window", &json!({"id":OWN,"fresh":true}));
    assert_eq!(own["image"]["data"], attached.data_base64);
    viewing.report("own-again", "crowbar_capture_window", said(&own));
    let act = viewing.next_with_pictures();
    viewing.shows(&act, &[&own]);
    viewing.view("echo", vec![returned(&bytes)]);
    viewing.see("canary-2", vec![returned(&png(202, 24, 24))]);
    assert_eq!(viewing.count("act_images"), 5);
}

#[test]
fn an_answered_card_keeps_the_capture_only_when_the_window_is_now_the_threads() {
    for owned in [true, false] {
        for (tool, arguments) in [
            ("capture_window", json!({"id":PERSONS})),
            ("zoom", json!({"id":PERSONS,"x":10,"y":10,"width":100,"height":80})),
            ("click", json!({"id":PERSONS,"x":30,"y":40,"capture":true})),
        ] {
            let (fulcrum, mut viewing) = at_work();
            let thread = viewing.thread.clone();
            viewing.ask(&json!({"op":"hello","surface":true}));
            if tool != "capture_window" {
                fulcrum.set_owner(PERSONS, &thread);
                viewing.capture("capture_window", &json!({"id":PERSONS}));
                viewing.report("before", "crowbar_capture_window", None);
                viewing.next_with_pictures();
                fulcrum.set_owner(PERSONS, "another-thread");
            }
            let before = viewing.count("act_images");
            paint(&fulcrum, PERSONS, 60);
            let call = viewing.tool(None, tool, &arguments);
            let (reply, asked, _) = request_with_capture(&mut viewing.svc, 70, false, true, &call, &mut viewing.log);
            assert!(reply.is_none(), "{tool} {reply:?}");
            let card = asked
                .iter()
                .find(|event| event.message["event"] == "share-request")
                .unwrap_or_else(|| panic!("no card for {tool}"));
            let request = card.message["request"].clone();
            if owned {
                fulcrum.set_owner(PERSONS, &thread);
            } else {
                fulcrum.grant_visual(&thread, "window", PERSONS, "allowance");
                fulcrum.grant_use(&thread, PERSONS, "allowance");
            }
            let answer = json!({"op":"answer-share","thread":thread,"request":request,"answer":"allowance"});
            let (_, told, replies) = request_with_capture(&mut viewing.svc, 9, false, false, &answer, &mut viewing.log);
            viewing.hear(&told);
            let capture = replies
                .into_iter()
                .find(|reply| reply.peer_id == 70)
                .map_or_else(|| viewing.reply_to(70), |reply| reply.message);
            assert_eq!(capture["ok"], true, "{tool} {capture}");
            viewing.report("call", &format!("crowbar_{tool}"), said(&capture));
            if owned {
                let act = viewing.next_with_pictures();
                viewing.shows(&act, &[&capture]);
            } else {
                viewing.see("canary", vec![returned(&png(200, 24, 24))]);
                assert_eq!(viewing.count("act_images"), before + 1, "{tool}");
            }
        }
    }
}

#[test]
fn deleting_the_thread_forgets_its_captures_shown_waiting_or_on_their_way() {
    let (fulcrum, mut viewing) = at_work();
    let shown = viewing.capture("capture_window", &json!({"id":OWN}));
    viewing.report("shown", "crowbar_capture_window", said(&shown));
    viewing.next_with_pictures();
    assert_eq!(viewing.files().len(), 2);
    let thread = viewing.thread.clone();
    let folder = viewing.folder();
    paint(&fulcrum, OWN, 5);
    viewing.capture("capture_window", &json!({"id":OWN}));
    paint(&fulcrum, OWN, 6);
    viewing.capture("click", &json!({"id":OWN,"x":30,"y":40,"capture":true}));
    viewing.finish(1, TurnOutcome::Done);
    let asked = viewing.ask(&json!({"op":"delete","thread":thread}));
    assert_eq!(asked["reply"], "closing", "{asked}");
    let end = json!({"op":"answer-closing","thread":thread,"revision":asked["revision"],"end":true});
    let pending = viewing.svc.handle_request(9, false, false, &end, &mut viewing.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    let gone = [HarnessEvent::SessionDeleted {
        thread_id: thread,
        result: Ok(()),
    }];
    viewing.tell(gone);
    assert!(!folder.exists());
    viewing.told.clear();
    viewing.begin_another("second");
    viewing.see("canary", vec![returned(&png(200, 24, 24))]);
    assert!(!folder.parent().unwrap().exists());
    assert_eq!((viewing.count("viewed_images"), viewing.count("act_images")), (1, 1));
    viewing.no_picture_in_the_record();
}
