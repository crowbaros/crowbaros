use super::*;
use common::fake_root_helper::{Answer, FakeRootHelper};
use serde_json::Value;
use std::time::Instant;

const IDLE: Duration = Duration::from_millis(60);

pub(super) struct Desk {
    pub(super) svc: Service,
    pub(super) handle: FakeHarnessHandle,
    pub(super) log: Log,
    pub(super) fulcrum: FakeShareFulcrum,
    pub(super) thread: String,
    /// A thread that works all along, to read the desktop between the turns
    /// of the other.
    pub(super) busy: String,
    pub(super) turn: u64,
    pub(super) db: rusqlite::Connection,
    pub(super) dir: TempDir,
}

impl Desk {
    pub(super) fn start(manager: u32) -> Self {
        let dir = TempDir::new();
        let project = dir.0.join("project");
        std::fs::create_dir(&project).unwrap();
        let fulcrum = FakeShareFulcrum::with_manager(&dir.0, manager);
        let (mut svc, handle, mut log, db) = build_harness_with_fulcrum(
            &dir,
            HarnessCapabilities {
                supports_steering: false,
                ..full_capabilities()
            },
            fulcrum.sock.clone(),
            HarnessConfig {
                kind: HarnessKind::OpenCode,
                ..fake_config()
            },
        );
        svc.set_idle_windows_timeout_for_test(IDLE);
        super::composer_delegate::add_delegate_instance(&mut svc, &handle, &mut log, project.to_str().unwrap());
        let [thread, busy] = ["idle", "busy"].map(|session| {
            let send = json!({ "op": "send", "text": "open a page", "cwd": project, "mode": "full-access" });
            let sent = svc.handle_request(1, false, false, &send, &mut log);
            let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_string();
            drive_init_and_session(&mut svc, &handle, &mut log, &thread, session, "full-access");
            thread
        });
        let mut desk = Self {
            svc,
            handle,
            log,
            fulcrum,
            thread,
            busy,
            turn: 1,
            db: rusqlite::Connection::open(db).unwrap(),
            dir,
        };
        desk.show(&[("0x1", 1, None), ("0x7", 0, None)]);
        desk
    }

    pub(super) fn show(&mut self, windows: &[(&str, u32, Option<&str>)]) {
        let windows: Vec<Value> = windows
            .iter()
            .map(|(id, workspace, display)| {
                json!({ "id": id, "app_id": "browser", "title": "Page", "workspace": workspace, "display": display,
                    "thread": self.thread, "rect": { "x": 0, "y": 0, "width": 800, "height": 600 } })
            })
            .collect();
        self.fulcrum.set_snapshot(json!({
            "reply": "snapshot", "workspace": 1, "active": null, "locked": false, "pointer_display": "DP-1",
            "windows": windows,
            "displays": [{ "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }]
        }));
        self.tool(&self.busy.clone(), "desktop_context", json!({}));
    }

    fn context(&mut self) -> Value {
        self.tool(&self.thread.clone(), "desktop_context", json!({}))
    }

    pub(super) fn tool(&mut self, thread: &str, tool: &str, arguments: Value) -> Value {
        let (auth, session) = mcp_credentials(&self.handle, thread);
        let main = if thread == self.thread { "idle" } else { "busy" };
        let call = json!({ "op": "mcp-call", "auth": auth, "session": session, "meta_session": main,
            "tool": tool, "arguments": arguments });
        let reply = self.svc.handle_request(2, false, true, &call, &mut self.log).reply;
        let reply = reply.unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 2));
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_str(reply["text"].as_str().unwrap()).unwrap_or(Value::Null)
    }

    pub(super) fn send(&mut self) {
        let send = json!({ "op": "send", "thread": self.thread, "text": "go on" });
        let sent = self.svc.handle_request(1, false, false, &send, &mut self.log);
        assert_eq!(sent.reply.unwrap()["reply"], "sent");
        self.turn += 1;
        self.svc.on_wake(&mut self.log);
    }

    pub(super) fn finish(&mut self) {
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &self.thread, self.turn);
    }

    fn asked(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.fulcrum.state.lock().unwrap().asked_to_close)
    }

    /// Runs Lever's loop for longer than the idle time, and returns how often
    /// the thread's windows were asked to close in it.
    fn asked_after_the_idle_time(&mut self) -> usize {
        let until = Instant::now() + 4 * IDLE;
        while Instant::now() < until {
            self.svc.on_wake(&mut self.log);
            std::thread::sleep(Duration::from_millis(5));
        }
        let asked = self.asked();
        assert!(
            asked
                .iter()
                .all(|(thread, windows)| *thread == self.thread && !windows.contains("0x1")),
            "{asked:?}"
        );
        asked.len()
    }

    fn asked_once_idle(&mut self) -> usize {
        let deadline = Instant::now() + LIMIT;
        while self.fulcrum.state.lock().unwrap().asked_to_close.is_empty() {
            assert!(Instant::now() < deadline, "the windows were never asked to close");
            self.svc.on_wake(&mut self.log);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.asked_after_the_idle_time()
    }
}

