use super::idle_windows::{Desk, NOW};
use super::*;
use serde_json::Value;
use std::time::Instant;

const TELL_AFTER: Duration = Duration::from_millis(80);
const GONE_FOR: Duration = Duration::from_millis(40);
const LONG: Duration = Duration::from_secs(600);

const DRAWER: u64 = 1;
const ELSEWHERE: u64 = 9;

type Shown<'a> = (&'a str, u32, &'a str);
const NOTES: Shown = ("0x1", 1, "notes.txt");
const LEFT: Shown = ("0x7", 0, "Page");
const PROMPT: Shown = ("0x9", 0, "Save changes?");

impl Desk {
    fn with(manager: u32, windows: &[Shown]) -> Self {
        let mut desk = Self::start(manager);
        desk.svc.set_idle_windows_timeout_for_test(LONG);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
        desk.finish();
        desk.has(windows);
        desk
    }

    fn has(&mut self, windows: &[Shown]) {
        let mine = self.thread.clone();
        let windows: Vec<_> = windows.iter().map(|window| (*window, mine.as_str())).collect();
        self.has_of(&windows);
    }

    fn has_of(&mut self, windows: &[(Shown, &str)]) {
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
        self.tool(&self.busy.clone(), "desktop_context", json!({}));
    }

    fn asks(&mut self, peer: u64, request: Value) -> Value {
        let outcome = self.svc.handle_request(peer, true, false, &request, &mut self.log);
        if let Some(reply) = outcome.reply {
            return reply;
        }
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(reply) = self.wakes(peer).pop() {
                return reply;
            }
            assert!(Instant::now() < until, "no reply to {request}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wakes(&mut self, peer: u64) -> Vec<Value> {
        let mut replies = self.svc.on_wake(&mut self.log).replies;
        let deletes = |call: &RecordedCall| matches!(call, RecordedCall::DeleteSession { .. });
        if self.handle.take_calls().iter().any(deletes) {
            self.handle.push_event(HarnessEvent::SessionDeleted {
                thread_id: self.thread.clone(),
                result: Ok(()),
            });
            replies.extend(self.svc.on_harness_readable(&mut self.log).replies);
        }
        let of_peer = replies.into_iter().filter(|reply| reply.peer_id == peer);
        of_peer.map(|reply| reply.message).collect()
    }

    fn end(&mut self, op: &str) -> Value {
        self.asks(DRAWER, json!({ "op": op, "thread": self.thread }))
    }

    fn answer(&mut self, end: bool) -> Value {
        self.asks(
            DRAWER,
            json!({ "op": "answer-closing", "thread": self.thread, "end": end }),
        )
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

#[test]
fn a_window_on_the_persons_workspace_closes_before_its_thread_is_put_away() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
        let reply = desk.waits(op);
        assert_eq!(reply["windows"], json!(["Editor — notes.txt"]), "{reply}");
        assert_eq!((&reply["count"], &reply["asked"]), (&json!(1), &json!(true)));
        assert_eq!(reply["end"], op);
        let mine = desk.thread.clone();
        assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
        assert_eq!(desk.asked_first(), [(mine.clone(), vec!["0x1".to_owned()])]);
        desk.is_kept();

        desk.has(&[LEFT]);
        let said = desk.runs_for(3 * GONE_FOR);
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!((&said[0]["reply"], &said[0]["thread"]), (&json!(done), &json!(mine)));
        assert!(desk.ended());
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
            assert!(desk.ended());
            assert!(desk.asked_first().is_empty());
        }
    }
}

