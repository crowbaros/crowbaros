use super::*;
use crate::agent::types::{Attachments, ThreadSummary};
use crate::agent::wire::parse_agent_event;
use crate::drawer::rows::{Activity, child_activity};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

fn hear(ctrl: &mut AgentController, frame: Value) -> Vec<AgentEffect> {
    ctrl.handle_event(parse_agent_event(&frame).unwrap_or_else(|| panic!("frame {frame}")))
}

fn link(parent: &str, task: &str) -> Value {
    json!({"access":"parent","mode":"full-access","thread":parent,"turn":1,"group":"work","task":task})
}

fn row(id: &str, parent: Option<&str>, stands: &str) -> Value {
    let mut row = json!({"thread":id,"title":format!("Work {id}"),"turns":1,
        "working":stands == "working","waiting":stands == "waiting"});
    if let Some(parent) = parent {
        row["parent"] = link(parent, id);
    }
    row
}

fn list(ctrl: &mut AgentController, rows: &[Value]) {
    hear(ctrl, json!({"event":"threads","threads":rows}));
}

fn branch(ctrl: &mut AgentController, middle: &str, low: &str) {
    list(
        ctrl,
        &[
            row("low", Some("middle"), low),
            row("middle", Some("top"), middle),
            row("beside", Some("top"), "working"),
            row("top", None, "done"),
            row("other", None, "working"),
        ],
    );
}

fn task(id: &str, parent_turn: u64, child_turn: u64, state: &str) -> Value {
    json!({"access":"parent","mode":"full-access","id":id,"group":"work","position":0,"turn":parent_turn,
        "instance":"work","model":"example","state":state,"started":1,
        "ended":(state != "working").then_some(9),"child":{"thread":id,"turn":child_turn}})
}

fn record(id: &str, parent: Option<&str>, turns: &Value) -> Value {
    let mut record = json!({"thread":id,"title":format!("Work {id}"),"mode":"full-access","turns":turns});
    if let Some(parent) = parent {
        record["parent"] = link(parent, id);
    }
    record
}

fn open(ctrl: &mut AgentController, mut child: Value, parent: Option<&Value>) {
    let id = child["thread"].as_str().unwrap().to_owned();
    if ctrl.state().thread() != Some(&id) {
        act(ctrl, ThreadAction::Open(id.clone()));
    }
    child["reply"] = json!("resumed");
    hear(ctrl, child);
    if let Some(parent) = parent {
        hear(ctrl, json!({"reply":"task-parent","thread":id,"parent":parent}));
    }
}

fn drawer() -> AgentController {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl
}

fn rows_shown(ctrl: &AgentController) -> Vec<&str> {
    ctrl.state().listed(false).map(|row| row.thread.as_str()).collect()
}

