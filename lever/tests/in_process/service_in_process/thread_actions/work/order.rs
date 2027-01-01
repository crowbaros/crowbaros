use super::asking::{
    FULL, WORKSPACE, answer_models, answer_models_asked, answer_models_without, ask_before, asks, assign, by_person,
    offer_model, parent_on, parent_reports, receipt, serve_fleet, with,
};
use super::groups::open_on;
use super::*;

mod copies;
mod holds;
mod nested;
mod project_queue;
mod reads;
mod starting;
mod waiting;

const SESSIONS: [&str; 3] = ["first", "second", "third"];

struct Plan {
    working: Working,
    ids: Vec<String>,
    shown: Vec<Value>,
    notes: Vec<String>,
    told: Vec<Value>,
    heard: Option<u64>,
}

fn step(instance: &str, name: &str, after: &[u32]) -> Value {
    let mut step = with(instance, &json!({"purpose":name,"brief":format!("{name} now.")}));
    if !after.is_empty() {
        step["after"] = json!(after);
    }
    step
}

fn three(orders: [&[u32]; 3]) -> Vec<Value> {
    ["Check the API", "Check the tests", "Write the summary"]
        .into_iter()
        .zip(orders)
        .map(|(name, after)| step("fake", name, after))
        .collect()
}

fn request(report: &str, assignments: &[Value]) -> Value {
    json!({"key":"plan","report":report,"assignments":assignments})
}

impl Plan {
    fn new(mode: &str, report: &str, assignments: &[Value]) -> Self {
        Self::on(parent_on(HarnessKind::OpenCode, mode), report, assignments)
    }

    fn on(working: Working, report: &str, assignments: &[Value]) -> Self {
        Self::allowed(working, report, assignments, "once")
    }

    fn allowed(working: Working, report: &str, assignments: &[Value], answer: &str) -> Self {
        let mut plan = Self {
            working,
            ids: Vec::new(),
            shown: Vec::new(),
            notes: Vec::new(),
            told: Vec::new(),
            heard: None,
        };
        let given = plan.give_and_answer(&request(report, assignments), answer);
        let tasks = given["tasks"].as_array().unwrap();
        plan.ids = tasks
            .iter()
            .map(|task| task["task"].as_str().unwrap().to_owned())
            .collect();
        plan.working.child = plan.child(0).unwrap();
        plan
    }

    fn give(&mut self, request: &Value) -> Value {
        self.give_and_answer(request, "once")
    }

    fn give_and_answer(&mut self, request: &Value, answer: &str) -> Value {
        let pair = &mut self.working.pair;
        let call = tool(pair, "main", "delegate", request.clone());
        let outcome = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
        let card = outcome
            .broadcasts
            .into_iter()
            .find(|event| event.message["event"] == "request")
            .map(|event| event.message);
        let reply = match (outcome.reply, card) {
            (Some(reply), _) => reply,
            (None, Some(card)) => {
                assert_eq!(pair.answer(&card, answer)["reply"], "ok");
                self.shown.push(card);
                self.working.pair.next()
            }
            (None, None) => pair.next(),
        };
        receipt(&reply)
    }