#[test]
fn a_window_that_stays_is_named_in_the_list_until_the_person_keeps_the_thread() {
    let mut desk = Desk::with(NOW, &[NOTES, ("0x2", 3, "todo.txt")]);
    desk.waits("archive");
    assert_eq!(
        desk.closing(),
        Value::Null,
        "windows that close at once are not mentioned"
    );
    let wait = desk.svc.poll_timeout_ms();
    assert!((0..=TELL_AFTER.as_millis() as i32 + 1).contains(&wait), "{wait}");
    desk.runs_for(2 * TELL_AFTER);
    let both = json!({ "end": "archive", "windows": ["Editor — notes.txt", "Editor — todo.txt"],
        "count": 2, "asked": true });
    assert_eq!(desk.closing(), both);

    desk.has(&[NOTES]);
    desk.runs_for(3 * GONE_FOR);
    assert_eq!(desk.closing()["windows"], json!(["Editor — notes.txt"]));
    let kept = desk.answer(false);
    assert_eq!((&kept["reply"], &kept["thread"]), (&json!("kept"), &json!(desk.thread)));
    assert_eq!(desk.closing(), Value::Null);
    desk.has(&[]);
    assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
    desk.is_kept();
    let late = desk.answer(true);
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
        desk.runs_for(2 * TELL_AFTER);
        assert_eq!(desk.answer(true)["reply"], done);
        assert!(desk.ended());
        assert_eq!(desk.runs_for(2 * GONE_FOR), [] as [Value; 0]);
    }
}

#[test]
fn a_fulcrum_that_cannot_ask_leaves_the_windows_to_the_person() {
    let mut desk = Desk::with(4, &[NOTES]);
    let reply = desk.waits("archive");
    assert_eq!(reply["asked"], false);
    assert_eq!(
        desk.closing()["windows"],
        json!(["Editor — notes.txt"]),
        "it is said at once"
    );
    desk.runs_for(2 * TELL_AFTER);
    desk.is_kept();
    desk.has(&[]);
    assert_eq!(desk.runs_for(3 * GONE_FOR)[0]["reply"], "archived");
}

#[test]
fn losing_fulcrum_ends_nothing_until_it_says_the_windows_are_gone() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    desk.fulcrum.state.lock().unwrap().drop_on_next_refresh = true;
    desk.reads_the_desktop();
    assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
    desk.is_kept();
    assert_eq!(desk.closing()["windows"], json!(["Editor — notes.txt"]));
    assert_eq!(desk.answer(true)["reply"], "archived");
}

#[test]
fn a_window_stays_waited_for_wherever_it_goes_and_a_later_one_is_not_asked() {
    let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
    desk.waits("archive");
    desk.runs_for(GONE_FOR);
    desk.asked_first();
    desk.has(&[("0x1", 0, "notes.txt"), LEFT, PROMPT]);
    desk.runs_for(2 * TELL_AFTER);
    assert_eq!(
        desk.closing()["windows"],
        json!([
            "Agent’s workspace: Editor — notes.txt",
            "Agent’s workspace: Editor — Save changes?"
        ])
    );
    assert!(desk.asked_first().is_empty(), "it may be what the app asks the person");
    desk.waits("archive");
    let mine = desk.thread.clone();
    desk.runs_for(GONE_FOR);
    assert_eq!(desk.asked_first(), [(mine, vec!["0x1".to_owned(), "0x9".to_owned()])]);

    desk.has(&[LEFT]);
    assert_eq!(desk.runs_for(3 * GONE_FOR)[0]["reply"], "archived");
}

#[test]
fn a_window_that_opens_as_the_last_one_goes_is_waited_for() {
    for prompt in [("0x9", 1, "Save changes?"), PROMPT] {
        let mut desk = Desk::with(NOW, &[NOTES, LEFT]);
        desk.svc.set_closing_times_for_test(TELL_AFTER, LONG);
        desk.waits("archive");
        desk.has(&[LEFT]);
        assert_eq!(desk.runs_for(GONE_FOR), [] as [Value; 0]);
        desk.has(&[LEFT, prompt]);
        desk.runs_for(2 * TELL_AFTER);
        desk.svc.set_closing_times_for_test(TELL_AFTER, GONE_FOR);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        assert_eq!(desk.closing()["count"], 1);
        desk.has(&[LEFT]);
        assert_eq!(desk.runs_for(3 * GONE_FOR)[0]["reply"], "archived");
    }
}

#[test]
fn a_prompt_the_person_cancels_keeps_the_thread_until_they_say_otherwise() {
    for (op, done) in [("archive", "archived"), ("delete", "deleted")] {
        for end in [true, false] {
            let mut desk = Desk::with(NOW, &[NOTES]);
            desk.waits(op);
            desk.has(&[NOTES, PROMPT]);
            desk.runs_for(GONE_FOR);
            desk.has(&[NOTES]);
            desk.runs_for(2 * TELL_AFTER);
            let held = json!({ "end": op, "windows": ["Editor — notes.txt"], "count": 1, "asked": true,
                "paused": true });
            assert_eq!(desk.closing(), held);

            desk.has(&[]);
            assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0], "{op}");
            desk.is_kept();
            let closed = json!({ "end": op, "windows": [], "count": 0, "asked": true, "paused": true });
            assert_eq!(desk.closing(), closed);
            assert_eq!(desk.answer(end)["reply"], if end { done } else { "kept" });
            assert_eq!(desk.ended(), end);
        }
    }
}

