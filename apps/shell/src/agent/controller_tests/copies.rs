use super::*;
use crate::agent::controller::FolderAction;
use crate::agent::wire::parse_agent_event;
use serde_json::{Value, json};

const PROJECT: &str = "/work/tide";
const COPY: &str = "/state/copies/c-one";

fn hear(ctrl: &mut AgentController, frame: &Value) -> Vec<AgentEffect> {
    ctrl.handle_event(parse_agent_event(frame).unwrap_or_else(|| panic!("frame {frame}")))
}

fn link() -> Value {
    json!({"access":"parent","mode":"full-access","thread":"parent","turn":1,"group":"work","task":"fix"})
}

fn own_copy() -> Value {
    json!({"copy_id":"c-one","copy_path":COPY,"copy_source":PROJECT,"copy_branch":"lever/c-one"})
}

fn with_copy(mut value: Value, copied: bool) -> Value {
    if copied {
        let fields = own_copy().as_object().unwrap().clone();
        value.as_object_mut().unwrap().extend(fields);
    }
    value
}

fn rows(copied: bool) -> Value {
    json!({"event":"threads","threads":[
        {"thread":"parent","title":"Fix it","project":"tide","cwd":PROJECT},
        with_copy(json!({"thread":"child","title":"Save the count","project":"tide","parent":link(),
            "cwd":if copied { COPY } else { PROJECT }}), copied)]})
}

fn turn(acts: &Value) -> Value {
    json!({"turn":1,"message":"Check retry","state":"done","answer":"**The count resets.** Save it.","acts":acts,
        "origin":"assignment"})
}

fn child_opened(copied: bool, acts: &Value) -> Value {
    json!({"reply":"resumed","thread":"child","cwd":if copied { COPY } else { PROJECT },"mode":"full-access",
        "parent":link(),"turns":[turn(acts)]})
}

fn open_child(
    copied: bool,
    parent_in: Option<&str>,
    task: &Value,
    acts: &Value,
) -> (AgentController, Vec<AgentEffect>) {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    let mut effects = hear(&mut ctrl, &rows(copied));
    effects.extend(act(&mut ctrl, ThreadAction::Open("child".into())));
    effects.extend(hear(&mut ctrl, &child_opened(copied, acts)));
    if let Some(folder) = parent_in {
        let mut given = json!({"access":"parent","mode":"full-access","id":"fix","group":"work","position":0,"turn":1,
                "instance":"work","model":"example","state":"done","started":1,"ended":9,
                "child":{"thread":"child","turn":1}});
        given.as_object_mut().unwrap().extend(task.as_object().unwrap().clone());
        effects.extend(hear(
            &mut ctrl,
            &json!({"reply":"task-parent","thread":"child","parent":{"reply":"resumed","thread":"parent","cwd":folder,
                "turns":[{"turn":1,"message":"Fix it","state":"done","tasks":[given]}]}}),
        ));
    }
    (ctrl, effects)
}

fn listed(id: &str) -> Value {
    json!({"source_available":true,"working_available":true,"copy":{"id":id,"project":"tide","key":id,"start":"current",
        "created_at":1,"files":3,"bytes":9,"source":{"path":PROJECT,"identity":"1:2"},
        "working":{"path":format!("/state/copies/{id}"),"identity":"1:3"},
        "exclusions":[{"reason":"ignored","count":2,"examples":["target","dist"]}]}})
}

fn sought(effects: &[AgentEffect]) -> Vec<&str> {
    let sought = effects.iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::FindCopy { project, copy }) => {
            assert_eq!(project, "tide");
            Some(copy.as_str())
        }
        _ => None,
    });
    sought.collect()
}

fn found(id: &str) -> AgentEvent {
    AgentEvent::CopyFound(serde_json::from_value(listed(id)["copy"].clone()).unwrap())
}

fn open(ctrl: &mut AgentController, thread: &str, copy: Option<&str>) -> Vec<AgentEffect> {
    let mut effects = act(ctrl, ThreadAction::Open(thread.into()));
    let mut opened = child_opened(copy.is_some(), &json!([]));
    opened["thread"] = json!(thread);
    if copy.is_none() {
        opened["parent"] = Value::Null;
    }
    effects.extend(hear(ctrl, &opened));
    effects
}

const FACTS: &str = "Made from: Current work\nLeft out 2 ignored items (target, dist).";

