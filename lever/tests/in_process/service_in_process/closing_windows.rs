use super::idle_windows::{Desk, NOW};
use super::*;
use serde_json::Value;
use std::time::Instant;

const TELL_AFTER: Duration = Duration::from_millis(80);
const GONE_FOR: Duration = Duration::from_millis(40);
const LONG: Duration = Duration::from_secs(600);
const PATIENCE: Duration = Duration::from_secs(20);

const DRAWER: u64 = 1;
const ELSEWHERE: u64 = 9;

type Shown<'a> = (&'a str, u32, &'a str);
const NOTES: Shown = ("0x1", 1, "notes.txt — Editor");
const LEFT: Shown = ("0x7", 0, "Page");
const PROMPT: Shown = ("0x9", 0, "Save changes?");
const HERE: Shown = ("0x9", 1, "Save changes?");

impl Desk {
    fn with(manager: u32, windows: &[Shown]) -> Self {
        let mut desk = Self::start(manager);
        desk.svc.set_idle_windows_timeout_for_test(LONG);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
        desk.finish();
        desk.handle.take_calls();
        desk.has(windows);
        desk
    }

    fn has(&mut self, windows: &[Shown]) {
        let mine = self.thread.clone();
        let windows: Vec<_> = windows.iter().map(|window| (*window, mine.as_str())).collect();
        self.has_of(&windows);
    }

    fn has_of(&mut self, windows: &[(Shown, &str)]) {
        self.opens_untold(windows);
        self.tool(&self.busy.clone(), "desktop_context", json!({}));
    }

    fn opens_untold(&mut self, windows: &[(Shown, &str)]) {
        let windows: Vec<Value> = windows
            .iter()
            .map(|((id, workspace, title), thread)| {
                json!({ "id": id, "app_id": "org.example.Editor", "title": title, "workspace": workspace,
                    "display": (*workspace != 0).then_some("DP-1"), "thread": thread,
                    "rect": { "x": 0, "y": 0, "width": 800, "height": 600 } })
            })
            .collect();
        self.fulcrum.set_snapshot(json!({
            "reply": "snapshot", "workspace": 1, "active": null, "locked": false, "pointer_display": "DP-1",
            "windows": windows,
            "displays": [{ "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }]
        }));
    }

    #[track_caller]
    fn until<T>(&mut self, what: &str, mut look: impl FnMut(&mut Self) -> Option<T>) -> T {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look(self) {
                return found;
            }
            assert!(Instant::now() < until, "never came: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn asks(&mut self, peer: u64, request: Value) -> Value {
        let outcome = self.svc.handle_request(peer, true, false, &request, &mut self.log);
        if let Some(reply) = outcome.reply {
            return reply;
        }
        self.until(&format!("a reply to {request}"), |desk| desk.wakes(peer).pop())
    }

    fn wakes(&mut self, peer: u64) -> Vec<Value> {
        let of_peer = self.replies().into_iter().filter(|(to, _)| *to == peer);
        of_peer.map(|(_, reply)| reply).collect()
    }

    fn replies(&mut self) -> Vec<(u64, Value)> {
        let mut replies = self.svc.on_wake(&mut self.log).replies;
        let calls = self.handle.take_calls();
        if calls.iter().any(|call| matches!(call, RecordedCall::Spawn { .. })) {
            self.handle.push_event(HarnessEvent::Initialized);
            replies.extend(self.svc.on_harness_readable(&mut self.log).replies);
        }
        let deletes = |call: &RecordedCall| matches!(call, RecordedCall::DeleteSession { .. });
        if calls.iter().any(deletes) {
            self.handle.push_event(HarnessEvent::SessionDeleted {
                thread_id: self.thread.clone(),
                result: Ok(()),
            });
            replies.extend(self.svc.on_harness_readable(&mut self.log).replies);
        }
        replies
            .into_iter()
            .map(|reply| (reply.peer_id, reply.message))
            .collect()
    }

    fn end(&mut self, op: &str) -> Value {
        self.asks(DRAWER, json!({ "op": op, "thread": self.thread }))
    }

    fn answer(&mut self, end: bool) -> Value {
        let shown = self.closing();
        self.answer_to(DRAWER, &shown, end)
    }

    fn answer_to(&mut self, peer: u64, shown: &Value, end: bool) -> Value {
        self.asks(
            peer,
            json!({ "op": "answer-closing", "thread": self.thread, "revision": shown["revision"], "end": end }),
        )
    }

    #[track_caller]
    fn ends_with(&mut self, reply: &str) -> Value {
        let said = self.until(reply, |desk| Some(desk.wakes(DRAWER)).filter(|said| !said.is_empty()));
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(said[0]["reply"], reply, "{said:?}");
        said[0].clone()
    }

    #[track_caller]
    fn shows(&mut self, windows: &[&str], paused: bool) -> Value {
        self.until(&format!("{windows:?} paused={paused}"), |desk| {
            assert_eq!(desk.wakes(DRAWER), [] as [Value; 0]);
            let closing = desk.closing();
            let named = closing["windows"].as_array()? == windows;
            (named && closing["paused"].as_bool().unwrap_or_default() == paused).then_some(closing)
        })
    }

    #[track_caller]
    fn asks_to_close(&mut self, windows: &[(&str, &[&str])]) {
        let mut wanted: Vec<_> = windows
            .iter()
            .map(|(thread, ids)| ((*thread).to_owned(), ids.iter().map(|&id| id.to_owned()).collect()))
            .collect();
        wanted.sort();
        let mut asked = Vec::new();
        self.until(&format!("{wanted:?} are asked"), |desk| {
            asked.extend(desk.asked_first());
            (asked.len() >= wanted.len()).then_some(())
        });
        asked.sort();
        assert_eq!(asked, wanted);
    }

    fn asked_first(&self) -> Vec<(String, Vec<String>)> {
        let asked = std::mem::take(&mut self.fulcrum.state.lock().unwrap().asked_before_the_end);
        let mut asked: Vec<_> = asked
            .into_iter()
            .map(|(thread, windows)| (thread, windows.lines().map(str::to_owned).collect()))
            .collect();
        asked.sort();
        asked
    }

    fn row(&mut self, thread: &str) -> Option<Value> {
        let list = self.asks(ELSEWHERE, json!({ "op": "list", "archived": true }));
        let threads = list["threads"].as_array().unwrap();
        threads.iter().find(|row| row["thread"] == thread).cloned()
    }

    fn closing(&mut self) -> Value {
        let row = self.row(&self.thread.clone()).expect("the thread is kept");
        assert_eq!(row["archived"], false, "{row}");
        row["closing"].clone()
    }

    fn runs_for(&mut self, time: Duration) -> Vec<Value> {
        let until = Instant::now() + time;
        let mut said = Vec::new();
        while Instant::now() < until {
            said.extend(self.wakes(DRAWER));
            std::thread::sleep(Duration::from_millis(2));
        }
        said
    }

    fn ended(&self) -> bool {
        let state = self.fulcrum.state.lock().unwrap();
        state.revoked_threads.contains(&self.thread)
    }

    #[track_caller]
    fn comes_to_its_end(&mut self) {
        self.until("the end of the thread's processes", |desk| desk.ended().then_some(()));
    }

    #[track_caller]
    fn is_kept(&mut self) {
        assert!(!self.ended(), "nothing of the thread ended");
        self.closing();
    }

    fn waits(&mut self, op: &str) -> Value {
        let reply = self.end(op);
        assert_eq!(reply["reply"], "closing", "{reply}");
        assert_eq!(reply["thread"], self.thread);
        reply
    }
}

const NAMED: &str = "Workspace 1: Editor — notes.txt";
const TODO: Shown = ("0x2", 3, "todo.txt — Editor");

#[test]
fn a_window_on_the_persons_workspace_closes_before_its_thread_is_put_away() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
        let reply = desk.waits(op);
        assert_eq!(reply["windows"], json!([NAMED]), "{reply}");
        assert_eq!((&reply["count"], &reply["asked"]), (&json!(1), &json!(true)));
        assert_eq!(reply["end"], op);
        let mine = desk.thread.clone();
        assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
        desk.asks_to_close(&[(&mine, &["0x1"])]);
        desk.is_kept();

        desk.has(&[LEFT]);
        assert_eq!(desk.ends_with(done)["thread"], mine);
        desk.comes_to_its_end();
        let row = desk.row(&mine);
        assert_eq!(row.is_some_and(|row| row["archived"] == true), op == "archive");
    }
}

#[test]
fn a_thread_with_no_window_on_the_persons_workspace_ends_at_once() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        for windows in [&[LEFT][..], &[]] {
            let mut desk = Desk::with(NOW, windows);
            assert_eq!(desk.end(op)["reply"], done);
            desk.comes_to_its_end();
            assert!(desk.asked_first().is_empty());
        }
    }
}