#[test]
fn a_prompt_that_is_answered_with_save_lets_the_thread_go() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.waits("archive");
    desk.has(&[NOTES, PROMPT]);
    desk.runs_for(GONE_FOR);
    desk.has(&[NOTES]);
    desk.runs_for(GONE_FOR);
    desk.has(&[]);
    assert_eq!(desk.runs_for(3 * GONE_FOR)[0]["reply"], "archived");
}

#[test]
fn windows_that_stay_for_long_leave_the_end_to_the_person() {
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.svc.set_closing_pause_for_test(2 * TELL_AFTER);
    desk.waits("delete");
    desk.runs_for(3 * TELL_AFTER);
    assert_eq!(desk.closing()["paused"], true);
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
        assert_eq!(reply["windows"], json!(["Editor — notes.txt"]), "{waited}");
        assert_eq!(reply["asked"], false);
        assert_eq!(desk.runs_for(3 * GONE_FOR), [] as [Value; 0]);
        desk.is_kept();
        assert_eq!(desk.answer(true)["reply"], "archived");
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
    let mut desk = Desk::with(NOW, &[NOTES]);
    desk.svc.shutdown(&mut desk.log).unwrap();
    let sock = desk.dir.0.join("silent");
    let silent = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    (desk.svc, desk.handle, desk.log, _) =
        build_harness_with_fulcrum(&desk.dir, full_capabilities(), sock, fake_config());
    for op in ["archive", "delete"] {
        let refused = desk.end(op);
        assert_eq!(
            (&refused["code"], &refused["thread"]),
            (&json!("refused"), &json!(desk.thread))
        );
    }
    desk.is_kept();
    drop(silent);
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
        }
        desk.runs_for(2 * TELL_AFTER);
        assert_eq!(desk.closing().is_null(), sends);
        let row = desk.row(&desk.thread.clone()).unwrap();
        assert_eq!(row["working"], true, "its turn goes on");
        desk.has(&[]);
        let said = desk.runs_for(3 * GONE_FOR);
        assert_eq!(
            said.iter().any(|reply| reply["reply"] == "archived"),
            !sends,
            "{said:?}"
        );
        assert_eq!(desk.ended(), !sends);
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
        desk.runs_for(2 * TELL_AFTER);
        assert_eq!(desk.closing()["count"], 1);
        desk.is_kept();
        desk.has(&[]);
        assert_eq!(desk.runs_for(3 * GONE_FOR)[0]["reply"], "archived");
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
    let said = desk.runs_for(3 * GONE_FOR);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        (&said[0]["code"], &said[0]["thread"]),
        (&json!("working"), &json!(mine))
    );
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
    let effects = desk.svc.on_wake(&mut desk.log);
    let kept = effects.replies.iter().filter(|reply| reply.message["reply"] == "kept");
    assert_eq!(kept.map(|reply| reply.peer_id).collect::<Vec<_>>(), [ELSEWHERE]);
    desk.has(&[]);
    let said = desk.runs_for(3 * GONE_FOR);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["reply"], "deleted");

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
    desk.runs_for(2 * TELL_AFTER);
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
    let answer = json!({ "op": "answer-closing", "thread": desk.thread, "end": true });
    for thread in [desk.thread.clone(), desk.busy.clone()] {
        let reply = desk
            .svc
            .handle_thread_request(3, false, &thread, &answer, &mut desk.log)
            .reply
            .unwrap();
        assert_eq!(reply["code"], "unauthorized", "{reply}");
    }
    desk.runs_for(2 * TELL_AFTER);
    assert_eq!(desk.closing()["count"], 1);
}