pub(super) const NOW: u32 = fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_manager_v1::VERSION;

#[test]
fn a_threads_unseen_windows_are_asked_once_after_it_stops_working() {
    let mut desk = Desk::start(NOW);
    assert_eq!(desk.asked_after_the_idle_time(), 0, "it works");
    desk.finish();
    desk.svc.on_wake(&mut desk.log);
    let wait = desk.svc.poll_timeout_ms();
    assert!(
        (0..=IDLE.as_millis() as i32 + 1).contains(&wait)
            || !desk.fulcrum.state.lock().unwrap().asked_to_close.is_empty(),
        "Lever sleeps past the idle time: {wait}"
    );
    assert_eq!(desk.asked_once_idle(), 1);
    assert_eq!(
        desk.asked_after_the_idle_time(),
        0,
        "a window that stays is not asked again"
    );
    desk.send();
    assert_eq!(desk.asked_after_the_idle_time(), 0, "it works again");
    desk.finish();
    assert_eq!(desk.asked_once_idle(), 1);
}

#[test]
fn windows_the_person_has_or_looks_at_are_not_asked() {
    let mut desk = Desk::start(NOW);
    desk.show(&[("0x1", 1, Some("DP-1")), ("0x2", 2, None), ("0x7", 0, Some("DP-1"))]);
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 0);
    desk.show(&[("0x7", 0, None)]);
    assert_eq!(desk.asked_once_idle(), 1, "the person left");
    desk.show(&[("0x7", 0, Some("DP-1"))]);
    assert_eq!(desk.asked_after_the_idle_time(), 0);
    desk.show(&[("0x7", 0, None)]);
    assert_eq!(desk.asked_once_idle(), 1, "the person looked again");
}

#[test]
fn a_window_the_person_just_used_starts_the_time_again() {
    for used in [("0x7", 0, Some("DP-1")), ("0x7", 1, Some("DP-1"))] {
        let mut desk = Desk::start(NOW);
        let unseen = [("0x7", 0, None), ("0x8", 0, None)];
        desk.show(&unseen);
        desk.finish();
        desk.svc.on_wake(&mut desk.log);
        std::thread::sleep(2 * IDLE);
        desk.show(&[used, ("0x8", 0, used.2.filter(|_| used.1 == 0))]);
        desk.show(&unseen);
        desk.svc.on_wake(&mut desk.log);
        assert!(desk.asked().is_empty(), "{used:?}");
        assert_eq!(desk.asked_once_idle(), 1, "{used:?}");
    }
}

#[test]
fn a_change_the_harness_has_yet_to_answer_keeps_the_windows() {
    let mut desk = Desk::start(NOW);
    desk.finish();
    let mode = json!({ "op": "set-mode", "thread": desk.thread, "mode": "ask-first" });
    desk.svc.handle_request(1, false, false, &mode, &mut desk.log);
    assert_eq!(desk.asked_after_the_idle_time(), 0);
}

#[test]
fn every_unseen_window_is_named_however_many_there_are() {
    let mut desk = Desk::start(NOW);
    let ids: Vec<String> = (0..700).map(|id| format!("0x{:x}", u64::MAX - id)).collect();
    let mut windows: Vec<_> = ids.iter().map(|id| (id.as_str(), 0, None)).collect();
    windows.push(("0x1", 1, Some("DP-1")));
    desk.show(&windows);
    desk.finish();
    let until = Instant::now() + LIMIT;
    let mut named = Vec::new();
    while named.len() < ids.len() && Instant::now() < until {
        desk.svc.on_wake(&mut desk.log);
        std::thread::sleep(Duration::from_millis(5));
        let asked = desk.asked();
        named.extend(asked.iter().flat_map(|(_, windows)| windows.lines().map(str::to_owned)));
    }
    let sorted = |mut ids: Vec<String>| {
        ids.sort();
        ids
    };
    assert_eq!(sorted(named), sorted(ids));
}

#[test]
fn a_scheduled_job_keeps_its_harness_without_keeping_unseen_windows_open() {
    let mut desk = Desk::start(NOW);
    let wait = serde_json::from_value(json!({
        "wait":"w-scheduled", "thread":desk.thread, "on":"session", "what":"Claude Code job",
        "next":jiff::Timestamp::now().as_second()+3600
    }))
    .unwrap();
    desk.handle.set_session_wait(Some(wait));
    desk.finish();
    assert_eq!(desk.asked_once_idle(), 1);
    let listed = desk
        .svc
        .handle_request(
            1,
            false,
            false,
            &json!({"op":"waits","thread":desk.thread}),
            &mut desk.log,
        )
        .reply
        .unwrap();
    assert_eq!(listed["waits"][0]["wait"], "w-scheduled");
}