#[test]
fn a_window_that_stays_is_named_in_the_list_until_the_person_keeps_the_thread() {
    let mut desk = Desk::with(NOW, &[NOTES, TODO]);
    desk.svc.set_closing_times_for_test(LONG, GONE_FOR);
    desk.waits("archive");
    assert_eq!(
        desk.closing(),
        Value::Null,
        "windows that close at once are not mentioned"
    );
    desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
    let wait = desk.svc.poll_timeout_ms();
    assert!((0..=TELL_AFTER.as_millis() as i32 + 1).contains(&wait), "{wait}");
    let both = desk.shows(&[NAMED, "Workspace 3: Editor — todo.txt"], false);
    assert_eq!(
        (&both["end"], &both["count"], &both["asked"]),
        (&json!("archive"), &json!(2), &json!(true))
    );

    desk.has(&[NOTES]);
    let shown = desk.shows(&[NAMED], false);
    let kept = desk.answer_to(DRAWER, &shown, false);
    assert_eq!((&kept["reply"], &kept["thread"]), (&json!("kept"), &json!(desk.thread)));
    assert_eq!(desk.closing(), Value::Null);
    desk.has(&[]);
    assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
    desk.is_kept();
    let late = desk.answer_to(DRAWER, &shown, true);
    assert_eq!(
        (&late["code"], &late["thread"]),
        (&json!("refused"), &json!(desk.thread))
    );
    desk.is_kept();
}

#[test]
fn the_person_can_end_a_window_that_does_not_answer() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits(op);
        let shown = desk.shows(&[NAMED], false);
        assert_eq!(desk.answer_to(DRAWER, &shown, true)["reply"], done);
        desk.comes_to_its_end();
        assert_eq!(desk.runs_for(2 * GONE_FOR), [] as [Value; 0]);
    }
}

#[test]
fn an_answer_ends_only_the_windows_the_person_was_shown() {
    for windows in [&[NOTES][..], &[]] {
        for told in [true, false] {
            for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
                let mut desk = Desk::with(NOW, &[NOTES]);
                desk.waits(op);
                desk.has(&[NOTES, PROMPT]);
                desk.wakes(DRAWER);
                desk.has(&[NOTES]);
                desk.shows(&[NAMED], true);
                desk.has(windows);
                let names = &[NAMED][..windows.len()];
                let shown = desk.shows(names, true);
                desk.asked_first();

                let mine = desk.thread.clone();
                let opened: Vec<_> = windows.iter().chain(&[TODO]).map(|&window| (window, &*mine)).collect();
                if told {
                    desk.has_of(&opened);
                    desk.wakes(DRAWER);
                } else {
                    desk.opens_untold(&opened);
                }
                let reply = desk.answer_to(DRAWER, &shown, true);
                assert_eq!(reply["reply"], "closing", "{windows:?} {told} {reply}");
                assert_eq!((&reply["end"], &reply["thread"]), (&json!(op), &json!(mine)));
                assert_ne!(reply["revision"], shown["revision"]);
                desk.runs_for(GONE_FOR);
                desk.is_kept();
                let named = [names, &["Workspace 3: Editor — todo.txt"]].concat();
                let now = desk.shows(&named, told);
                assert_eq!(now["revision"], reply["revision"], "it is shown at once");
                if told {
                    assert!(desk.asked_first().is_empty(), "an old answer changes nothing");
                } else {
                    desk.asks_to_close(&[(&mine, &["0x2"])]);
                }
                assert_eq!(desk.answer_to(DRAWER, &shown, true)["reply"], "closing");
                desk.is_kept();
                assert_eq!(desk.answer_to(DRAWER, &now, true)["reply"], done);
                desk.comes_to_its_end();
            }
        }
    }
}

