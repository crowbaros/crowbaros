use super::*;
use serde_json::Value;
use std::time::Instant;

const IDLE: Duration = Duration::from_millis(60);

struct Desk {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    fulcrum: FakeShareFulcrum,
    thread: String,
    /// A thread that works all along, to read the desktop between the turns
    /// of the other.
    busy: String,
    turn: u64,
    _dir: TempDir,
}

impl Desk {
    fn start(manager: u32) -> Self {
        let dir = TempDir::new();
        let project = dir.0.join("project");
        std::fs::create_dir(&project).unwrap();
        let fulcrum = FakeShareFulcrum::with_manager(&dir.0, manager);
        let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
        svc.set_idle_windows_timeout(IDLE);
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
            _dir: dir,
        };
        desk.show(&[("0x1", 1, None), ("0x7", 0, None)]);
        desk
    }

    fn show(&mut self, windows: &[(&str, u32, Option<&str>)]) {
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

    fn tool(&mut self, thread: &str, tool: &str, arguments: Value) -> Value {
        let (auth, session) = mcp_credentials(&self.handle, thread);
        let call = json!({ "op": "mcp-call", "auth": auth, "session": session, "tool": tool, "arguments": arguments });
        let reply = self
            .svc
            .handle_request(2, false, true, &call, &mut self.log)
            .reply
            .unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_str(reply["text"].as_str().unwrap()).unwrap_or(Value::Null)
    }

    fn send(&mut self) {
        let send = json!({ "op": "send", "thread": self.thread, "text": "go on" });
        let sent = self.svc.handle_request(1, false, false, &send, &mut self.log);
        assert_eq!(sent.reply.unwrap()["reply"], "sent");
        self.turn += 1;
        self.svc.on_wake(&mut self.log);
    }

    fn finish(&mut self) {
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &self.thread, self.turn);
    }

    /// Runs Lever's loop for longer than the idle time, and returns how often
    /// the thread's windows were asked to close in it.
    fn asked_after_the_idle_time(&mut self) -> usize {
        let until = Instant::now() + 4 * IDLE;
        while Instant::now() < until {
            self.svc.on_wake(&mut self.log);
            std::thread::sleep(Duration::from_millis(5));
        }
        let asked = std::mem::take(&mut self.fulcrum.state.lock().unwrap().asked_to_close);
        assert!(asked.iter().all(|thread| *thread == self.thread), "{asked:?}");
        asked.len()
    }
}

const NOW: u32 = fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_manager_v1::VERSION;

#[test]
fn a_threads_unseen_windows_are_asked_once_after_it_stops_working() {
    let mut desk = Desk::start(NOW);
    assert_eq!(desk.asked_after_the_idle_time(), 0, "it works");
    desk.finish();
    desk.svc.on_wake(&mut desk.log);
    let wait = desk.svc.poll_timeout_ms();
    assert!(
        wait <= IDLE.as_millis() as i32 + 1 || !desk.fulcrum.state.lock().unwrap().asked_to_close.is_empty(),
        "Lever sleeps past the idle time: {wait}"
    );
    assert_eq!(desk.asked_after_the_idle_time(), 1);
    assert_eq!(
        desk.asked_after_the_idle_time(),
        0,
        "a window that stays is not asked again"
    );
    desk.send();
    assert_eq!(desk.asked_after_the_idle_time(), 0, "it works again");
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 1);
}

#[test]
fn windows_the_person_has_or_looks_at_are_not_asked() {
    let mut desk = Desk::start(NOW);
    desk.show(&[("0x1", 1, Some("DP-1")), ("0x2", 2, None), ("0x7", 0, Some("DP-1"))]);
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 0);
    desk.show(&[("0x7", 0, None)]);
    assert_eq!(desk.asked_after_the_idle_time(), 1, "the person left");
    desk.show(&[("0x7", 0, Some("DP-1"))]);
    assert_eq!(desk.asked_after_the_idle_time(), 0);
    desk.show(&[("0x7", 0, None)]);
    assert_eq!(desk.asked_after_the_idle_time(), 1, "the person looked again");
}

#[test]
fn only_a_wait_its_windows_may_end_keeps_them() {
    for (wait, keeps) in [
        (json!({ "on": "notification_arrived", "app": "browser" }), true),
        (json!({ "on": "file_changed", "path": "result" }), true),
        (json!({ "on": "time", "in_minutes": 600 }), false),
    ] {
        let mut desk = Desk::start(NOW);
        desk.tool(&desk.thread.clone(), "set_wait", wait.clone());
        desk.finish();
        assert_eq!(desk.asked_after_the_idle_time(), usize::from(!keeps), "{wait}");
    }
}

#[test]
fn the_next_turn_learns_which_windows_closed() {
    let mut desk = Desk::start(NOW);
    desk.show(&[("0x7", 0, None), ("0x8", 0, None)]);
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 1);
    desk.send();
    desk.show(&[("0x8", 0, None)]);
    let context = desk.context();
    assert_eq!(
        context["closed_while_idle"],
        json!([{ "id": "0x7", "app_id": "browser", "title": "Page" }])
    );
    desk.finish();
    desk.svc.on_wake(&mut desk.log);
    desk.send();
    desk.show(&[("0x8", 0, None)]);
    let context = desk.context();
    assert!(context.get("closed_while_idle").is_none(), "{context}");
}

#[test]
fn a_fulcrum_that_cannot_close_unseen_windows_is_not_asked_to() {
    let mut desk = Desk::start(3);
    desk.finish();
    assert_eq!(desk.asked_after_the_idle_time(), 0);
}
