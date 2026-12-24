use super::*;
use proptest::prelude::*;
use serde_json::Value;

const HELPER: &str = "helper-session";

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Prompt(String),
    Said(String),
    Act(String),
}

#[derive(Clone, Debug)]
enum Step {
    Prompt { text: String, begins: bool },
    Say(String),
    Act,
}

struct Told {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    thread: String,
    dir: TempDir,
}

impl Told {
    fn new() -> Self {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let send = json!({"op":"send","text":"look around"});
        let reply = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        let thread = reply["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "ask-first");
        Self {
            svc,
            handle,
            log,
            thread,
            dir,
        }
    }

    fn reopened(self) -> Self {
        let Self {
            svc, log, thread, dir, ..
        } = self;
        drop((svc, log));
        let (svc, handle, log, _) = build_service(&dir, full_capabilities(), None);
        Self {
            svc,
            handle,
            log,
            thread,
            dir,
        }
    }

    fn message(&self, role: &str, text: &str, begins: bool) -> HarnessEvent {
        HarnessEvent::SubagentMessage {
            thread_id: self.thread.clone(),
            harness_subagent_id: HELPER.into(),
            title: Some("Helper".into()),
            role: role.into(),
            text: text.into(),
            begins,
        }
    }

    fn act(&self, call: &str) -> HarnessEvent {
        HarnessEvent::SubagentAct {
            thread_id: self.thread.clone(),
            harness_subagent_id: HELPER.into(),
            subagent_title: None,
            harness_call_id: call.into(),
            kind: Some("command".into()),
            title: Some(call.into()),
            state: Some("done".into()),
            detail: None,
        }
    }

    fn tell(&mut self, events: impl IntoIterator<Item = HarnessEvent>) -> Vec<Value> {
        self.handle.push_events(events);
        let broadcasts = self.svc.on_harness_readable(&mut self.log).broadcasts;
        broadcasts.into_iter().map(|event| event.message.clone()).collect()
    }

    fn recorded(&mut self) -> Value {
        let resume = json!({"op":"resume","thread":self.thread});
        let reply = self.svc.handle_request(2, true, false, &resume, &mut self.log).reply;
        reply.unwrap()["turns"][0]["subagents"][0].clone()
    }
}

fn heard(events: &[Value]) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    let mut acts = Vec::new();
    for event in events {
        if event["event"] == "subagent-act" {
            acts.push(event.clone());
        } else if event["event"] == "subagent-text" {
            match messages.last_mut() {
                Some(last) if last["role"] == event["role"] && last["order"] == event["order"] => {
                    last["text"] = json!(
                        [&last["text"], &event["text"]]
                            .map(|text| text.as_str().unwrap())
                            .concat()
                    );
                }
                _ => messages.push(event.clone()),
            }
        }
    }
    json!({"messages":messages,"acts":acts})
}

fn shown(subagent: &Value) -> Vec<Item> {
    let number = |value: &Value| usize::try_from(value.as_u64().unwrap()).unwrap();
    let mut acts = subagent["acts"].as_array().unwrap().iter().peekable();
    let act = |act: &Value| Item::Act(act["title"].as_str().unwrap().to_owned());
    let mut items = Vec::new();
    let mut said = 0;
    for message in subagent["messages"].as_array().unwrap() {
        let text = message["text"].as_str().unwrap();
        while let Some(before) = acts.next_if(|act| number(&act["order"]) < number(&message["order"])) {
            items.push(act(before));
        }
        if message["role"] == "prompt" {
            items.push(Item::Prompt(text.to_owned()));
            continue;
        }
        let mut from = 0;
        while let Some(within) = acts.next_if(|act| number(&act["at"]) < said + text.len()) {
            let to = number(&within["at"]) - said;
            items.push(Item::Said(text[from..to].trim().to_owned()));
            items.push(act(within));
            from = to;
        }
        items.push(Item::Said(text[from..].trim().to_owned()));
        said += text.len();
    }
    items.extend(acts.map(act));
    items.retain(|item| *item != Item::Said(String::new()));
    items
}

fn expected(steps: &[Step]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut last = 0;
    for (index, step) in steps.iter().enumerate() {
        match (step, items.get_mut(last)) {
            (Step::Prompt { text, begins: false }, Some(Item::Prompt(joined))) => {
                if joined != text {
                    joined.push_str(text);
                }
                continue;
            }
            (Step::Say(text), Some(Item::Said(joined))) => {
                joined.push_str(text);
                continue;
            }
            _ => {}
        }
        let first = items.iter().all(|item| matches!(item, Item::Act(_)));
        let (at, item) = match step {
            Step::Prompt { text, .. } => (if first { 0 } else { items.len() }, Item::Prompt(text.clone())),
            Step::Say(text) => (items.len(), Item::Said(text.clone())),
            Step::Act => (items.len(), Item::Act(format!("act-{index}"))),
        };
        items.insert(at, item);
        last = at;
    }
    items
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        ("[aé]{1,2}", any::<bool>()).prop_map(|(text, begins)| Step::Prompt { text, begins }),
        "[bü]{1,3}".prop_map(Step::Say),
        Just(Step::Act),
    ]
}