#[test]
fn an_answer_to_one_wish_never_carries_out_another() {
    for (first, then) in [("archive", "delete"), ("delete", "archive")] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits(first);
        let shown = desk.shows(&[NAMED], false);
        let other = json!({ "op": then, "thread": desk.thread });
        assert_eq!(desk.asks(ELSEWHERE, other)["reply"], "closing");
        let reply = desk.answer_to(DRAWER, &shown, true);
        assert_eq!(
            (&reply["reply"], &reply["end"]),
            (&json!("closing"), &json!(then)),
            "{reply}"
        );
        desk.is_kept();
        let now = desk.closing();
        assert_eq!(now["revision"], reply["revision"], "it is shown at once");
        assert_eq!(desk.answer_to(DRAWER, &now, false)["reply"], "kept");
        assert_eq!(desk.closing(), Value::Null);
    }
}

#[test]
fn a_late_end_from_a_kept_wait_never_ends_an_equal_wait_that_followed() {
    for op in ["archive", "delete"] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits(op);
        let old = desk.shows(&[NAMED], false);
        assert_eq!(desk.answer_to(DRAWER, &old, false)["reply"], "kept");
        desk.waits(op);
        let late = desk.answer_to(ELSEWHERE, &old, true);
        assert_eq!(late["reply"], "closing", "{op}: {late}");
        assert_ne!(late["revision"], old["revision"]);
        let ended = desk.answer_to(ELSEWHERE, &late, true);
        assert!(
            ["archived", "deleted"].contains(&ended["reply"].as_str().unwrap()),
            "{ended}"
        );
    }
}

#[test]
fn an_answer_counts_also_when_the_windows_closed_as_the_person_gave_it() {
    for (op, end, says) in [
        ("archive", true, "archived"),
        ("delete", true, "deleted"),
        ("delete", false, "kept"),
    ] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits(op);
        let shown = desk.shows(&[NAMED], false);
        desk.svc.set_closing_times_for_test(TELL_AFTER, LONG);
        desk.has(&[]);
        desk.wakes(DRAWER);
        assert_eq!(desk.answer_to(DRAWER, &shown, end)["reply"], says);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        if end {
            desk.comes_to_its_end();
        } else {
            desk.is_kept();
        }
    }
}

#[test]
fn a_prompt_that_opens_as_the_person_answers_is_not_lost_with_the_window_that_closed() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    let mine = desk.thread.clone();
    desk.waits("archive");
    let shown = desk.shows(&[NAMED], false);
    desk.svc.set_closing_times_for_test(TELL_AFTER, LONG);
    desk.has(&[]);
    desk.wakes(DRAWER);
    desk.opens_untold(&[(PROMPT, &mine)]);
    let reply = desk.answer_to(DRAWER, &shown, true);
    assert_eq!(reply["windows"], json!(["Agent’s workspace: Editor — Save changes?"]));
    desk.is_kept();
}

#[test]
fn a_fulcrum_that_cannot_ask_leaves_the_windows_to_the_person() {
    let mut desk = Desk::with(4, &[NOTES]);
    let reply = desk.waits("archive");
    assert_eq!(reply["asked"], false);
    assert_eq!(desk.closing()["windows"], json!([NAMED]), "it is said at once");
    desk.runs_for(2 * TELL_AFTER);
    desk.is_kept();
    desk.has(&[]);
    desk.ends_with("archived");
}

#[test]
fn losing_fulcrum_ends_nothing_until_it_says_the_windows_are_gone() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    desk.fulcrum.state.lock().unwrap().drop_on_next_refresh = true;
    desk.reads_the_desktop();
    assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
    desk.is_kept();
    let shown = desk.shows(&[NAMED], false);
    assert_eq!(desk.answer_to(DRAWER, &shown, true)["reply"], "archived");
}

#[test]
fn a_window_stays_waited_for_wherever_it_goes_and_a_later_one_is_not_asked() {
    let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
    let mine = desk.thread.clone();
    desk.waits("archive");
    desk.asks_to_close(&[(&mine, &["0x1"])]);
    desk.has(&[("0x1", 0, "notes.txt — Editor"), LEFT, PROMPT]);
    desk.shows(
        &[
            "Agent’s workspace: Editor — notes.txt",
            "Agent’s workspace: Editor — Save changes?",
        ],
        false,
    );
    desk.runs_for(GONE_FOR);
    assert!(desk.asked_first().is_empty(), "it may be what the app asks the person");
    desk.waits("archive");
    desk.asks_to_close(&[(&mine, &["0x1", "0x9"])]);

    desk.has(&[LEFT]);
    desk.ends_with("archived");
}

#[test]
fn a_window_that_opens_as_the_last_one_goes_is_waited_for() {
    for (prompt, name) in [
        (HERE, "Workspace 1: Editor — Save changes?"),
        (PROMPT, "Agent’s workspace: Editor — Save changes?"),
    ] {
        let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
        desk.svc.set_closing_times_for_test(TELL_AFTER, LONG);
        desk.waits("archive");
        desk.has(&[LEFT]);
        assert_eq!(desk.runs_for(GONE_FOR), [] as [Value; 0]);
        desk.has(&[LEFT, prompt]);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        desk.shows(&[name], false);
        desk.has(&[LEFT]);
        desk.ends_with("archived");
    }
}

#[test]
fn a_prompt_that_opens_just_before_the_end_is_waited_for_and_not_asked() {
    for (prompt, name) in [
        (HERE, "Workspace 1: Editor — Save changes?"),
        (PROMPT, "Agent’s workspace: Editor — Save changes?"),
    ] {
        let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
        let mine = desk.thread.clone();
        desk.waits("delete");
        desk.asks_to_close(&[(&mine, &["0x1"])]);
        desk.has(&[LEFT]);
        desk.opens_untold(&[(LEFT, &mine), (prompt, &mine)]);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        desk.is_kept();
        assert!(desk.asked_first().is_empty());
        desk.shows(&[name], false);
        desk.has(&[LEFT]);
        desk.ends_with("deleted");
    }
}