#[test]
fn only_a_wait_its_windows_may_end_keeps_them() {
    for (wait, keeps) in [
        (json!({ "on": "file_changed", "path": "result" }), true),
        (json!({ "on": "notification_arrived", "app": "browser" }), true),
        (
            json!({ "on": "time", "in_minutes": 600, "note": "Check the build log." }),
            false,
        ),
    ] {
        let mut desk = Desk::start(NOW);
        desk.tool(&desk.thread.clone(), "set_wait", wait.clone());
        desk.finish();
        if keeps {
            assert_eq!(desk.asked_after_the_idle_time(), 0, "{wait}");
        } else {
            assert_eq!(desk.asked_once_idle(), 1, "{wait}");
        }
    }
}

#[test]
fn a_wait_that_ends_leaves_the_whole_idle_time() {
    let mut desk = Desk::start(NOW);
    let wait = json!({ "on": "file_changed", "path": "result" });
    desk.tool(&desk.thread.clone(), "set_wait", wait);
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 0);
    desk.db.execute("DELETE FROM waits", []).unwrap();
    desk.svc.on_wake(&mut desk.log);
    assert!(desk.asked().is_empty(), "no time has passed since the wait ended");
    assert_eq!(desk.asked_once_idle(), 1);
}

#[test]
fn a_record_that_cannot_be_read_keeps_the_windows() {
    for table in ["waits", "queued", "root_asks", "task_groups"] {
        let mut desk = Desk::start(NOW);
        desk.finish();
        let rename = |from: &str, to: &str| format!("ALTER TABLE {from} RENAME TO {to}");
        desk.db.execute_batch(&rename(table, "away")).unwrap();
        assert_eq!(desk.asked_after_the_idle_time(), 0, "{table}");
        desk.db.execute_batch(&rename("away", table)).unwrap();
        assert_eq!(desk.asked_once_idle(), 1, "{table}");
    }
}

#[test]
fn an_answer_the_person_owes_keeps_the_windows() {
    let mut desk = Desk::start(NOW);
    desk.finish();
    desk.fulcrum.state.lock().unwrap().thread_asks = Some(desk.thread.clone());
    assert_eq!(desk.asked_after_the_idle_time(), 0, "Fulcrum asks the person");
    desk.fulcrum.state.lock().unwrap().thread_asks = Some(String::new());
    assert_eq!(desk.asked_once_idle(), 1);
}

#[test]
fn an_act_as_root_that_outlasts_its_turn_keeps_the_windows() {
    let mut desk = Desk::start(NOW);
    let (_answer, unanswered) = std::sync::mpsc::channel();
    let mut unanswered = Some(unanswered);
    let root = FakeRootHelper::spawn(&desk.dir.0.join("root.sock"), move |_| {
        Answer::Hold(unanswered.take().unwrap())
    });
    desk.svc.set_root_helper_socket(root.path.clone());
    desk.svc.set_root_ask_in_turn_wait_for_test(Duration::from_millis(1));
    desk.tool(&desk.thread.clone(), "run_as_root", json!({ "argv": ["true"] }));
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 0);
}

#[test]
fn work_a_thread_assigned_keeps_its_windows_until_it_ends() {
    let mut desk = Desk::start(NOW);
    let assignment =
        json!({ "instance": "review-codex", "model": "gpt-5.4", "effort": "high", "brief": "Read the file." });
    desk.tool(
        &desk.thread.clone(),
        "delegate",
        json!({ "key": "review", "assignments": [assignment] }),
    );
    desk.finish();
    let unfinished = "SELECT count(*) FROM tasks WHERE ended_at IS NULL";
    let left: i64 = desk.db.query_row(unfinished, [], |row| row.get(0)).unwrap();
    assert_eq!(left, 1);
    assert_eq!(desk.asked_after_the_idle_time(), 0);
    let ended = "UPDATE tasks SET state='done', ended_at=1; UPDATE task_groups SET delivery='ready'";
    desk.db.execute_batch(ended).unwrap();
    assert_eq!(desk.asked_after_the_idle_time(), 0, "its answer is on the way back");
}

#[test]
fn the_next_turn_learns_which_windows_closed_and_not_the_one_after() {
    let mut desk = Desk::start(NOW);
    desk.show(&[("0x7", 0, None), ("0x8", 0, None)]);
    desk.finish();
    assert_eq!(desk.asked_once_idle(), 1);
    desk.show(&[("0x8", 0, None)]);
    desk.svc.on_wake(&mut desk.log);
    desk.send();
    desk.show(&[]);
    desk.svc.on_wake(&mut desk.log);
    let closed = json!([{ "id": "0x7", "app_id": "browser", "title": "Page" }]);
    assert_eq!(
        desk.context()["closed_while_idle"],
        closed,
        "the turn closed 0x8 itself"
    );
    let next = json!({ "op": "send", "thread": desk.thread, "text": "and then" });
    let queued = desk
        .svc
        .handle_request(1, false, false, &next, &mut desk.log)
        .reply
        .unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    desk.finish();
    desk.svc.on_wake(&mut desk.log);
    let context = desk.context();
    assert!(context.get("closed_while_idle").is_none(), "{context}");
}

#[test]
fn a_fulcrum_that_cannot_close_unseen_windows_is_not_asked_to() {
    let mut desk = Desk::start(3);
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 0);
}