#[test]
fn an_open_delegate_rechecks_its_parent_when_only_the_thread_list_reports_restoration() {
    for full_list in [false, true] {
        let mut ctrl = drawer();
        let mut owner = row("owner", None, "done");
        owner["archived"] = json!(true);
        let child = row("child", Some("owner"), "done");
        list(&mut ctrl, &[owner.clone(), child.clone()]);
        let mut resumed = record(
            "child",
            Some("owner"),
            &json!([{"turn":1,"state":"done","message":"Edit"}]),
        );
        resumed["reply"] = json!("resumed");
        open(&mut ctrl, resumed.clone(), None);
        ctrl.handle_event(AgentEvent::Disconnected);
        let AgentEvent::Resumed(recorded) = parse_agent_event(&resumed).unwrap() else {
            unreachable!()
        };
        ctrl.handle_event(AgentEvent::Connected {
            status: status(true, true),
            resumed: Some(Box::new(recorded)),
            preserved_thread: None,
            resume_error: None,
        });
        hear(&mut ctrl, json!({"reply":"task-parent","thread":"child"}));
        hear(&mut ctrl, json!({"reply":"task-evidence","thread":"child"}));
        list(&mut ctrl, &[owner.clone(), child.clone()]);
        assert!(ctrl.render_snapshot().overlaps().is_empty());
        owner["archived"] = json!(false);
        let restored = if full_list {
            json!({"event":"threads","threads":[owner,child]})
        } else {
            json!({"event":"thread-changes","threads":[owner],"removed":[]})
        };
        let refresh = hear(&mut ctrl, restored.clone());
        assert!(
            refresh.iter().any(|effect| matches!(effect,
            AgentEffect::SendLeverCommand(AgentCommand::TaskParent { thread }) if thread == "child")),
            "{refresh:?}"
        );
        assert!(
            refresh.iter().any(|effect| matches!(effect,
            AgentEffect::SendLeverCommand(AgentCommand::TaskEvidence { thread }) if thread == "child")),
            "{refresh:?}"
        );
        let mut assignment = task("child", 1, 1, "done");
        assignment["overlaps"] = json!([{"thread":"owner","evidence":"reported","files":["current.md"],"count":1}]);
        let source = record(
            "owner",
            None,
            &json!([{"turn":1,"state":"done","message":"Continue","tasks":[assignment]}]),
        );
        hear(
            &mut ctrl,
            json!({"reply":"task-parent","thread":"child","parent":source}),
        );
        assert_eq!(ctrl.render_snapshot().overlaps()[0].files, ["current.md"]);
        let duplicate = hear(&mut ctrl, restored);
        assert!(!duplicate.iter().any(|effect| matches!(
            effect,
            AgentEffect::SendLeverCommand(AgentCommand::TaskParent { .. } | AgentCommand::TaskEvidence { .. })
        )));
    }
}

#[test]
fn an_open_delegate_follows_a_restored_parent_into_the_next_assignment() {
    let mut ctrl = drawer();
    let owner = row("owner", None, "done");
    let mut child = row("child", Some("owner"), "done");
    list(&mut ctrl, &[owner.clone(), child.clone()]);
    let mut initial = task("child", 1, 1, "done");
    initial["overlaps"] = json!([{"thread":"owner","evidence":"reported","files":["before.md"],"count":1}]);
    let source = record(
        "owner",
        None,
        &json!([{"turn":1,"state":"done","message":"Check","tasks":[initial]}]),
    );
    open(
        &mut ctrl,
        record(
            "child",
            Some("owner"),
            &json!([{"turn":1,"state":"done","message":"Fix"}]),
        ),
        Some(&source),
    );
    assert_eq!(ctrl.render_snapshot().overlaps()[0].files, ["before.md"]);
    let evidence = json!({"reply":"task-evidence","thread":"child","evidence":{"task":"child","outcome":"done",
        "checked":140,"assigned":{"turn":1,"answer_bytes":20}}});
    hear(&mut ctrl, evidence.clone());
    assert!(ctrl.render_snapshot().task_evidence.is_some());
    hear(&mut ctrl, json!({"event":"archived","thread":"owner","archived":true}));
    assert!(ctrl.render_snapshot().overlaps().is_empty());
    assert!(ctrl.render_snapshot().task_evidence.is_none());
    let restore = hear(&mut ctrl, json!({"event":"archived","thread":"owner","archived":false}));
    assert!(
        restore.iter().any(|effect| matches!(effect,
        AgentEffect::SendLeverCommand(AgentCommand::TaskParent {thread}) if thread == "child")),
        "{restore:?}"
    );
    assert!(
        restore.iter().any(|effect| matches!(effect,
        AgentEffect::SendLeverCommand(AgentCommand::TaskEvidence {thread}) if thread == "child")),
        "{restore:?}"
    );
    hear(&mut ctrl, evidence);
    assert!(ctrl.render_snapshot().task_evidence.is_some());
    hear(
        &mut ctrl,
        json!({"reply":"task-parent","thread":"child","parent":source}),
    );
    assert_eq!(ctrl.render_snapshot().overlaps()[0].files, ["before.md"]);
    hear(
        &mut ctrl,
        json!({"event":"message","thread":"owner","turn":2,"text":"Continue"}),
    );
    child["parent"]["task"] = json!("next");
    child["parent"]["turn"] = json!(2);
    list(&mut ctrl, &[owner, child]);
    assert!(ctrl.render_snapshot().overlaps().is_empty());
    let mut next = task("next", 2, 2, "working");
    next["child"]["thread"] = json!("child");
    next["overlaps"] = json!([{"thread":"owner","evidence":"reported","files":["next.md"],"count":1}]);
    hear(&mut ctrl, json!({"event":"task","thread":"owner","task":next}));
    assert_eq!(ctrl.render_snapshot().overlaps()[0].files, ["next.md"]);
}

