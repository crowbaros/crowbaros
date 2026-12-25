use super::*;
use crate::agent::controller::FolderAction;
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::ProjectCopies;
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

fn asked(effects: &[AgentEffect]) -> Vec<ProjectCopies> {
    let asked = effects.iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::ProjectCopies(query)) => Some(query.clone()),
        _ => None,
    });
    asked.collect()
}

#[test]
fn an_open_child_with_its_own_copy_is_asked_about_once_and_no_list_takes_the_answer() {
    let nothing = json!({});
    let (_, effects) = open_child(false, Some(PROJECT), &nothing, &json!([]));
    assert_eq!(asked(&effects), []);

    let (mut ctrl, effects) = open_child(true, Some(PROJECT), &nothing, &json!([]));
    let by_id = ProjectCopies {
        project: "tide".into(),
        before: None,
        id: Some("c-one".into()),
    };
    assert_eq!(asked(&effects), std::slice::from_ref(&by_id));
    assert!(ctrl.render_snapshot().own_copy_facts.is_none());
    assert_eq!(asked(&hear(&mut ctrl, &rows(true))), []);
    hear(&mut ctrl, &json!({"reply":"project-copies","copies":[listed("c-one")]}));
    let facts = "Made from: Current work\nLeft out 2 ignored items (target, dist).";
    assert_eq!(ctrl.render_snapshot().own_copy_facts.as_deref(), Some(facts));
    assert_eq!(asked(&hear(&mut ctrl, &rows(true))), []);

    let (mut ctrl, _) = open_child(true, Some(PROJECT), &nothing, &json!([]));
    hear(
        &mut ctrl,
        &json!({"reply":"projects","projects":[{"id":"tide","name":"Tide","primary":PROJECT}]}),
    );
    act(&mut ctrl, ThreadAction::NewInProject("tide".into()));
    let list = act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
    assert!(asked(&list).iter().all(|query| query.id.is_none()) && !asked(&list).is_empty());
    hear(&mut ctrl, &json!({"reply":"project-copies","copies":[listed("c-one")]}));
    let picker = ctrl.render_snapshot().folder_picker.unwrap();
    assert!(picker.busy() && picker.copies.is_empty());
    hear(
        &mut ctrl,
        &json!({"reply":"project-copies","copies":[listed("c-two"),listed("c-three")]}),
    );
    let picker = ctrl.render_snapshot().folder_picker.unwrap();
    assert!(!picker.busy());
    assert_eq!(picker.copies.len(), 2);

    let (mut ctrl, _) = open_child(true, Some(PROJECT), &nothing, &json!([]));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let mut again = hear(&mut ctrl, &rows(true));
    again.extend(act(&mut ctrl, ThreadAction::Open("child".into())));
    again.extend(hear(&mut ctrl, &child_opened(true, &json!([]))));
    assert_eq!(asked(&again), [by_id]);
}

#[test]
fn a_recheck_in_a_copy_reads_the_folder_the_work_was_given_in() {
    let nothing = json!({});
    let current = "the current files.";
    let project = |folder: &str| format!("the project as it is now in {folder}. Read there and change nothing in it.");
    for (copied, parent_in, against) in [
        (false, Some(PROJECT), current.to_owned()),
        (true, Some(PROJECT), project(PROJECT)),
        (true, Some("/state/copies/c-parent"), project("/state/copies/c-parent")),
        (true, None, project(PROJECT)),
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
            let (mut ctrl, _) = open_child(copied, parent_in, &nothing, &json!([]));
            hear(
                &mut ctrl,
                &json!({"reply":"task-evidence","thread":"child","evidence":{"task":"fix","outcome":"done","checked":140,
                    "assigned":{"turn":1,"answer_bytes":bytes}}}),
            );
            act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
            assert_eq!(ctrl.current_draft(), asks, "{copied} {parent_in:?}");
        }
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