    fn wake(&mut self) {
        let pair = &mut self.working.pair;
        for effects in [
            pair.service.on_harness_readable(&mut pair.log),
            pair.service.on_probe_ready(&mut pair.log),
            pair.service.on_wake(&mut pair.log),
        ] {
            for event in effects.broadcasts {
                match event.message["event"].as_str() {
                    Some("request") => self.shown.push(event.message),
                    Some("task") => self.told.push(event.message["task"].clone()),
                    Some("note") => self.notes.push(event.message["text"].as_str().unwrap().to_owned()),
                    _ => {}
                }
            }
        }
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + LIMIT;
        while !done(self) {
            assert!(Instant::now() < deadline, "{what}: {}", self.states());
            self.wake();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn rest(&mut self) {
        for _ in 0..25 {
            self.wake();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn row(&mut self, index: usize) -> Value {
        let history = json!({"op":"tasks","thread":self.working.parent});
        let tasks = person(&mut self.working.pair, &history);
        let id = self.ids[index].as_str();
        let mut rows = tasks["tasks"].as_array().unwrap().iter();
        rows.find(|task| task["id"] == id).unwrap().clone()
    }

    fn states(&mut self) -> String {
        (0..self.ids.len())
            .map(|index| {
                let row = self.row(index);
                format!("{} {}; ", row["state"], row["error"])
            })
            .collect()
    }

    fn child(&self, index: usize) -> Option<String> {
        let child = self
            .working
            .text("SELECT child_thread FROM tasks WHERE id=?1", &self.ids[index]);
        (!child.is_empty()).then_some(child)
    }

    fn started(&mut self, index: usize) -> String {
        self.until("a task starts", |plan| plan.child(index).is_some());
        self.child(index).unwrap()
    }

    fn open(&mut self, index: usize) -> String {
        let child = self.started(index);
        let model = self.row(index)["model"].as_str().unwrap().to_owned();
        let mode = self.working.text("SELECT mode FROM threads WHERE id=?1", &child);
        open_on(&mut self.working, &child, SESSIONS[index], &mode, &model);
        self.working.prompt_in(&child, 1).unwrap_or_else(|| self.states())
    }

    fn ends(&mut self, index: usize, answer: &str, outcome: TurnOutcome) {
        let child = self.child(index).unwrap();
        self.working.pair.harness.push_events([
            HarnessEvent::TextChunk {
                thread_id: child.clone(),
                text: answer.into(),
            },
            HarnessEvent::PromptFinished {
                thread_id: child,
                turn: 1,
                outcome,
            },
        ]);
        self.until("a task ends", |plan| plan.row(index).get("ended").is_some());
    }

    fn finish(&mut self, index: usize, answer: &str) {
        self.open(index);
        self.ends(index, answer, TurnOutcome::Done);
    }

    fn fail(&mut self, index: usize) {
        self.open(index);
        self.ends(index, "", TurnOutcome::Failed("It broke.".into()));
    }

    fn never_starts(&mut self, index: usize, reason: &str) {
        self.until("a task ends", |plan| plan.row(index).get("ended").is_some());
        let row = self.row(index);
        assert_eq!(row["state"], "failed", "{row}");
        assert_eq!(row["error"], reason, "{row}");
        assert!(row["after"].is_array() && row.get("child").is_none(), "{row}");
        assert_eq!(self.child(index), None);
    }

    fn waits(&mut self, index: usize) {
        self.rest();
        let row = self.row(index);
        assert_eq!(row["state"], "starting", "{row}");
        assert_eq!(self.child(index), None);
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let call = tool(&self.working.pair, "main", name, arguments);
        self.working.pair.response(&call)
    }

    fn takes_notice(&mut self) -> String {
        let parent = self.working.parent.clone();
        let mut notice = None;
        self.until("a notice", |plan| {
            let calls = plan.working.pair.harness.calls();
            notice = calls.into_iter().find_map(|call| match call {
                RecordedCall::Steer {
                    thread_id, steer, text, ..
                } if thread_id == parent && Some(steer) > plan.heard => Some((steer, text)),
                _ => None,
            });
            notice.is_some()
        });
        let (steer, text) = notice.unwrap();
        self.heard = Some(steer);
        self.working
            .pair
            .harness
            .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
        self.wake();
        text
    }

    fn end_parent(&mut self, turn: u64) {
        let parent = self.working.parent.clone();
        self.working.end(&parent, turn);
    }

    fn report(&mut self, turn: u64) -> (String, Vec<Value>) {
        let parent = self.working.parent.clone();
        let text = self.working.prompt_in(&parent, turn).unwrap();
        let evidence = text.lines().find(|line| line.starts_with('[')).unwrap();
        let evidence = serde_json::from_str(evidence).unwrap();
        (text, evidence)
    }

    fn parent_turns(&self) -> String {
        self.working.text(
            "SELECT count(*)||'' FROM turns WHERE thread_id=?1",
            &self.working.parent,
        )
    }

    fn restart(
        self,
        make: impl FnOnce(Store, &FakeHarnessHandle, PathBuf, &std::path::Path, &mut Log) -> Service,
    ) -> Self {
        let Self { working, ids, .. } = self;
        let Working {
            mut pair,
            parent,
            child,
        } = working;
        let path = pair.db.path().unwrap().to_owned();
        pair.service
            .shutdown(&mut Log::open(pair._dir.0.join("before.log")).unwrap())
            .unwrap();
        pair.harness = FakeHarnessHandle::new(full_capabilities());
        let store = Store::open(std::path::Path::new(&path), unix_now()).unwrap();
        pair.service = make(
            store,
            &pair.harness,
            pair.fulcrum.sock.clone(),
            &pair._dir.0,
            &mut pair.log,
        );
        Self {
            working: Working { pair, parent, child },
            ids,
            shown: Vec::new(),
            notes: Vec::new(),
            told: Vec::new(),
            heard: None,
        }
    }
}

fn change_instance(plan: &mut Plan, id: &str, change: impl FnOnce(&mut Value)) {
    let pair = &mut plan.working.pair;
    let listed = by_person(pair, &json!({"op":"instances"}));
    let instances = listed["instances"].as_array().unwrap();
    let mut instance = instances.iter().find(|one| one["id"] == id).unwrap().clone();
    change(&mut instance);
    let reply = by_person(pair, &json!({"op":"update-instance","instance":instance}));
    assert_eq!(reply["reply"], "instance", "{reply}");
}

fn refresh(pair: &mut Pair, instance: &str) {
    pair.harness.take_calls();
    let read = json!({"op":"models","instance":instance,"cwd":pair.project,"refresh":true});
    let asked = pair.service.handle_request(3, true, false, &read, &mut pair.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
}

impl Working {
    fn wait_for_notification(&mut self, thread: &str, note: &str, repeat: bool) {
        let reply = self.calls_tool(
            thread,
            "set_wait",
            json!({"on":"notification_arrived","app":thread,"note":note,"repeat":repeat}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
    }

    fn notify_wait(&mut self, thread: &str) {
        let listed = person(&mut self.pair, &json!({"op":"waits","thread":thread}));
        assert_eq!(listed["waits"][0]["on"], "notification_arrived", "{listed}");
        notify(&mut self.pair.service, &mut self.pair.log, thread);
    }
}

fn time_waits() -> [Value; 4] {
    [
        json!({"on":"time","in_minutes":60,"note":"Check the chapter."}),
        json!({"on":"time","at":unix_now()+7200,"note":"Check the chapter."}),
        json!({"on":"time","every_minutes":30,"note":"Check the chapter."}),
        json!({"on":"time","at":"09:00","weekdays":["monday"],"note":"Check the chapter."}),
    ]
}

fn cannot_schedule(work: &mut Working, session: &str) {
    for time in time_waits() {
        let reply = work.asks(session, "set_wait", time).unwrap_err();
        refused(&reply, "Delegates cannot schedule");
    }
    assert_eq!(work.pair.count("requests WHERE state='waiting'"), 0);
    assert_eq!(work.pair.count("waits WHERE kind='time'"), 0);
}
