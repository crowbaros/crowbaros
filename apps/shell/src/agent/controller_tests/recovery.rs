use super::*;
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{RecoverTasks, RecoveryAction, TaskState};
use serde_json::{Value, json};

fn assignment(id: &str, position: u64, status: &str) -> Value {
    json!({"access":"files-only","mode":"read-only+never","id":id,"group":"check","turn":1,"position":position,"state":"interrupted","started":1,"ended":2,
        "instance":"work","model":"example","child":{"thread":id,"turn":1},
        "recovery":{"revision":4,"state":status}})
}

pub(super) fn parent() -> Value {
    json!({"thread":"parent","title":"Parent","turns":[{"turn":1,"state":"done","message":"Check",
        "tasks":[assignment("one",0,"unsent"),assignment("two",1,"uncertain"),assignment("three",2,"unsent")]}]})
}

fn open_parent() -> AgentController {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("parent".into()));
    let mut record = parent();
    record["reply"] = json!("resumed");
    ctrl.handle_event(parse_agent_event(&record).unwrap());
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
    ctrl
}

fn request(action: RecoveryAction) -> RecoverTasks {
    RecoverTasks {
        thread: "parent".into(),
        group: "check".into(),
        revision: 4,
        action,
    }
}

fn changed(task: Value) -> AgentEvent {
    parse_agent_event(&json!({"event":"task","thread":"parent","task":task})).unwrap()
}

#[test]
fn repeating_a_prompt_needs_a_matching_confirmation_and_preserves_the_parent_draft() {
    let mut ctrl = open_parent();
    let decision = request(RecoveryAction::SendAgain { task: "two".into() });
    let ask = ThreadAction::AskRepeat(decision.clone());
    let confirm = ThreadAction::RecoverTasks(decision.clone());
    let send = AgentEffect::SendLeverCommand(AgentCommand::RecoverTasks(decision));
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    assert!(!act(&mut ctrl, ask.clone()).contains(&send));
    assert!(ctrl.confirming_repeat());
    for other in [RecoveryAction::ResumeRemaining {}, RecoveryAction::ReturnResults {}] {
        assert!(act(&mut ctrl, ThreadAction::RecoverTasks(request(other))).is_empty());
        assert!(ctrl.confirming_repeat());
    }
    ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(!ctrl.confirming_repeat());
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    act(&mut ctrl, ask.clone());
    assert!(act(&mut ctrl, confirm.clone()).contains(&send));
    assert!(!ctrl.confirming_repeat());
    assert_eq!(ctrl.render_snapshot().recovering_group.as_deref(), Some("check"));
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    assert_eq!(ctrl.render_snapshot().draft, "Keep this draft");
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"error","code":"refused","message":"Other request.","request":"another"}))
            .unwrap(),
    );
    assert_eq!(ctrl.render_snapshot().recovering_group.as_deref(), Some("check"));
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"error","code":"refused","message":"Check access.","request":"check"}))
            .unwrap(),
    );
    assert!(ctrl.render_snapshot().recovering_group.is_none());
    assert_eq!(ctrl.state().error(), Some("Check access."));
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    act(&mut ctrl, ask);
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(!ctrl.confirming_repeat());
    assert!(act(&mut ctrl, confirm).is_empty());
}

#[test]
fn a_later_attempt_and_stop_clear_outdated_actions_without_losing_the_group() {
    let mut ctrl = open_parent();
    let remaining = request(RecoveryAction::ResumeRemaining {});
    let refused = request(RecoveryAction::Resume { task: "two".into() });
    assert!(act(&mut ctrl, ThreadAction::RecoverTasks(refused)).is_empty());
    let effects = act(&mut ctrl, ThreadAction::RecoverTasks(remaining.clone()));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::RecoverTasks(
            remaining.clone()
        )))
    );
    let mut update = assignment("one", 0, "held");
    update["child"]["turn"] = json!(2);
    update["state"] = json!("working");
    update["ended"] = Value::Null;
    update["recovery"]["revision"] = json!(5);
    ctrl.handle_event(changed(update));
    assert!(ctrl.render_snapshot().recovering_group.is_none());
    assert!(act(&mut ctrl, ThreadAction::RecoverTasks(remaining)).is_empty());
    ctrl.handle_event(changed(assignment("one", 0, "unsent")));
    let task = &ctrl.state().turns()[0].tasks[0];
    assert_eq!(task.state, TaskState::Working);
    assert_eq!(task.child.as_ref().unwrap().turn, 2);
    assert_eq!(ctrl.state().turns()[0].tasks.len(), 3);

    let mut ctrl = open_parent();
    let repeat = request(RecoveryAction::SendAgain { task: "two".into() });
    act(&mut ctrl, ThreadAction::AskRepeat(repeat.clone()));
    let mut stopped = assignment("one", 0, "suppressed");
    stopped["recovery"]["revision"] = json!(5);
    ctrl.handle_event(changed(stopped));
    assert!(!ctrl.confirming_repeat());
    assert!(act(&mut ctrl, ThreadAction::RecoverTasks(repeat)).is_empty());
    assert!(
        act(
            &mut ctrl,
            ThreadAction::RecoverTasks(request(RecoveryAction::ReturnResults {}))
        )
        .is_empty()
    );
}