#[test]
fn a_branch_has_one_row_whose_counts_and_questions_cover_every_level() {
    let mut ctrl = drawer();
    branch(&mut ctrl, "working", "waiting");
    assert_eq!(rows_shown(&ctrl), ["top", "other"]);
    let activity = child_activity(ctrl.state().threads(), &HashSet::new(), &HashSet::new());
    assert_eq!(activity.keys().copied().collect::<Vec<_>>(), ["top"]);
    let found = crate::drawer::rows::thread_row(&ctrl.state().threads()[3], &[], None, &[], None, false, 0)
        .with_child_activity(activity.get("top"), 0, 0);
    let notes: Vec<_> = found.child_notes.iter().map(|(_, note)| note.as_str()).collect();
    assert_eq!(notes, ["1 task waiting", "2 tasks working"]);

    let mut rows = vec![
        row("low", Some("middle"), "waiting"),
        row("middle", Some("top"), "done"),
    ];
    list(&mut ctrl, &rows);
    assert_eq!(rows_shown(&ctrl), ["middle"], "the thread at the top is gone");
    rows.push(row("top", None, "done"));
    rows[1]["archived"] = json!(true);
    list(&mut ctrl, &rows);
    assert_eq!(rows_shown(&ctrl), ["low", "top"], "the thread between them is archived");
    rows[1]["archived"] = json!(false);
    rows[1]["parent"]["independent"] = json!(true);
    list(&mut ctrl, &rows);
    assert_eq!(
        rows_shown(&ctrl),
        ["middle", "top"],
        "an independent thread takes its delegates along"
    );
}

#[derive(Clone, Debug)]
struct Node {
    parent: Option<usize>,
    side: bool,
    independent: bool,
    archived: bool,
    waiting: bool,
}

