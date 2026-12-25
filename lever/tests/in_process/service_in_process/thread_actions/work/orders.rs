use super::asking::{FULL, assign, parent_on, receipt, request};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    End(usize),
    Finish,
    Read(usize),
    Ask,
}

struct Scene<'a> {
    working: &'a mut Working,
    asked_in: u64,
    middle: String,
    below: Vec<String>,
    ended: [bool; 2],
    read: [bool; 2],
}

impl<'a> Scene<'a> {
    fn new(working: &'a mut Working, report: &str) -> Self {
        let top = working.parent.clone();
        let latest = "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1";
        let mut asked_in: u64 = working.text(latest, &top).parse().unwrap();
        if working.turn_state(&top, asked_in) != "working" {
            let next = json!({"op":"send","thread":top,"text":"Next chapter"});
            assert_eq!(person(&mut working.pair, &next)["reply"], "sent");
            asked_in += 1;
            assert!(working.prompt_in(&top, asked_in).is_some());
        }
        let mut catalog = one_model_catalog(MODEL);
        let high = EffortOption {
            id: "high".into(),
            name: "High".into(),
        };
        catalog.efforts.insert(MODEL.into(), vec![high]);
        working.pair.selected(HarnessEvent::CatalogUpdated {
            thread_id: top.clone(),
            catalog: Some(catalog),
            current_model: None,
            current_mode: None,
            effort_changed: false,
        });
        let (middle, _) = working.child_of(&top, "count", &assign("fake"));
        let mut two = request("two", &[assign("fake"), assign("fake")]);
        two["report"] = json!(report);
        let given = receipt(&working.calls_tool(&middle, "delegate", two));
        let below = [0, 1].map(|at| given["tasks"][at]["child"].as_str().unwrap().to_owned());
        for child in &below {
            working.opens(child, 1, MODEL);
        }
        Self {
            working,
            asked_in,
            middle,
            below: below.into(),
            ended: [false; 2],
            read: [false; 2],
        }
    }

    fn number(&self, sql: &str) -> u64 {
        self.working
            .pair
            .db
            .query_row(sql, [&self.middle], |row| row.get::<_, i64>(0))
            .unwrap() as u64
    }

    fn turn(&self) -> u64 {
        self.number("SELECT max(turn_number) FROM turns WHERE thread_id=?1")
    }

    fn assigned(&self) -> u64 {
        self.number("SELECT child_turn FROM tasks WHERE child_thread=?1")
    }

    fn busy(&self) -> bool {
        self.working.turn_state(&self.middle, self.turn()) == "working"
    }