#[test]
fn the_beside_view_uses_the_parent_and_never_substitutes_the_open_child() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("two".into()));
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"two",
        "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"two"},
        "turns":[{"turn":1,"state":"interrupted","message":"Check the limit"}]}))
        .unwrap(),
    );
    ctrl.handle_event(parse_agent_event(&json!({"reply":"task-parent","thread":"two","parent":parent()})).unwrap());
    let report = request(RecoveryAction::ReturnResults {});
    let mut invalid = report.clone();
    invalid.thread = "two".into();
    assert!(act(&mut ctrl, ThreadAction::RecoverTasks(invalid)).is_empty());
    let sent = act(&mut ctrl, ThreadAction::RecoverTasks(report.clone()));
    assert!(sent.contains(&AgentEffect::SendLeverCommand(AgentCommand::RecoverTasks(report))));
    assert_eq!(ctrl.state().thread(), Some("two"));
}

#[test]
fn a_child_can_return_its_own_results_while_its_parent_is_open_beside_it() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("two".into()));
    let mut task = assignment("other", 0, "held");
    task["group"] = json!("nested");
    task["state"] = json!("done");
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"two",
        "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"two"},
        "turns":[{"turn":1,"state":"done","message":"Check the chapter","tasks":[task]}]}))
        .unwrap(),
    );
    ctrl.handle_event(parse_agent_event(&json!({"reply":"task-parent","thread":"two","parent":parent()})).unwrap());
    let report = RecoverTasks {
        thread: "two".into(),
        group: "nested".into(),
        ..request(RecoveryAction::ReturnResults {})
    };
    let mut wrong = report.clone();
    wrong.thread = "parent".into();
    assert!(act(&mut ctrl, ThreadAction::RecoverTasks(wrong)).is_empty());
    let mut stale = report.clone();
    stale.revision -= 1;
    assert!(act(&mut ctrl, ThreadAction::RecoverTasks(stale)).is_empty());
    let sent = act(&mut ctrl, ThreadAction::RecoverTasks(report.clone()));
    assert!(sent.contains(&AgentEffect::SendLeverCommand(AgentCommand::RecoverTasks(report))));
    assert_eq!(ctrl.state().thread(), Some("two"));
}

#[test]
fn group_stop_closes_the_repeat_warning_before_a_late_confirmation_can_act() {
    for from_drawer in [true, false] {
        let mut ctrl = open_parent();
        let repeat = request(RecoveryAction::SendAgain { task: "two".into() });
        act(&mut ctrl, ThreadAction::AskRepeat(repeat.clone()));
        assert!(ctrl.confirming_repeat());
        if from_drawer {
            let effects = ctrl.handle_intent(AgentIntent::StopGroup {
                parent: "parent".into(),
                group: "check".into(),
            });
            assert!(
                effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::StopGroup {
                    thread: "parent".into(),
                    group: "check".into(),
                }))
            );
            assert!(!ctrl.confirming_repeat());
            assert!(act(&mut ctrl, ThreadAction::RecoverTasks(repeat.clone())).is_empty());
        }
        let mut stopped = assignment("one", 0, "suppressed");
        stopped["group_stopped"] = json!(true);
        stopped["recovery"]["revision"] = json!(5);
        ctrl.handle_event(changed(stopped));
        assert!(!ctrl.confirming_repeat());
        ctrl.handle_event(changed(assignment("one", 0, "unsent")));
        assert!(act(&mut ctrl, ThreadAction::AskRepeat(repeat.clone())).is_empty());
        assert!(act(&mut ctrl, ThreadAction::RecoverTasks(repeat)).is_empty());
        assert_eq!(ctrl.render_snapshot().draft, "Keep this draft");
    }
}