#[test]
fn a_thread_that_waits_keeps_its_windows_however_long_it_is_idle() {
    let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
    desk.waits("archive");
    desk.has(&[NOTES, LEFT, PROMPT]);
    desk.svc.set_idle_windows_timeout_for_test(GONE_FOR);
    desk.runs_for(3 * GONE_FOR);
    let asked = |desk: &Desk| desk.fulcrum.state.lock().unwrap().asked_to_close.len();
    assert_eq!(asked(&desk), 0);
    let shown = desk.shows(&[NAMED, "Agent’s workspace: Editor — Save changes?"], false);
    desk.answer_to(DRAWER, &shown, false);
    desk.until("the idle windows are asked", |desk| {
        desk.wakes(DRAWER);
        (asked(desk) == 1).then_some(())
    });
}

#[test]
fn a_prompt_the_person_cancels_keeps_the_thread_until_they_say_otherwise() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        for end in [true, false] {
            let mut desk = Desk::with(NOW, &[NOTES]);
            desk.waits(op);
            desk.has(&[NOTES, PROMPT]);
            desk.wakes(DRAWER);
            desk.has(&[NOTES]);
            assert_eq!(desk.shows(&[NAMED], true)["end"], op);

            desk.has(&[]);
            assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0], "{op}");
            desk.is_kept();
            let closed = desk.shows(&[], true);
            assert_eq!((&closed["end"], &closed["count"]), (&json!(op), &json!(0)));
            assert_eq!(
                desk.answer_to(DRAWER, &closed, end)["reply"],
                if end { done } else { "kept" }
            );
            if end {
                desk.comes_to_its_end();
            } else {
                desk.is_kept();
            }
        }
    }
}

#[test]
fn a_prompt_that_is_answered_with_save_lets_the_thread_go() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.svc.set_closing_times_for_test(LONG, GONE_FOR);
    desk.waits("archive");
    desk.has(&[NOTES, PROMPT]);
    desk.wakes(DRAWER);
    desk.has(&[NOTES]);
    desk.wakes(DRAWER);
    desk.has(&[]);
    desk.ends_with("archived");
}

#[test]
fn windows_that_stay_for_long_leave_the_end_to_the_person() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.svc.set_closing_pause_for_test(2 * TELL_AFTER);
    desk.waits("delete");
    desk.shows(&[NAMED], true);
    desk.has(&[]);
    assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
    desk.is_kept();
    assert_eq!(desk.end("delete")["reply"], "deleted", "asking again is a new wish");
}

impl Desk {
    fn fulcrum_stops_answering(&mut self) -> std::os::unix::net::UnixListener {
        std::fs::remove_file(&self.fulcrum.sock).unwrap();
        let silent = std::os::unix::net::UnixListener::bind(&self.fulcrum.sock).unwrap();
        self.fulcrum.state.lock().unwrap().drop_keep_socket_on_next_refresh = true;
        self.reads_the_desktop();
        silent
    }

    fn holds_its_answers(&mut self, holds: bool) {
        self.fulcrum.state.lock().unwrap().hold_refreshes = holds;
    }

    #[track_caller]
    fn waits_while_nothing_answers(&mut self) {
        assert_eq!(self.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        self.is_kept();
    }

    fn reads_the_desktop(&mut self) {
        let busy = self.busy.clone();
        let (auth, session) = mcp_credentials(&self.handle, &busy);
        let call = json!({ "op": "mcp-call", "auth": auth, "session": session, "meta_session": "busy",
            "tool": "desktop_context", "arguments": {} });
        self.svc.handle_request(2, false, true, &call, &mut self.log);
    }
}

#[test]
fn a_fulcrum_that_hangs_leaves_the_windows_it_last_told_of() {
    for waited in [true, false] {
        let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
        if waited {
            desk.waits("archive");
        }
        let silent = desk.fulcrum_stops_answering();
        let reply = desk.waits("archive");
        assert_eq!(reply["windows"], json!([NAMED]), "{waited}");
        assert_eq!(reply["asked"], false);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        desk.is_kept();
        assert_eq!(desk.answer(true)["code"], "refused");
        desk.is_kept();
        assert_eq!(desk.closing()["revision"], reply["revision"], "the wait goes on");
        rustix::net::shutdown(&silent, rustix::net::Shutdown::Both).unwrap();
        assert_eq!(desk.answer(true)["reply"], "archived", "nobody listens any more");
    }
}

#[test]
fn a_fulcrum_that_drops_the_connection_as_the_last_window_goes_ends_nothing() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        for windows in [&[LEFT][..], &[]] {
            let mut desk = Desk::with(NOW, &[&[NOTES], windows].concat());
            desk.waits(op);
            desk.svc.set_closing_times_for_test(TELL_AFTER, LONG);
            desk.has(windows);
            assert_eq!(desk.wakes(DRAWER), [] as [Value; 0]);
            let silent = desk.fulcrum_stops_answering();
            desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
            desk.waits_while_nothing_answers();
            drop(silent);
            desk.ends_with(done);
        }
    }
}

#[test]
fn a_fulcrum_that_hangs_as_the_last_window_goes_ends_nothing_until_it_answers() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        for windows in [&[LEFT][..], &[]] {
            let mut desk = Desk::with(NOW, &[&[NOTES], windows].concat());
            let mine = desk.thread.clone();
            desk.waits(op);
            desk.asks_to_close(&[(&mine, &["0x1"])]);
            desk.has(windows);
            desk.holds_its_answers(true);
            let with_prompt = [windows, &[PROMPT]].concat();
            desk.opens_untold(
                &with_prompt
                    .into_iter()
                    .map(|window| (window, &*mine))
                    .collect::<Vec<_>>(),
            );
            desk.waits_while_nothing_answers();
            desk.holds_its_answers(false);
            desk.shows(&["Agent’s workspace: Editor — Save changes?"], false);
            assert!(desk.asked_first().is_empty());
            desk.has(windows);
            desk.ends_with(done);
        }
    }
}