#[test]
fn the_copy_of_an_open_child_is_looked_up_once_and_apart_from_other_requests() {
    let nothing = json!({});
    let (_, effects) = open_child(false, Some(PROJECT), &nothing, &json!([]));
    assert!(sought(&effects).is_empty());

    let (mut ctrl, effects) = open_child(true, Some(PROJECT), &nothing, &json!([]));
    assert_eq!(sought(&effects), ["c-one"]);
    let shared = |effect: &AgentEffect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::ProjectCopies(query)) if query.id.is_some());
    assert!(!effects.iter().any(shared));
    assert!(ctrl.render_snapshot().own_copy_facts.is_none());
    assert!(sought(&hear(&mut ctrl, &rows(true))).is_empty());
    let heard = ctrl.handle_event(found("c-one"));
    assert!(heard.iter().any(|effect| matches!(effect, AgentEffect::NotifyDrawer)));
    assert_eq!(ctrl.render_snapshot().own_copy_facts.as_deref(), Some(FACTS));
    assert!(sought(&hear(&mut ctrl, &rows(true))).is_empty());
    open(&mut ctrl, "parent", None);
    assert!(sought(&open(&mut ctrl, "child", Some(COPY))).is_empty());
    assert_eq!(ctrl.render_snapshot().own_copy_facts.as_deref(), Some(FACTS));
}

#[test]
fn a_copy_that_was_not_found_is_looked_up_again_when_its_child_opens_again() {
    let nothing = json!({});
    let (mut ctrl, _) = open_child(true, Some(PROJECT), &nothing, &json!([]));
    assert!(sought(&hear(&mut ctrl, &rows(true))).is_empty());
    open(&mut ctrl, "parent", None);
    assert_eq!(sought(&open(&mut ctrl, "child", Some(COPY))), ["c-one"]);
    act(&mut ctrl, ThreadAction::List);
    assert_eq!(sought(&open(&mut ctrl, "child", Some(COPY))), ["c-one"]);

    ctrl.handle_event(AgentEvent::Disconnected);
    let mut again = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    again.extend(hear(&mut ctrl, &rows(true)));
    again.extend(open(&mut ctrl, "child", Some(COPY)));
    assert_eq!(sought(&again), ["c-one"]);
}

#[test]
fn two_children_opened_quickly_each_get_what_their_copy_was_made_from() {
    let (mut ctrl, _) = open_child(true, Some(PROJECT), &json!({}), &json!([]));
    let mut both = rows(true);
    let mut second = both["threads"][1].clone();
    second["thread"] = json!("second");
    second["copy_id"] = json!("c-two");
    both["threads"].as_array_mut().unwrap().push(second);
    hear(&mut ctrl, &both);
    assert_eq!(sought(&open(&mut ctrl, "second", Some("c-two"))), ["c-two"]);
    ctrl.handle_event(found("c-one"));
    assert!(ctrl.render_snapshot().own_copy_facts.is_none());
    ctrl.handle_event(found("c-two"));
    assert_eq!(ctrl.render_snapshot().own_copy_facts.as_deref(), Some(FACTS));
    open(&mut ctrl, "child", Some(COPY));
    assert_eq!(ctrl.render_snapshot().own_copy_facts.as_deref(), Some(FACTS));
}

#[test]
fn a_list_of_copies_never_takes_the_answer_about_an_open_childs_copy() {
    let (mut ctrl, _) = open_child(true, Some(PROJECT), &json!({}), &json!([]));
    hear(
        &mut ctrl,
        &json!({"reply":"projects","projects":[{"id":"tide","name":"Tide","primary":PROJECT}]}),
    );
    act(&mut ctrl, ThreadAction::NewInProject("tide".into()));
    act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
    ctrl.handle_event(found("c-one"));
    let picker = ctrl.render_snapshot().folder_picker.unwrap();
    assert!(picker.busy() && picker.copies.is_empty());
    hear(
        &mut ctrl,
        &json!({"reply":"project-copies","copies":[listed("c-two"),listed("c-three")]}),
    );
    let picker = ctrl.render_snapshot().folder_picker.unwrap();
    assert!(!picker.busy());
    assert_eq!(picker.copies.len(), 2);
}