fn forest() -> impl Strategy<Value = Vec<Node>> {
    let node = (
        proptest::option::weighted(0.8, any::<prop::sample::Index>()),
        any::<[bool; 2]>(),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.15),
    );
    proptest::collection::vec(node, 1..12).prop_map(|nodes| {
        nodes
            .into_iter()
            .enumerate()
            .map(|(at, (parent, [side, waiting], independent, archived))| Node {
                parent: parent.map(|index| index.index(at + 1)).filter(|parent| *parent < at),
                side,
                independent,
                archived,
                waiting,
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn every_live_thread_is_counted_once_on_the_row_of_the_highest_thread_still_there(
        nodes in forest(), seed in any::<prop::sample::Index>(),
    ) {
        let mut rows: Vec<Value> = nodes.iter().enumerate().map(|(at, node)| {
            let mut value = row(&at.to_string(), None, if node.waiting { "waiting" } else { "done" });
            value["archived"] = json!(node.archived);
            if let Some(parent) = node.parent {
                if node.side {
                    value["side"] = json!({"thread":parent.to_string(),"turn":1,"independent":node.independent,"context":"handoff"});
                } else {
                    value["parent"] = link(&parent.to_string(), &at.to_string());
                    value["parent"]["independent"] = json!(node.independent);
                }
            }
            value
        }).collect();
        let turn = seed.index(rows.len());
        rows.rotate_left(turn);
        let AgentEvent::Threads { threads, .. } =
            parse_agent_event(&json!({"event":"threads","threads":rows})).unwrap() else { unreachable!() };
        let threads: Vec<ThreadSummary> = threads.into_iter().collect();
        let highest = |mut at: usize| {
            while !nodes[at].independent && let Some(parent) = nodes[at].parent && !nodes[parent].archived {
                at = parent;
            }
            at.to_string()
        };
        let attachments = Attachments::of(&threads);
        let mut counted: HashMap<String, usize> = HashMap::new();
        for thread in threads.iter().filter(|thread| !thread.archived) {
            let at: usize = thread.thread.parse().unwrap();
            let expected = highest(at);
            prop_assert_eq!(&attachments.originating(thread).thread, &expected);
            prop_assert_eq!(attachments.is_under(thread, &expected), expected != thread.thread);
            if thread.waiting && expected != thread.thread {
                *counted.entry(expected).or_default() += 1;
            }
        }
        let activity = child_activity(&threads, &HashSet::new(), &HashSet::new());
        for (id, activity) in &activity {
            let shown = crate::drawer::rows::thread_row(
                threads.iter().find(|thread| thread.thread == *id).unwrap(), &[], None, &[], None, false, 0,
            ).with_child_activity(Some(activity), 0, 0);
            let waiting = shown.child_notes.iter().find_map(|(_, note)| {
                note.ends_with("waiting").then(|| note.split(' ').next().unwrap().parse::<usize>().unwrap())
            });
            prop_assert_eq!(waiting, counted.remove(*id));
        }
        prop_assert!(counted.is_empty(), "{:?}", counted);
        let mut ctrl = drawer();
        ctrl.handle_event(AgentEvent::Threads { threads, finished: true });
        let shown = rows_shown(&ctrl);
        let once: BTreeSet<_> = shown.iter().copied().collect();
        prop_assert_eq!(shown.len(), once.len());
        let expected: BTreeSet<String> = nodes.iter().enumerate()
            .filter(|(_, node)| !node.archived && (node.parent.is_none() || node.independent || !node.side))
            .map(|(at, _)| highest(at)).collect();
        prop_assert_eq!(once, expected.iter().map(String::as_str).collect());
    }
}

#[test]
fn back_goes_up_one_level_at_a_time_with_the_direct_parent_beside() {
    let mut ctrl = drawer();
    branch(&mut ctrl, "done", "working");
    let mut lower = task("low", 1, 1, "working");
    lower["activity"] = json!("Reading");
    let top = record(
        "top",
        None,
        &json!([{"turn":1,"message":"Plan","state":"done",
        "tasks":[task("middle", 1, 1, "working")]}]),
    );
    let middle = record(
        "middle",
        Some("top"),
        &json!([{"turn":1,"message":"Split","state":"done","tasks":[lower]}]),
    );
    let low = record(
        "low",
        Some("middle"),
        &json!([{"turn":1,"message":"Read","state":"working"}]),
    );
    let beside = |ctrl: &AgentController| {
        let snapshot = ctrl.render_snapshot();
        snapshot
            .parent_state
            .as_ref()
            .and_then(|parent| parent.thread().map(str::to_owned))
    };
    open(&mut ctrl, low, Some(&middle));
    assert_eq!(beside(&ctrl).as_deref(), Some("middle"));
    ctrl.handle_intent(AgentIntent::Dismiss);
    open(&mut ctrl, middle, Some(&top));
    assert_eq!(ctrl.state().thread(), Some("middle"));
    assert_eq!(beside(&ctrl).as_deref(), Some("top"));
    ctrl.handle_intent(AgentIntent::Dismiss);
    open(&mut ctrl, top, None);
    assert_eq!((ctrl.state().thread(), beside(&ctrl)), (Some("top"), None));
}

#[test]
fn an_independent_side_shows_beside_its_delegate_and_an_attached_one_never_does() {
    for independent in [true, false] {
        let mut ctrl = drawer();
        let mut parent = record("aside", None, &json!([{"turn":1,"message":"Ask","state":"done"}]));
        parent["side"] = json!({"thread":"source","turn":1,"independent":independent,"context":"handoff"});
        let child = record(
            "child",
            Some("aside"),
            &json!([{"turn":1,"message":"Read","state":"working"}]),
        );
        open(&mut ctrl, child, Some(&parent));
        assert_eq!(ctrl.render_snapshot().parent_state.is_some(), independent);
    }
}

#[test]
fn a_stop_shows_as_stopping_on_everything_below_and_on_nothing_beside_it() {
    let every = |ctrl: &AgentController| {
        Activity::all(ctrl.state().threads(), ctrl.stopping_threads())
            .stopping
            .len()
    };
    let mut ctrl = drawer();
    branch(&mut ctrl, "done", "working");
    let middle = record(
        "middle",
        Some("top"),
        &json!([{"turn":1,"message":"Split","state":"done",
        "tasks":[task("low", 1, 1, "working")]}]),
    );
    let top = record(
        "top",
        None,
        &json!([{"turn":1,"message":"Plan","state":"done",
        "tasks":[task("middle", 1, 1, "working")]}]),
    );
    open(&mut ctrl, middle.clone(), Some(&top));
    let sent = ctrl.handle_intent(AgentIntent::StopTurn);
    assert!(has_command(&sent, |command| matches!(
        command, AgentCommand::Stop { thread, turn: None } if thread == "middle"
    )));
    assert!(ctrl.stopping_threads().contains("low"));
    assert!(!ctrl.stopping_threads().contains("beside") && every(&ctrl) == 1);

    let mut ctrl = drawer();
    branch(&mut ctrl, "done", "working");
    open(&mut ctrl, top, None);
    assert!(ctrl.state().can_stop_listed("top") && ctrl.state().can_stop_listed("middle"));
    ctrl.handle_intent(AgentIntent::StopGroup {
        parent: "top".into(),
        group: "work".into(),
    });
    assert!(ctrl.stopping_threads().contains("low"));
    assert!(!ctrl.stopping_threads().contains("beside") && !ctrl.stopping_threads().contains("other"));

    let mut ctrl = drawer();
    branch(&mut ctrl, "done", "working");
    ctrl.handle_intent(AgentIntent::StopListed("top".into()));
    assert!(ctrl.stopping_threads().contains("low") && ctrl.stopping_threads().contains("beside"));
    assert!(!ctrl.stopping_threads().contains("other"));
}

#[test]
fn stopping_a_group_leaves_later_work_of_a_member_that_has_ended_answerable() {
    for (ended, low_turns) in [("done", 1), ("failed", 1), ("stopped", 1), ("interrupted", 2)] {
        let mut ctrl = drawer();
        let mut low = row("low", Some("middle"), "waiting");
        low["turns"] = json!(low_turns);
        let mut middle = row("middle", Some("top"), "working");
        middle["turns"] = json!(2);
        list(
            &mut ctrl,
            &[
                low,
                middle,
                row("beside", Some("top"), "working"),
                row("under", Some("beside"), "working"),
                row("top", None, "done"),
            ],
        );
        let top = record(
            "top",
            None,
            &json!([{"turn":1,"message":"Plan","state":"done",
            "tasks":[task("middle", 1, 1, ended), task("beside", 1, 1, "working")]}]),
        );
        open(&mut ctrl, top, None);
        ctrl.handle_intent(AgentIntent::StopGroup {
            parent: "top".into(),
            group: "work".into(),
        });
        let stopping: BTreeSet<_> = ctrl.stopping_threads().iter().map(String::as_str).collect();
        assert_eq!(stopping, BTreeSet::from(["beside", "under"]), "{ended}");
    }
}

fn waiting(child_turn: u64, working: u32, awaited: bool) -> Value {
    let mut row = task("middle", 1, child_turn, "working");
    row["delegates"] = json!({"working":working,"awaited":awaited});
    row
}

#[test]
fn a_row_follows_a_child_from_its_first_answer_to_its_last_without_loading_the_thread_again() {
    let mut ctrl = drawer();
    let top = record(
        "top",
        None,
        &json!([{"turn":1,"message":"Plan","state":"done",
        "tasks":[task("middle", 1, 1, "working")]}]),
    );
    open(&mut ctrl, top, None);
    let told = |ctrl: &mut AgentController, task: &Value| {
        hear(ctrl, json!({"event":"task","thread":"top","task":task}));
        let row = &ctrl.state().turns()[0].tasks[0];
        (
            row.child.as_ref().unwrap().turn,
            row.delegates_status(),
            row.state.is_active(),
        )
    };
    let said = |text: &str| Some(text.to_owned());
    assert_eq!(
        told(&mut ctrl, &waiting(1, 2, false)),
        (1, said("2 delegates working"), true)
    );
    assert_eq!(
        told(&mut ctrl, &waiting(1, 2, true)),
        (1, said("Waiting for 2 delegates"), true)
    );
    assert_eq!(
        told(&mut ctrl, &waiting(1, 0, true)),
        (1, said("Waiting for its delegates"), true)
    );
    assert_eq!(told(&mut ctrl, &task("middle", 1, 2, "working")), (2, None, true));
    assert_eq!(
        told(&mut ctrl, &waiting(1, 2, true)),
        (2, None, true),
        "a late row changes nothing"
    );
    assert_eq!(told(&mut ctrl, &task("middle", 1, 2, "done")), (2, None, false));
}

fn evidence(turn: u64, outcome: &str) -> Value {
    json!({"reply":"task-evidence","thread":"middle","evidence":{"task":"middle","outcome":outcome,"checked":5,
        "assigned":{"turn":turn,"answer_bytes":20,"source":{"access":"read-only+never","observed":1,
            "folder_changed":true,"settings_changed":false}}}})
}

#[test]
fn an_answer_goes_back_only_from_the_last_turn_and_a_recheck_waits_for_it() {
    let mut ctrl = drawer();
    let first =
        json!({"turn":1,"message":"Split","state":"done","answer":"I gave it to two threads.","origin":"assignment"});
    let result = |state: &str| json!({"turn":2,"message":"Results for turn 1.","state":state,"answer":"Both agree.","origin":"task-result"});
    let mut top = record(
        "top",
        None,
        &json!([{"turn":1,"message":"Plan","state":"done","tasks":[waiting(1, 0, true)]}]),
    );
    let names = |ctrl: &AgentController| {
        let snapshot = ctrl.render_snapshot();
        let turns = ctrl.state().turns().iter();
        turns.map(|turn| snapshot.answer_name(turn)).collect::<Vec<_>>()
    };
    let draft = ThreadAction::DraftRecheck("middle".into());

    open(&mut ctrl, record("middle", Some("top"), &json!([first])), Some(&top));
    hear(&mut ctrl, evidence(1, "working"));
    assert!(!ctrl.state().can_stop());
    assert_eq!(names(&ctrl), ["Answer so far"]);
    assert!(act(&mut ctrl, draft.clone()).is_empty());
    assert!(ctrl.current_draft().is_empty());

    top["turns"][0]["tasks"] = json!([task("middle", 1, 2, "done")]);
    open(
        &mut ctrl,
        record("middle", Some("top"), &json!([first, result("done")])),
        Some(&top),
    );
    hear(&mut ctrl, evidence(2, "done"));
    assert_eq!(names(&ctrl), ["Earlier answer", "Task answer"]);
    assert!(!act(&mut ctrl, draft).is_empty());
    assert!(ctrl.current_draft().contains("turn 2"));

    top["turns"][0]["tasks"] = json!([waiting(2, 0, true)]);
    open(
        &mut ctrl,
        record("middle", Some("top"), &json!([first, result("done")])),
        Some(&top),
    );
    hear(&mut ctrl, evidence(2, "working"));
    assert!(ctrl.current_draft().contains("turn 2"));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !sent
            .iter()
            .any(|effect| matches!(effect, AgentEffect::SendLeverCommand(_))),
        "{sent:?}"
    );
    assert_eq!(
        ctrl.state().error(),
        Some("Wait for this thread to finish, then send the recheck again.")
    );
}

fn names_with(turns: &Value, parent: Option<&Value>, evidence: Option<Value>) -> Vec<&'static str> {
    let mut ctrl = drawer();
    open(&mut ctrl, record("middle", Some("top"), turns), parent);
    if let Some(evidence) = evidence {
        hear(&mut ctrl, evidence);
    }
    let snapshot = ctrl.render_snapshot();
    ctrl.state()
        .turns()
        .iter()
        .map(|turn| snapshot.answer_name(turn))
        .collect()
}

#[test]
fn an_answer_is_called_the_task_answer_only_when_something_says_so() {
    let turn = |number: u64, origin: &str| {
        let mut turn = json!({"turn":number,"message":"Go on","state":"done","answer":"Read."});
        if !origin.is_empty() {
            turn["origin"] = json!(origin);
        }
        turn
    };
    let went_on = json!([turn(1, "assignment"), turn(2, "task-result")]);
    let later = record("top", None, &json!([{"turn":70,"message":"Go on","state":"done"}]));
    for parent in [None, Some(&later)] {
        assert_eq!(names_with(&went_on, parent, None), ["Answer", "Answer"]);
        let told = Some(evidence(2, "done"));
        assert_eq!(names_with(&went_on, parent, told), ["Earlier answer", "Task answer"]);
        let told = Some(evidence(1, "done"));
        assert_eq!(names_with(&went_on, parent, told), ["Task answer", "Answer"]);
        let told = Some(evidence(2, "working"));
        assert_eq!(names_with(&went_on, parent, told), ["Earlier answer", "Answer so far"]);
        let mut other = evidence(2, "done");
        other["evidence"]["task"] = json!("another");
        assert_eq!(names_with(&went_on, parent, Some(other)), ["Answer", "Answer"]);

        let asked = json!([turn(1, "assignment"), turn(2, "")]);
        assert_eq!(names_with(&asked, parent, None), ["Task answer", "Follow-up"]);
        let mut gave = turn(1, "assignment");
        gave["tasks"] = json!([task("low", 1, 1, "working")]);
        assert_eq!(names_with(&json!([gave]), parent, None), ["Answer"]);
    }

    let again = json!([
        turn(1, "assignment"),
        turn(2, "task-result"),
        turn(3, "assignment"),
        turn(4, "")
    ]);
    let mut before = task("before", 1, 2, "done");
    before["group"] = json!("before");
    before["child"]["thread"] = json!("middle");
    for (known, names) in [
        (true, ["Earlier answer", "Task answer", "Task answer", "Follow-up"]),
        (false, ["Answer", "Answer", "Task answer", "Follow-up"]),
    ] {
        let mut tasks = vec![task("middle", 1, 3, "done")];
        if known {
            tasks.push(before.clone());
        }
        let top = record(
            "top",
            None,
            &json!([{"turn":1,"message":"Plan","state":"done","tasks":tasks}]),
        );
        assert_eq!(names_with(&again, Some(&top), None), names);
    }
}

#[test]
fn what_a_delegate_of_the_child_changed_leaves_no_comparison_to_offer() {
    for (changes, offered) in [
        (json!(null), true),
        (json!({"reported":["src/a.rs"],"reported_count":1}), false),
        (json!({"reported":["/tmp/note"],"reported_count":1}), true),
    ] {
        let mut ctrl = drawer();
        let mut lower = task("low", 1, 1, "done");
        lower["changes"] = changes;
        let middle = record(
            "middle",
            Some("top"),
            &json!([{"turn":1,"message":"Split","state":"done",
            "answer":"Done.","origin":"assignment","tasks":[lower]}]),
        );
        let top = record(
            "top",
            None,
            &json!([{"turn":1,"message":"Plan","state":"done",
            "tasks":[task("middle", 1, 1, "done")]}]),
        );
        open(&mut ctrl, middle, Some(&top));
        assert_eq!(ctrl.render_snapshot().may_have_evidence(), offered);
    }
}