#[test]
fn an_answer_ends_nothing_while_fulcrum_does_not_say_what_is_open() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        for answers in [DRAWER, ELSEWHERE] {
            let mut desk = Desk::with(NOW, &[NOTES]);
            let mine = desk.thread.clone();
            desk.waits(op);
            let shown = desk.shows(&[NAMED], false);
            desk.asks_to_close(&[(&mine, &["0x1"])]);
            desk.holds_its_answers(true);
            desk.opens_untold(&[(NOTES, &mine), (TODO, &mine)]);
            let refused = desk.answer_to(answers, &shown, true);
            assert_eq!(
                (&refused["code"], &refused["thread"]),
                (&json!("refused"), &json!(mine)),
                "{refused}"
            );
            desk.is_kept();
            assert_eq!(desk.closing(), shown);
            assert_eq!(desk.replies(), [], "the client that asked still waits");

            desk.holds_its_answers(false);
            assert_eq!(desk.answer_to(answers, &shown, true)["reply"], "closing");
            desk.asks_to_close(&[(&mine, &["0x2"])]);
            desk.is_kept();
            let now = desk.closing();
            assert_eq!(now["windows"], json!([NAMED, "Workspace 3: Editor — todo.txt"]));
            assert_eq!(desk.answer_to(DRAWER, &now, true)["reply"], done);
        }
    }
}

#[test]
fn an_answer_for_a_project_ends_nothing_while_fulcrum_does_not_say_what_is_open() {
    let (mut desk, _, archive) = project_with_windows();
    desk.asks(DRAWER, archive);
    let shown = desk.shows(&[NAMED, "Workspace 2: Editor — map.txt"], false);
    desk.holds_its_answers(true);
    let refused = desk.answer_to(DRAWER, &shown, true);
    assert_eq!(
        (&refused["code"], &refused["thread"], &refused["request"]),
        (&json!("refused"), &json!(desk.thread), &Value::Null),
        "the request still waits"
    );
    desk.is_kept();
    desk.holds_its_answers(false);
    let archived = desk.answer_to(DRAWER, &shown, true);
    assert_eq!(
        (&archived["reply"], &archived["request"]),
        (&json!("project-archived"), &json!("archive-1"))
    );
}

#[test]
fn an_answer_to_what_the_list_shows_is_refused_and_not_lost_while_fulcrum_hangs() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits(op);
        let shown = desk.shows(&[NAMED], false);
        desk.svc.set_closing_times_for_test(TELL_AFTER, LONG);
        desk.has(&[]);
        desk.wakes(DRAWER);
        assert_eq!(desk.closing(), shown);
        desk.holds_its_answers(true);
        assert_eq!(desk.answer_to(DRAWER, &shown, true)["code"], "refused");
        assert_eq!(desk.closing(), shown);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);

        let gone = desk.shows(&[], false);
        assert_eq!(gone["count"], 0);
        assert_eq!(desk.answer_to(DRAWER, &gone, true)["code"], "refused");
        desk.is_kept();
        desk.holds_its_answers(false);
        desk.ends_with(done);
    }
}

#[test]
fn a_wait_that_fulcrum_holds_up_is_listed_also_when_its_windows_closed_at_once() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.svc.set_closing_times_for_test(LONG, LONG);
        desk.waits(op);
        desk.has(&[]);
        desk.wakes(DRAWER);
        desk.holds_its_answers(true);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
        assert_eq!(desk.shows(&[], false)["count"], 0);
        desk.holds_its_answers(false);
        desk.ends_with(done);
    }

    let (mut desk, preview, archive) = project_with_windows();
    desk.svc.set_closing_times_for_test(LONG, LONG);
    desk.asks(DRAWER, archive);
    desk.has(&[]);
    desk.wakes(DRAWER);
    desk.holds_its_answers(true);
    desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
    let [mine, busy] = [&desk.thread, &desk.busy].map(Clone::clone);
    let listed = desk.until("the project is listed", |desk| {
        desk.wakes(DRAWER);
        [&mine, &busy].into_iter().find_map(|thread| {
            let closing = desk.row(thread)?["closing"].clone();
            closing.is_object().then_some(closing)
        })
    });
    assert_eq!(listed["project"], preview["project"]);
    desk.holds_its_answers(false);
    assert_eq!(desk.ends_with("project-archived")["request"], "archive-1");
}

#[test]
fn a_prompt_open_when_the_person_asks_again_can_still_be_canceled() {
    for (again, read) in [
        ("archive", true),
        ("archive", false),
        ("delete", true),
        ("delete", false),
    ] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits("archive");
        if read {
            desk.has(&[NOTES, PROMPT]);
            desk.wakes(DRAWER);
        } else {
            let mine = desk.thread.clone();
            desk.opens_untold(&[(NOTES, &mine), (PROMPT, &mine)]);
        }
        for _ in 0..2 {
            desk.waits(again);
        }
        desk.replies();
        desk.has(&[NOTES]);
        desk.shows(&[NAMED], true);
        desk.has(&[]);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0], "{again} {read}");
        desk.is_kept();
    }
}

#[test]
fn a_project_that_replaces_the_wait_of_one_thread_takes_no_window_of_another_for_a_prompt() {
    let (mut desk, _, archive) = project_with_windows();
    desk.waits("archive");
    assert_eq!(desk.asks(DRAWER, archive)["count"], 2);
    desk.ends_with("kept");
    desk.has(&[NOTES, LEFT]);
    assert_eq!(desk.runs_for(3 * TELL_AFTER), [] as [Value; 0]);
    desk.shows(&[NAMED], false);
    desk.has(&[LEFT]);
    desk.ends_with("project-archived");
}