#[test]
fn a_recheck_in_a_copy_reads_the_folder_the_work_was_given_in() {
    let nothing = json!({});
    let current = "the current files.";
    let project = |folder: &str| format!("the project as it is now in {folder}. Read there and change nothing in it.");
    let above = "/state/copies/c-parent/docs";
    for (given_in, against) in [
        (None, current.to_owned()),
        (Some(PROJECT), project(PROJECT)),
        (Some(above), project(above)),
    ] {
        for (bytes, asks) in [
            (
                30,
                format!(
                    "In turn 1 you wrote “The count resets.” Recheck this against {against} What changed and what still holds?"
                ),
            ),
            (
                0,
                format!("Check the assignment from turn 1 against {against} What did you find?"),
            ),
        ] {
            let (mut ctrl, _) = open_child(given_in.is_some(), Some(PROJECT), &nothing, &json!([]));
            hear(
                &mut ctrl,
                &json!({"reply":"task-evidence","thread":"child","evidence":{"task":"fix","outcome":"done","checked":140,
                    "folder":given_in,"assigned":{"turn":1,"answer_bytes":bytes}}}),
            );
            act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
            assert_eq!(ctrl.current_draft(), asks, "{given_in:?}");
        }
    }
}

#[test]
fn an_edit_before_the_newest_brief_still_counts_in_a_copy_and_nowhere_else() {
    let detail = json!([{"path":"worker.py","diff":"+1"}]).to_string();
    let edit = json!([{"act":"a","kind":"edit","title":"Change files","state":"done","detail":detail}]);
    for copied in [false, true] {
        let mut opened = child_opened(copied, &edit);
        let mut again = turn(&json!([]));
        again["turn"] = json!(2);
        opened["turns"].as_array_mut().unwrap().push(again);
        let (mut ctrl, _) = open_child(copied, None, &json!({}), &edit);
        assert!(!ctrl.render_snapshot().may_have_evidence());
        hear(&mut ctrl, &opened);
        assert_eq!(ctrl.render_snapshot().may_have_evidence(), !copied);
    }
}

#[test]
fn a_child_in_a_copy_has_no_evidence_once_it_edited_the_copy_or_the_folder_it_came_from() {
    let nothing = json!({});
    let wrote = |path: &str| {
        let detail = json!([{"path":path,"diff":"+1"}]).to_string();
        json!([{"act":"a","kind":"edit","title":"Change files","state":"done","detail":detail}])
    };
    let changed = |path: &str| json!({"changes":{"reported":[path],"reported_count":1}});
    for (copied, path, expected) in [
        (true, "/work/tide/worker.py", false),
        (true, "/state/copies/c-one/worker.py", false),
        (true, "/work/tide-old/worker.py", true),
        (false, "/state/copies/c-one/worker.py", true),
        (false, "/work/tide/worker.py", false),
    ] {
        let (ctrl, _) = open_child(copied, Some(PROJECT), &nothing, &wrote(path));
        assert_eq!(ctrl.render_snapshot().may_have_evidence(), expected, "{copied} {path}");
    }
    for (copied, path, expected) in [
        (true, "worker.py", false),
        (true, "/work/tide/worker.py", false),
        (true, "/tmp/notes.md", true),
        (false, "/work/tide/worker.py", true),
    ] {
        let (ctrl, _) = open_child(copied, Some(PROJECT), &changed(path), &json!([]));
        assert_eq!(ctrl.render_snapshot().may_have_evidence(), expected, "{copied} {path}");
    }
}

#[test]
fn a_removed_copy_stays_readable_without_a_lookup_or_another_send() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    let mut threads = rows(true);
    threads["threads"][1]["copy_removed"] = json!(true);
    let mut effects = hear(&mut ctrl, &threads);
    effects.extend(open(&mut ctrl, "child", Some(COPY)));
    assert!(sought(&effects).is_empty());
    assert_eq!(ctrl.state().turns().len(), 1);
    assert_eq!(
        ctrl.render_snapshot().send_blocker(),
        Some(crowbar_protocol::lever::COPY_REMOVED)
    );
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep going".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !sent
            .iter()
            .any(|effect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::Send { .. })))
    );
    assert_eq!(ctrl.render_snapshot().draft, "Keep going");
}