fn project_with_windows() -> (Desk, Value, Value) {
    let mut desk = Desk::with(NOW, &[]);
    let folder = desk.dir.0.join("project");
    let project = desk.asks(DRAWER, json!({ "op": "open-project", "path": folder }))["project"].clone();
    let members = "SELECT count(*) FROM threads WHERE project_state='matched' AND project_choices IS NULL";
    let until = Instant::now() + Duration::from_secs(3);
    while desk.db.query_row(members, [], |row| row.get::<_, i64>(0)).unwrap() != 2 {
        assert!(Instant::now() < until);
        desk.runs_for(Duration::from_millis(2));
    }
    let (mine, busy) = (desk.thread.clone(), desk.busy.clone());
    desk.has_of(&[(NOTES, &mine), (LEFT, &mine), (("0x2", 2, "map.txt"), &busy)]);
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
    assert_eq!(
        preview["window_names"],
        json!(["Editor — notes.txt", "Editor — map.txt"])
    );
    let reply = desk.asks(DRAWER, archive);
    assert_eq!(
        (&reply["reply"], &reply["request"]),
        (&json!("closing"), &json!("archive-1"))
    );
    assert_eq!(reply["count"], 2);
    desk.runs_for(GONE_FOR);
    let mut asked = vec![
        (mine.clone(), vec!["0x1".to_owned()]),
        (busy.clone(), vec!["0x2".to_owned()]),
    ];
    asked.sort();
    assert_eq!(desk.asked_first(), asked);

    desk.has_of(&[(LEFT, &mine), (("0x2", 2, "map.txt"), &busy)]);
    assert_eq!(desk.runs_for(2 * TELL_AFTER), [] as [Value; 0]);
    for thread in [&mine, &busy] {
        let row = desk.row(thread).unwrap();
        assert_eq!(row["archived"], false, "one window stays, so nothing is archived");
        let closing = &row["closing"];
        assert_eq!(closing.is_null(), *thread == mine, "{row}");
        if *thread == busy {
            assert_eq!(closing["project"], preview["project"]);
            assert_eq!(closing["windows"], json!(["Editor — map.txt"]));
        }
    }
    assert!(!desk.ended());
    desk.has(&[LEFT]);
    let said = desk.runs_for(3 * GONE_FOR);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        (&said[0]["reply"], &said[0]["request"]),
        (&json!("project-archived"), &json!("archive-1"))
    );
    for thread in [&mine, &busy] {
        assert_eq!(desk.row(thread).unwrap()["archived"], true);
    }
}

#[test]
fn a_project_leaves_the_windows_of_attached_threads_elsewhere_alone() {
    let (mut desk, preview, _) = project_with_windows();
    let (mine, busy) = (desk.thread.clone(), desk.busy.clone());
    desk.has_of(&[(LEFT, &mine), (("0x2", 2, "map.txt"), &busy)]);
    desk.db
        .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&busy])
        .unwrap();
    desk.db
        .execute(
            "INSERT INTO thread_sides (child,parent,parent_turn,instance,model,effort,cwd,folder_id,access)
             SELECT id,?2,1,harness_instance,'m','high',cwd,'folder','read-only' FROM threads WHERE id=?1",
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
fn a_project_is_kept_or_ended_by_an_answer_and_reviewed_again_when_its_work_changed() {
    for answer in [Some(true), Some(false), None] {
        let (mut desk, preview, archive) = project_with_windows();
        let busy = desk.busy.clone();
        desk.asks(DRAWER, archive);
        desk.runs_for(2 * TELL_AFTER);
        let said = if let Some(end) = answer {
            desk.asks(DRAWER, json!({ "op": "answer-closing", "thread": busy, "end": end }))
        } else {
            desk.asks(
                DRAWER,
                json!({ "op": "rename", "thread": busy, "title": "Another route" }),
            );
            desk.has(&[]);
            desk.runs_for(3 * GONE_FOR).pop().unwrap()
        };
        assert_eq!(said["request"], "archive-1", "{said}");
        let (what, archived) = match answer {
            Some(true) => (json!("project-archived"), true),
            Some(false) => (json!("kept"), false),
            None => (json!("error"), false),
        };
        assert_eq!(said["reply"], what);
        if answer == Some(false) {
            assert_eq!(said["project"], preview["project"]);
        }
        let mine = desk.thread.clone();
        assert_eq!(desk.row(&mine).unwrap()["archived"], archived);
        assert_eq!(desk.ended(), archived);
    }
}