#[test]
fn a_client_hears_of_every_request_it_replaces_but_the_same_one_again() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    desk.waits("archive");
    assert_eq!(desk.replies(), []);
    desk.waits("delete");
    let kept = json!({ "reply": "kept", "thread": desk.thread });
    assert_eq!(desk.replies(), [(DRAWER, kept)]);
    desk.has(&[]);
    desk.ends_with("deleted");

    let (mut desk, preview, archive) = project_with_windows();
    let mut second = archive.clone();
    second["request"] = json!("archive-2");
    for request in [&archive, &archive, &second] {
        assert_eq!(desk.asks(DRAWER, request.clone())["reply"], "closing");
    }
    let said = desk.ends_with("kept");
    assert_eq!(
        (&said["request"], &said["project"]),
        (&json!("archive-1"), &preview["project"])
    );
    desk.has(&[]);
    assert_eq!(desk.ends_with("project-archived")["request"], "archive-2");
}

#[test]
fn a_fulcrum_that_hangs_ends_no_thread_it_told_of_no_windows_for() {
    for windows in [&[LEFT][..], &[]] {
        let mut desk = Desk::with(NOW, windows);
        let silent = desk.fulcrum_stops_answering();
        for op in ["archive", "delete"] {
            assert_eq!(desk.end(op)["code"], "refused", "{windows:?}");
        }
        desk.is_kept();
        drop(silent);
    }
}

#[test]
fn a_fulcrum_that_is_gone_has_no_windows_left() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.fulcrum.state.lock().unwrap().drop_on_next_refresh = true;
    desk.reads_the_desktop();
    assert_eq!(desk.end("archive")["reply"], "archived");
}

#[test]
fn a_fulcrum_that_never_answered_ends_no_thread() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    for how in ["silent", "busy", "closed"] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.svc.shutdown(&mut desk.log).unwrap();
        let sock = desk.dir.0.join(how);
        let listener = UnixListener::bind(&sock).unwrap();
        let waiting: Vec<UnixStream> = if how == "busy" {
            rustix::net::listen(&listener, 0).unwrap();
            vec![UnixStream::connect(&sock).unwrap()]
        } else {
            Vec::new()
        };
        if how == "closed" {
            std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        (desk.svc, desk.handle, desk.log, _) =
            build_harness_with_fulcrum(&desk.dir, full_capabilities(), sock, fake_config());
        for op in ["archive", "delete"] {
            let refused = desk.end(op);
            assert_eq!(
                (&refused["code"], &refused["thread"]),
                (&json!("refused"), &json!(desk.thread)),
                "{how}"
            );
        }
        desk.is_kept();
        drop((listener, waiting));
    }
}

#[test]
fn a_message_from_the_person_keeps_the_thread_and_one_that_works_is_archived_with_its_turn() {
    for sends in [true, false] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        if !sends {
            desk.send();
        }
        desk.waits("archive");
        if sends {
            desk.send();
            desk.runs_for(2 * TELL_AFTER);
            assert_eq!(desk.closing(), Value::Null);
        } else {
            desk.shows(&[NAMED], false);
        }
        let row = desk.row(&desk.thread.clone()).unwrap();
        assert_eq!(row["working"], true, "its turn goes on");
        desk.has(&[]);
        if sends {
            let said = desk.runs_for(3 * GONE_FOR);
            assert!(!said.iter().any(|reply| reply["reply"] == "archived"), "{said:?}");
            desk.is_kept();
        } else {
            desk.until("it is archived", |desk| {
                desk.wakes(DRAWER)
                    .into_iter()
                    .find(|reply| reply["reply"] == "archived")
            });
            desk.comes_to_its_end();
        }
    }
}

#[test]
fn a_turn_that_ends_or_is_stopped_meanwhile_leaves_the_wait_as_it_is() {
    for stopped in [true, false] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.send();
        desk.waits("archive");
        if stopped {
            desk.end("stop");
        }
        desk.finish();
        desk.shows(&[NAMED], false);
        desk.is_kept();
        desk.has(&[]);
        desk.ends_with("archived");
    }
}

#[test]
fn a_thread_that_works_is_not_deleted_and_its_windows_are_left_alone() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.send();
    assert_eq!(desk.end("delete")["code"], "working");
    desk.runs_for(GONE_FOR);
    assert!(desk.asked_first().is_empty());

    desk.finish();
    desk.waits("delete");
    let mine = desk.thread.clone();
    let goes_on = json!({ "op": "send", "thread": mine, "text": "go on by yourself" });
    let sent = desk.svc.handle_thread_request(3, true, &mine, &goes_on, &mut desk.log);
    assert_eq!(sent.reply.unwrap()["reply"], "sent");
    desk.has(&[]);
    let said = desk.ends_with("error");
    assert_eq!((&said["code"], &said["thread"]), (&json!("working"), &json!(mine)));
    assert_eq!(desk.closing(), Value::Null);
    desk.is_kept();
}

#[test]
fn the_newest_wish_stands_and_the_earlier_one_is_told() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    let other = json!({ "op": "archive", "thread": desk.thread });
    assert_eq!(desk.asks(ELSEWHERE, other)["reply"], "closing");
    desk.waits("delete");
    desk.waits("delete");
    let kept = desk.replies().into_iter().filter(|(_, reply)| reply["reply"] == "kept");
    assert_eq!(kept.map(|(peer, _)| peer).collect::<Vec<_>>(), [ELSEWHERE]);
    desk.has(&[]);
    desk.ends_with("deleted");

    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    let shown = json!({ "op": "archive", "thread": desk.thread, "archived": false });
    desk.asks(DRAWER, shown);
    desk.has(&[]);
    desk.runs_for(3 * GONE_FOR);
    desk.is_kept();
}

#[test]
fn a_lever_that_starts_again_has_the_thread_whole() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    desk.shows(&[NAMED], false);
    desk.svc.shutdown(&mut desk.log).unwrap();
    (desk.svc, desk.handle, desk.log, _) =
        build_harness_with_fulcrum(&desk.dir, full_capabilities(), desk.fulcrum.sock.clone(), fake_config());
    desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
    desk.fulcrum.set_snapshot(
        json!({ "reply": "snapshot", "workspace": 1, "active": null, "locked": false,
        "pointer_display": null, "windows": [], "displays": [] }),
    );
    assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
    assert_eq!(desk.closing(), Value::Null);
    assert_eq!(desk.end("archive")["reply"], "archived");
}