#[test]
fn choosing_and_unselecting_a_copy_or_change_repaints_without_a_focus_change() {
    use crate::agent::controller::IntegrationChoice as Choice;
    use crate::agent::types::CopyResponse;
    let (mut ctrl, _) = open_child(true, None, &json!({}), &json!([]));
    open(&mut ctrl, "parent", None);
    let effects = act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Manage));
    let (key, target) = effects
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::ManageCopies { key, target, .. }) => Some((key, target)),
            _ => None,
        })
        .unwrap();
    let copy = listed("c-one")["copy"].clone();
    let page = json!({"target":target,"copies":[{"copy":copy,"bytes":100,"work":"clean"}],"discard":false});
    ctrl.handle_event(AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Review(serde_json::from_value(page).unwrap())),
    });
    let choose = |choice| ThreadAction::WorkFolder(FolderAction::Integrate(choice));
    let toggle = |ctrl: &mut AgentController, choice: Choice| {
        for _ in 0..3 {
            let effects = act(ctrl, choose(choice.clone()));
            assert!(effects.iter().any(|effect| matches!(effect, AgentEffect::NotifyDrawer)));
            assert!(!effects.iter().any(|effect| matches!(effect, AgentEffect::Focus(_))));
        }
    };
    toggle(&mut ctrl, Choice::Copy("c-one".into()));
    let key = act(&mut ctrl, choose(Choice::Compare))
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::Integrate { key, .. }) => Some(key),
            _ => None,
        })
        .unwrap();
    let comparison = json!({"type":"compared","destination":copy["source"],"other_acts":0,"incomplete":false,
        "sources":[{"copy":"c-one","thread":"child","folder":copy["working"],"start":"earlier","revision":"latest"}],
        "changes":[{"id":"edit","path":"chapter.txt","kind":"modified","line":1,"copy":"c-one","detail":"-noon\n+nine\n"}]});
    ctrl.handle_event(AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Integration {
            view: Box::new(serde_json::from_value(comparison).unwrap()),
            check: None,
        }),
    });
    toggle(&mut ctrl, Choice::Keep("edit".into()));
}

#[test]
fn closing_a_review_or_receiving_a_stale_answer_never_confirms_a_new_removal() {
    use crate::agent::types::CopyResponse;
    use crowbar_protocol::lever::ReviewCopies;
    let (mut ctrl, _) = open_child(true, None, &json!({}), &json!([]));
    open(&mut ctrl, "parent", None);
    let target = ReviewCopies::Group { group: "work".into() };
    let ask = |ctrl: &mut AgentController| {
        let action = ThreadAction::WorkFolder(FolderAction::Review(target.clone()));
        let effects = act(ctrl, action);
        effects
            .into_iter()
            .find_map(|effect| match effect {
                AgentEffect::SendLeverCommand(AgentCommand::ManageCopies {
                    key,
                    confirmation: None,
                    ..
                }) => Some(key),
                _ => None,
            })
            .unwrap()
    };
    let first = ask(&mut ctrl);
    act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Close));
    let second = ask(&mut ctrl);
    assert_ne!(first, second);
    let review = |key: String| {
        let page = json!({"target":target,"copies":[{"copy":listed("c-one")["copy"],"bytes":100,"work":"clean"}],
            "confirmation":key,"discard":false});
        AgentEvent::CopiesChecked {
            key,
            result: Ok(CopyResponse::Review(serde_json::from_value(page).unwrap())),
        }
    };
    ctrl.handle_event(review(first.clone()));
    assert!(ctrl.render_snapshot().folder_picker.unwrap().busy());
    ctrl.handle_event(review(second.clone()));
    let confirm = |token: &str| {
        ThreadAction::WorkFolder(FolderAction::ConfirmRemoval {
            confirmation: token.into(),
            discard: false,
        })
    };
    let picker = ctrl.render_snapshot().folder_picker.unwrap();
    let review = picker.review.as_ref().unwrap();
    assert!(!review.consequence().contains("thread"));
    let removal = |effects: Vec<AgentEffect>| {
        effects.into_iter().find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::ManageCopies {
                key,
                confirmation: Some(_),
                ..
            }) => Some(key),
            _ => None,
        })
    };
    assert!(removal(act(&mut ctrl, confirm(&first))).is_none());
    let key = removal(act(&mut ctrl, confirm(&second))).unwrap();
    assert!(removal(act(&mut ctrl, confirm(&second))).is_none());
    ctrl.handle_event(AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Removed(vec!["c-one".into()])),
    });
    assert_eq!(
        ctrl.render_snapshot().folder_picker.unwrap().removed.as_deref(),
        Some("Copy removed. Thread history stays available.")
    );
}