fn events_of(told: &Told, steps: &[Step]) -> Vec<HarnessEvent> {
    let event = |(index, step): (usize, &Step)| match step {
        Step::Prompt { text, begins } => told.message("prompt", text, *begins),
        Step::Say(text) => told.message("answer", text, false),
        Step::Act => told.act(&format!("act-{index}")),
    };
    steps.iter().enumerate().map(event).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn what_a_subagent_is_told_says_and_does_shows_once_in_the_order_it_came(
        steps in proptest::collection::vec(step(), 1..14),
    ) {
        let mut told = Told::new();
        let events = events_of(&told, &steps);
        let live = told.tell(events);
        let expected = expected(&steps);
        prop_assert_eq!(shown(&heard(&live)), expected.clone());
        let record = told.recorded();
        prop_assert_eq!(shown(&record), expected.clone());
        let mut told = told.reopened();
        prop_assert_eq!(told.recorded()["messages"].clone(), record["messages"].clone());
        prop_assert_eq!(shown(&told.recorded()), expected);
    }
}

#[test]
fn a_new_prompt_stands_after_what_came_before_it_and_apart_from_the_prompt_before() {
    let mut told = Told::new();
    let events = [
        told.message("prompt", "Check the worker", true),
        told.message("answer", "Looking.", false),
        told.act("read"),
        told.act("grep"),
        told.message("prompt", "Now run the tests", true),
        told.message("prompt", "And the lints", true),
        told.act("test"),
    ];
    let live = told.tell(events);
    let expected = [
        Item::Prompt("Check the worker".into()),
        Item::Said("Looking.".into()),
        Item::Act("read".into()),
        Item::Act("grep".into()),
        Item::Prompt("Now run the tests".into()),
        Item::Prompt("And the lints".into()),
        Item::Act("test".into()),
    ];
    assert_eq!(shown(&heard(&live)), expected);
    let record = told.recorded();
    assert_eq!(shown(&record), expected);
    let orders: Vec<_> = record["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["order"])
        .collect();
    assert_eq!(orders, [0, 1, 4, 5]);
    assert_eq!(shown(&told.reopened().recorded()), expected);
}

#[test]
fn pieces_of_the_first_prompt_join_after_an_act_that_came_before_it() {
    let mut told = Told::new();
    let events = [
        told.act("read"),
        told.message("prompt", "Check ", true),
        told.message("prompt", "the ", false),
        told.message("prompt", "worker", false),
        told.act("grep"),
        told.message("prompt", "Now run the tests", false),
    ];
    let live = told.tell(events);
    let expected = [
        Item::Prompt("Check the worker".into()),
        Item::Act("read".into()),
        Item::Act("grep".into()),
        Item::Prompt("Now run the tests".into()),
    ];
    assert_eq!(shown(&heard(&live)), expected);
    let record = told.recorded();
    assert_eq!(shown(&record), expected);
    let orders: Vec<_> = record["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["order"])
        .collect();
    assert_eq!(orders, [0, 3]);
    assert_eq!(shown(&told.reopened().recorded()), expected);
}

#[test]
fn text_held_back_from_a_prompt_joins_that_prompt_and_no_other() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    for held in ["iV", png] {
        let mut told = Told::new();
        let events = [
            told.message("prompt", &format!("First {held}"), true),
            told.act("read"),
            told.message("prompt", held, true),
            told.act("grep"),
            told.message("prompt", "Third", true),
            told.message("answer", "Done.", false),
        ];
        let live = told.tell(events);
        let kept = if held == png { "[PNG image omitted]" } else { held };
        let record = told.recorded();
        let messages = record["messages"].as_array().unwrap();
        let texts: Vec<_> = messages.iter().map(|m| m["text"].as_str().unwrap()).collect();
        assert_eq!(texts, [&format!("First {kept}"), kept, "Third", "Done."]);
        assert_eq!(shown(&heard(&live)), shown(&record));
        assert_eq!(
            shown(&record)[1..4],
            [
                Item::Act("read".into()),
                Item::Prompt(kept.into()),
                Item::Act("grep".into())
            ]
        );
    }
}

#[test]
fn a_subagent_recorded_with_no_order_opens_as_it_was_and_takes_new_prompts_after_it() {
    let mut told = Told::new();
    let events = [
        told.message("prompt", "Check the worker", true),
        told.message("answer", "Looking.", false),
        told.act("read"),
    ];
    told.tell(events);
    let db = rusqlite::Connection::open(told.dir.0.join("lever.db")).unwrap();
    db.execute_batch("UPDATE subagent_messages SET place = NULL").unwrap();
    let mut told = told.reopened();
    let old = json!([{"role":"prompt","text":"Check the worker"},{"role":"answer","text":"Looking."}]);
    assert_eq!(told.recorded()["messages"], old);

    let thread = told.thread.clone();
    let send = json!({"op":"send","thread":thread,"text":"go on"});
    told.svc.handle_request(3, true, false, &send, &mut told.log);
    drive_init_and_session(&mut told.svc, &told.handle, &mut told.log, &thread, "main", "ask-first");
    let events = [
        told.message("answer", "Still looking.", false),
        told.message("prompt", "Now run the tests", true),
        told.act("test"),
    ];
    let live = told.tell(events);
    let texts: Vec<_> = live.iter().filter(|event| event["event"] == "subagent-text").collect();
    assert_eq!(texts[0].get("order"), None);
    assert_eq!(texts[1]["order"], 3);
    let record = told.recorded();
    assert_eq!(record["messages"][1]["text"], "Looking.\n\nStill looking.");
    assert_eq!(record["messages"][1].get("order"), None);
    assert_eq!(record["messages"][2]["text"], "Now run the tests");
    assert_eq!(record["acts"][1]["order"], 4);
}