#[test]
fn only_the_person_ends_windows_that_are_still_open() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    let shown = desk.shows(&[NAMED], false);
    let answer = json!({ "op": "answer-closing", "thread": desk.thread, "revision": shown["revision"], "end": true });
    for thread in [desk.thread.clone(), desk.busy.clone()] {
        let reply = desk
            .svc
            .handle_thread_request(3, false, &thread, &answer, &mut desk.log)
            .reply
            .unwrap();
        assert_eq!(reply["code"], "unauthorized", "{reply}");
    }
    assert_eq!(desk.closing(), shown);
}

fn heard_by_both(desk: &mut Desk, first: Vec<(u64, Value)>) -> [Value; 2] {
    let mut heard = first;
    desk.until("both clients hear how it ended", |desk| {
        heard.extend(desk.replies());
        let of = |peer| heard.iter().find(|(to, _)| *to == peer).map(|(_, reply)| reply.clone());
        of(DRAWER).zip(of(ELSEWHERE)).map(<[Value; 2]>::from)
    })
}

#[test]
fn a_thread_answered_for_elsewhere_ends_for_the_client_that_asked_as_well() {
    for (op, end, says) in [
        ("archive", true, "archived"),
        ("delete", true, "deleted"),
        ("delete", false, "kept"),
    ] {
        let mut desk = Desk::with(NOW, &[NOTES]);
        desk.waits(op);
        let shown = desk.shows(&[NAMED], false);
        let answer =
            json!({ "op": "answer-closing", "thread": desk.thread, "revision": shown["revision"], "end": end });
        let outcome = desk.svc.handle_request(ELSEWHERE, true, false, &answer, &mut desk.log);
        let first = outcome.reply.into_iter().map(|reply| (ELSEWHERE, reply)).collect();
        for reply in heard_by_both(&mut desk, first) {
            assert_eq!((&reply["reply"], &reply["thread"]), (&json!(says), &json!(desk.thread)));
        }
    }
}

fn project_with_windows() -> (Desk, Value, Value) {
    let mut desk = Desk::with(NOW, &[]);
    let folder = desk.dir.0.join("project");
    let project = desk.asks(DRAWER, json!({ "op": "open-project", "path": folder }))["project"].clone();
    let members = "SELECT count(*) FROM threads WHERE project_state='matched' AND project_choices IS NULL";
    let until = Instant::now() + PATIENCE;
    while desk.db.query_row(members, [], |row| row.get::<_, i64>(0)).unwrap() != 2 {
        assert!(Instant::now() < until);
        desk.runs_for(Duration::from_millis(2));
    }
    let (mine, busy) = (desk.thread.clone(), desk.busy.clone());
    desk.has_of(&[(NOTES, &mine), (LEFT, &mine), (("0x2", 2, "map.txt — Editor"), &busy)]);
    let preview = desk.asks(DRAWER, json!({ "op": "preview-project-archive", "project": project }));
    let archive = json!({ "op": "archive-project", "project": project, "revision": preview["revision"],
        "request": "archive-1" });
    (desk, preview, archive)
}

#[test]
fn a_project_is_archived_once_every_window_of_its_threads_is_gone() {
    let (mut desk, preview, archive) = project_with_windows();
    let (mine, busy) = (desk.thread.clone(), desk.busy.clone());
    assert_eq!(preview["windows"], 2);
    assert_eq!(preview["window_names"], json!([NAMED, "Workspace 2: Editor — map.txt"]));
    let reply = desk.asks(DRAWER, archive);
    assert_eq!(
        (&reply["reply"], &reply["request"]),
        (&json!("closing"), &json!("archive-1"))
    );
    assert_eq!(reply["count"], 2);
    desk.asks_to_close(&[(&mine, &["0x1"]), (&busy, &["0x2"])]);

    desk.has_of(&[(LEFT, &mine), (("0x2", 2, "map.txt — Editor"), &busy)]);
    assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
    let closing = desk.until("the window that stays is named", |desk| {
        desk.wakes(DRAWER);
        Some(desk.row(&busy)?["closing"].clone()).filter(|closing| closing["count"] == 1)
    });
    assert_eq!(closing["project"], preview["project"]);
    assert_eq!(closing["windows"], json!(["Workspace 2: Editor — map.txt"]));
    assert_eq!(desk.closing(), Value::Null);
    assert_eq!(desk.row(&busy).unwrap()["archived"], false);
    assert!(!desk.ended());
    desk.has(&[LEFT]);
    assert_eq!(desk.ends_with("project-archived")["request"], "archive-1");
    for thread in [&mine, &busy] {
        assert_eq!(desk.row(thread).unwrap()["archived"], true);
    }
}

#[test]
fn a_project_leaves_the_windows_of_attached_threads_elsewhere_alone() {
    let (mut desk, preview, _) = project_with_windows();
    let (mine, busy) = (desk.thread.clone(), desk.busy.clone());
    desk.has_of(&[(LEFT, &mine), (("0x2", 2, "map.txt — Editor"), &busy)]);
    desk.db
        .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&busy])
        .unwrap();
    desk.db
        .execute(
            "INSERT INTO thread_sides (child,parent,parent_turn,instance,cwd)
             SELECT id,?2,1,harness_instance,cwd FROM threads WHERE id=?1",
            [&busy, &mine],
        )
        .unwrap();
    let project = &preview["project"];
    let preview = desk.asks(DRAWER, json!({ "op": "preview-project-archive", "project": project }));
    assert_eq!((&preview["attached"], &preview["windows"]), (&json!(1), &json!(0)));
    let archive = json!({ "op": "archive-project", "project": project, "revision": preview["revision"] });
    assert_eq!(desk.asks(DRAWER, archive)["reply"], "project-archived");
    assert!(desk.asked_first().is_empty());
    assert_eq!(desk.row(&busy).unwrap()["archived"], false);
}