    fn settles(&mut self) {
        loop {
            self.working.rows_until(|_| true);
            let turn = self.turn();
            if self.busy() {
                let calls = self.working.pair.harness.calls();
                let sent = |call: &RecordedCall| {
                    matches!(call, RecordedCall::SendPrompt { thread_id, turn: sent, .. }
                        if *thread_id == self.middle && *sent == turn)
                };
                if calls.iter().any(sent) {
                    return;
                }
                let middle = self.middle.clone();
                self.working.prompt_in(&middle, turn).unwrap();
                continue;
            }
            let given = person(&mut self.working.pair, &json!({"op":"tasks","thread":self.middle}));
            let returning = given["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|task| task["return_pending"] == true);
            let queued =
                "SELECT count(*) FROM queued WHERE thread_id=?1 AND state IN ('queued','steering','confirming')";
            if !returning && self.number(queued) == 0 {
                return;
            }
        }
    }

    fn takes(&mut self, step: Step) {
        let middle = self.middle.clone();
        match step {
            Step::End(at) => {
                let child = self.below[at].clone();
                self.working.finishes(&child, 1);
                self.ended[at] = true;
            }
            Step::Finish if self.busy() => {
                self.working.finishes(&middle, self.turn());
            }
            Step::Read(at) if self.busy() => {
                let task = self
                    .working
                    .text("SELECT id FROM tasks WHERE child_thread=?1", &self.below[at]);
                let counts = self.turn() == self.assigned() && self.reports(at) == 0;
                let read = self.working.calls_tool(&middle, "task_result", json!({"task":task}));
                assert_eq!(read["ok"], true, "{read}");
                self.read[at] |= counts;
            }
            Step::Ask => {
                let ask = json!({"op":"send","thread":middle,"text":"How far is it?"});
                let reply = person(&mut self.working.pair, &ask);
                assert_ne!(reply["reply"], "error", "{reply}");
            }
            Step::Finish | Step::Read(_) => return,
        }
        self.settles();
    }

    fn reports(&self, at: usize) -> u64 {
        let answer = format!("Answer 1 of {}.", self.below[at]);
        self.number(&format!(
            "SELECT count(*) FROM turns WHERE thread_id=?1 AND origin='task-result' AND instr(message,'{answer}')"
        ))
    }

    fn checks(&self, trace: &str) {
        let done = self.working.task_of(&self.middle) != "working";
        let arrived = [0, 1].map(|at| self.reports(at) == 1 || self.read[at]);
        assert!(!done || arrived == [true; 2], "{trace}: the task ended early");
        for at in [0, 1] {
            let times = self.reports(at) + u64::from(self.read[at]);
            assert!(times <= 1, "{trace}: result {at} came {times} times");
        }
    }
}

fn orders(rest: &[Step], order: &mut Vec<Step>, found: &mut Vec<Vec<Step>>) {
    if rest.is_empty() {
        found.push(order.clone());
    }
    for (at, step) in rest.iter().enumerate() {
        let possible = match step {
            Step::Read(task) => order.contains(&Step::End(*task)),
            Step::End(1) => order.contains(&Step::End(0)),
            _ => true,
        };
        if possible {
            let mut rest = rest.to_vec();
            order.push(rest.remove(at));
            orders(&rest, order, found);
            order.pop();
        }
    }
}

#[test]
fn every_order_of_endings_reads_and_questions_brings_each_result_once_and_ends_the_task_after_the_last() {
    use Step::{Ask, End, Finish, Read};
    let mut all = Vec::new();
    for chosen in 0..7 {
        let more = [Ask, Read(0), Read(1)].into_iter().enumerate();
        let mut steps = vec![End(0), End(1), Finish];
        steps.extend(more.filter(|(bit, _)| chosen & 1 << bit != 0).map(|(_, step)| step));
        orders(&steps, &mut Vec::new(), &mut all);
    }
    assert_eq!(all.len(), 102);
    std::thread::scope(|threads| {
        for part in all.chunks(all.len().div_ceil(4)) {
            threads.spawn(move || {
                for orders in part.chunks(2) {
                    let mut working = parent_on(HarnessKind::OpenCode, FULL);
                    working.pair.harness.set_decline_steer(true);
                    for (at, order) in orders.iter().enumerate() {
                        replay(&mut working, order, if at % 2 == 0 { "each" } else { "group" });
                        working.pair.harness.take_calls();
                    }
                }
            });
        }
    });
}

fn replay(working: &mut Working, order: &[Step], report: &str) {
    let trace = format!("{report} {order:?}");
    let mut scene = Scene::new(working, report);
    for step in order {
        scene.takes(*step);
        scene.checks(&trace);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while scene.busy() || scene.working.task_of(&scene.middle) == "working" {
        scene.takes(Step::Finish);
        scene.settles();
        scene.checks(&trace);
        assert!(Instant::now() < deadline, "{trace}: the task stays open");
    }
    assert_eq!(scene.ended, [true; 2]);
    let (middle, asked_in) = (scene.middle.clone(), scene.asked_in);
    assert_eq!(scene.working.task_of(&middle), "done", "{trace}");
    let answers = scene.assigned();
    let last = scene.number(
        "SELECT max(coalesce(t.return_turn,t.read_turn)) FROM tasks t JOIN task_groups g ON g.id=t.group_id
         WHERE g.parent_thread=?1",
    );
    assert_eq!(answers, last, "{trace}");

    let top = working.parent.clone();
    working.finishes(&top, asked_in);
    let returned = working.prompt_in(&top, asked_in + 1).unwrap();
    assert!(
        returned.contains(&format!("Answer {answers} of {middle}.")),
        "{trace}: {returned}"
    );
    working.finishes(&top, asked_in + 1);
    working.rows_until(|_| true);
    let latest = "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1";
    assert_eq!(working.text(latest, &top), (asked_in + 1).to_string(), "{trace}");
}