#[test]
fn a_project_is_kept_ended_or_reviewed_again_and_only_the_client_that_asked_hears_its_request() {
    let changed = "Work in this project changed.";
    for answers in [DRAWER, ELSEWHERE] {
        for (end, changes, says) in [
            (true, false, "project-archived"),
            (false, false, "kept"),
            (true, true, "error"),
        ] {
            let (mut desk, preview, archive) = project_with_windows();
            let (mine, busy) = (desk.thread.clone(), desk.busy.clone());
            desk.asks(DRAWER, archive);
            let shown = desk.shows(&[NAMED, "Workspace 2: Editor — map.txt"], false);
            if changes {
                desk.asks(
                    ELSEWHERE,
                    json!({ "op": "rename", "thread": busy, "title": "Another route" }),
                );
            }
            let answer = json!({ "op": "answer-closing", "thread": busy, "revision": shown["revision"], "end": end });
            let outcome = desk.svc.handle_request(answers, true, false, &answer, &mut desk.log);
            let mut first: Vec<_> = outcome.reply.into_iter().map(|reply| (answers, reply)).collect();
            let asked = if answers == DRAWER {
                first.remove(0).1
            } else {
                let [asked, answered] = heard_by_both(&mut desk, first);
                assert_eq!((&answered["reply"], &answered["request"]), (&json!(says), &Value::Null));
                if changes {
                    assert!(answered["message"].as_str().unwrap().starts_with(changed), "{answered}");
                    assert_eq!(answered["thread"], json!(busy));
                }
                asked
            };
            assert_eq!(
                (&asked["reply"], &asked["request"]),
                (&json!(says), &json!("archive-1"))
            );
            if says == "kept" {
                assert_eq!(asked["project"], preview["project"]);
            }
            let archived = says == "project-archived";
            for thread in [&mine, &busy] {
                let row = desk.row(thread).unwrap();
                assert_eq!((&row["archived"], &row["closing"]), (&json!(archived), &Value::Null));
            }
            assert_eq!(desk.runs_for(GONE_FOR), [] as [Value; 0], "each hears it once");
        }
    }
}

#[test]
fn a_project_whose_work_changed_while_its_windows_closed_is_reviewed_again() {
    let (mut desk, _, archive) = project_with_windows();
    desk.asks(DRAWER, archive);
    let rename = json!({ "op": "rename", "thread": desk.busy, "title": "Another route" });
    desk.asks(ELSEWHERE, rename);
    desk.has(&[]);
    let refused = desk.ends_with("error");
    assert_eq!(refused["request"], "archive-1");
    desk.is_kept();
}

#[test]
fn an_answer_for_a_thread_never_archives_the_project_that_took_its_place() {
    let (mut desk, _, archive) = project_with_windows();
    desk.waits("archive");
    let shown = desk.shows(&[NAMED], false);
    assert_eq!(desk.asks(ELSEWHERE, archive)["reply"], "closing");
    let reply = desk.answer_to(DRAWER, &shown, true);
    assert_eq!(reply["reply"], "closing", "{reply}");
    assert!(reply["project"].is_string());
    assert_eq!(reply["request"], Value::Null);
    desk.is_kept();
}

#[test]
fn a_stale_project_send_after_a_move_leaves_the_pending_archive_alone() {
    use crowbar_protocol::lever::DirectoryIdentity;

    let mut desk = Desk::with(NOW, &[]);
    let mut open = |name: &str| {
        let folder = desk.dir.0.join(name);
        let saved = desk.asks(DRAWER, json!({"op":"open-project","path":folder,"create":true}));
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        json!({"project":saved["project"],"cwd":folder,"folder_identity":DirectoryIdentity::at(&folder).unwrap()})
    };
    let from = open("Book");
    let to = open("Manual");
    let first = json!({"op":"send","project":from["project"],"conversation":from["project"],
        "cwd":from["cwd"],"draft_key":"index","text":"Read the index","mode":"ask-first"});
    let sent = desk
        .svc
        .handle_request(ELSEWHERE, true, false, &first, &mut desk.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut desk.svc, &mut desk.log, ELSEWHERE));
    assert_eq!(sent["reply"], "sent", "{sent}");
    desk.thread = sent["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut desk.svc,
        &desk.handle,
        &mut desk.log,
        &desk.thread,
        "book",
        "ask-first",
    );
    wait_for_project_prompt(&mut desk.svc, &desk.handle, &mut desk.log, &desk.thread, 1);
    desk.finish();
    desk.handle.take_calls();
    let moved = desk.asks(
        DRAWER,
        json!({"op":"move-to-project","thread":desk.thread,"turns":1,"from":from,"to":to}),
    );
    assert_eq!(moved["reply"], "project-saved", "{moved}");

    desk.has(&[NOTES]);
    desk.waits("archive");
    let shown = desk.shows(&[NAMED], false);
    let stale = json!({"op":"send","thread":desk.thread,"conversation":from["project"],"text":"Do not follow"});
    let refused = desk.asks(ELSEWHERE, stale);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(desk.closing(), shown);
    assert!(desk.wakes(DRAWER).is_empty());
    desk.has(&[]);
    assert_eq!(desk.ends_with("archived")["thread"], desk.thread);
}

#[test]
fn joining_a_project_conversation_from_a_first_draft_cancels_the_pending_archive() {
    for first_draft in [true, false] {
        let mut desk = Desk::with(NOW, &[]);
        let folder = desk.dir.0.join("project");
        let project = desk.asks(DRAWER, json!({"op":"open-project","path":folder}))["project"].clone();
        let message = |key: &str| {
            json!({
                "op":"send","project":project,"conversation":project,"cwd":folder,"draft_key":key,"text":key
            })
        };
        let sent = desk.asks(ELSEWHERE, message("Read"));
        assert_eq!(sent["reply"], "sent", "{sent}");
        desk.thread = sent["thread"].as_str().unwrap().to_owned();
        desk.has(&[NOTES]);
        desk.waits("archive");
        desk.shows(&[NAMED], false);
        let next = if first_draft {
            message("Continue")
        } else {
            json!({"op":"send","conversation":project,"thread":desk.thread,"text":"Continue"})
        };
        let accepted = desk.asks(ELSEWHERE, next);
        assert_eq!(accepted["reply"], "queued", "{accepted}");
        assert_eq!(accepted["thread"], desk.thread);
        assert_eq!(desk.closing(), Value::Null);
        desk.has(&[]);
        desk.is_kept();
    }
}
