use super::*;
use crate::agent::controller::ProjectPanel;
use crowbar_protocol::lever::{ProjectArchivePreview, ProjectSummary, ThreadEnding, ThreadSummary, WindowsClosing};
use serde_json::json;

fn closing(project: Option<&str>) -> Option<Box<WindowsClosing>> {
    Some(Box::new(WindowsClosing {
        revision: "r1".into(),
        end: ThreadEnding::Archive,
        project: project.map(str::to_owned),
        windows: vec!["Workspace 1: Editor — notes.txt".into()],
        count: 1,
        asked: true,
        paused: false,
    }))
}

fn changes(closing: Option<Box<WindowsClosing>>) -> AgentEvent {
    AgentEvent::ThreadChanges {
        threads: vec![ThreadSummary {
            closing,
            ..listed_thread("t-1", "First", "/home/person/Code/site")
        }],
        removed: vec![],
        finished: false,
    }
}

fn archived() -> AgentEvent {
    AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: false,
        warning: None,
        announced: false,
    }
}

fn answer(revision: &str, end: bool) -> ThreadAction {
    ThreadAction::AnswerClosing {
        thread: "t-1".into(),
        revision: revision.into(),
        end,
    }
}

#[test]
fn a_thread_that_waits_for_a_window_can_be_written_to_and_offers_undo_once_it_is_archived() {
    let mut ctrl = controller_with_two_threads();
    act(&mut ctrl, ThreadAction::Archive);
    assert!(ctrl.state().is_busy());
    ctrl.handle_event(changes(None));
    assert!(ctrl.state().is_busy(), "the list says nothing of it yet");
    ctrl.handle_event(changes(closing(None)));
    assert!(!ctrl.state().is_busy());
    assert_eq!(ctrl.state().thread(), Some("t-1"));

    ctrl.handle_event(AgentEvent::RowRefused {
        thread: "t-2".into(),
        message: "No title was written".into(),
    });
    ctrl.handle_event(archived());
    assert_eq!(ctrl.state().thread(), None);
    assert!(
        ctrl.render_snapshot()
            .undo
            .is_some_and(|undo| undo.contains("archived"))
    );
}

#[test]
fn a_thread_whose_windows_cannot_be_asked_can_be_written_to_however_often_it_is_archived() {
    let mut ctrl = controller_with_two_threads();
    let mut unasked = closing(None).unwrap();
    unasked.asked = false;
    for _ in 0..3 {
        act(&mut ctrl, ThreadAction::Archive);
        assert!(ctrl.state().is_busy());
        ctrl.handle_event(changes(Some(unasked.clone())));
        assert!(!ctrl.state().is_busy());
    }
}

#[test]
fn an_answer_goes_to_lever_and_a_kept_thread_is_as_it_was() {
    for end in [true, false] {
        let mut ctrl = controller_with_two_threads();
        act(&mut ctrl, ThreadAction::Archive);
        ctrl.handle_event(changes(closing(None)));
        let answer = answer("r1", end);
        let effects = act(&mut ctrl, answer.clone());
        assert!(has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::AnswerClosing { thread, revision, end: sent }
                if thread == "t-1" && revision == "r1" && *sent == end)
        ));
        assert!(effects.iter().any(|effect| matches!(effect, AgentEffect::Focus(_))));
        assert_eq!(ctrl.state().is_busy(), end);
        ctrl.handle_event(AgentEvent::Kept {
            thread: "t-1".into(),
            request: None,
        });
        assert!(!ctrl.state().is_busy());
        assert_eq!(ctrl.state().thread(), Some("t-1"));
        assert!(ctrl.render_snapshot().undo.is_none());
        ctrl.handle_event(AgentEvent::Disconnected);
        assert!(!has_command(&act(&mut ctrl, answer), |_| true));
    }
}

#[test]
fn an_answer_to_what_is_no_longer_shown_is_not_sent_and_holds_nothing_up() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(changes(closing(None)));
    act(&mut ctrl, answer("r1", true));
    assert!(ctrl.state().is_busy());
    let mut newer = closing(None).unwrap();
    newer.revision = "r2".into();
    ctrl.handle_event(changes(Some(newer)));
    assert!(!ctrl.state().is_busy(), "Lever shows the thread as it waits now");
    assert!(!has_command(&act(&mut ctrl, answer("r1", true)), |_| true));
    assert!(!ctrl.state().is_busy());
    assert!(
        has_command(&act(&mut ctrl, answer("r1", false)), |_| true),
        "keeping loses nothing"
    );
    assert!(has_command(&act(&mut ctrl, answer("r2", true)), |_| true));
}

#[test]
fn every_reply_to_an_answer_lets_the_thread_be_used_again() {
    for reply in [
        json!({"reply":"closing","thread":"t-1","revision":"r2","end":"archive","count":0,"asked":true}),
        json!({"reply":"closing","thread":"t-2","revision":"r2","end":"archive","project":"one","count":1}),
        json!({"reply":"kept","thread":"t-1"}),
        json!({"reply":"archived","thread":"t-1"}),
        json!({"reply":"deleted","thread":"t-1"}),
        json!({"reply":"error","code":"refused","message":"The desktop is not answering.","thread":"t-1"}),
        json!({"reply":"error","code":"working","message":"Stop this thread first.","thread":"t-1"}),
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(changes(closing(None)));
        act(&mut ctrl, answer("r1", true));
        assert!(ctrl.state().is_busy());
        let event = crate::agent::wire::agent_event_of_reply(serde_json::from_value(reply.clone()).unwrap());
        ctrl.handle_event(event.expect("the drawer hears it"));
        assert!(!ctrl.state().is_busy(), "{reply}");
    }
}

#[test]
fn a_request_that_only_begins_to_wait_holds_the_thread_until_the_list_says_so() {
    for refused_before in [false, true] {
        let mut ctrl = controller_with_two_threads();
        if refused_before {
            ctrl.handle_event(changes(closing(None)));
            act(&mut ctrl, answer("r1", true));
            ctrl.handle_event(AgentEvent::EndRefused {
                thread: "t-1".into(),
                code: crowbar_protocol::lever::ErrorCode::Refused,
                message: "The desktop is not answering.".into(),
            });
        }
        act(&mut ctrl, ThreadAction::Archive);
        let waits = json!({"reply":"closing","thread":"t-1","revision":"r1","end":"archive","count":1,"asked":true});
        let event = crate::agent::wire::agent_event_of_reply(serde_json::from_value(waits).unwrap());
        ctrl.handle_event(event.unwrap());
        assert!(ctrl.state().is_busy(), "{refused_before}");
        ctrl.handle_event(changes(closing(None)));
        assert!(!ctrl.state().is_busy());
    }
}

#[test]
fn an_answer_that_lever_cannot_check_is_refused_and_can_be_given_again() {
    let says = "The desktop is not answering, so Lever couldn’t check for open windows. Try again in a moment.";
    for project in [None, Some("one")] {
        for front in [true, false] {
            let mut ctrl = controller_with_two_threads();
            ctrl.handle_event(AgentEvent::Offer(sample_offer()));
            if !front {
                act(&mut ctrl, ThreadAction::New);
            }
            ctrl.handle_event(changes(closing(project)));
            act(&mut ctrl, answer("r1", true));
            ctrl.handle_event(AgentEvent::EndRefused {
                thread: "t-1".into(),
                code: crowbar_protocol::lever::ErrorCode::Refused,
                message: says.into(),
            });
            assert!(!ctrl.state().is_busy());
            assert_eq!(ctrl.state().error(), Some(says));
            let row = ctrl.state().threads().iter().find(|row| row.thread == "t-1").unwrap();
            assert_eq!(row.closing, closing(project), "the notice stays");
            assert!(has_command(&act(&mut ctrl, answer("r1", true)), |_| true));
        }
    }
}

#[test]
fn ending_the_windows_of_a_project_does_not_hold_up_the_thread_in_front() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(changes(closing(Some("one"))));
    let effects = act(&mut ctrl, answer("r1", true));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::AnswerClosing { end: true, .. }
    )));
    assert!(
        !ctrl.state().is_busy(),
        "a refused or attached archive leaves it as it is"
    );
}

fn books(id: &str) -> ProjectSummary {
    serde_json::from_value(json!({ "id": id, "name": id, "primary": format!("/work/{id}") })).unwrap()
}

fn review(ctrl: &mut AgentController, project: &str) {
    act(ctrl, ThreadAction::PreviewProjectArchive(project.into()));
    let ProjectPanel::ReviewArchive { request, .. } = &ctrl.project().panel else {
        panic!("no review");
    };
    let preview = ProjectArchivePreview {
        project: project.into(),
        revision: "r1".into(),
        request: Some(request.clone()),
        ..Default::default()
    };
    ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(preview)));
}

fn confirm(ctrl: &mut AgentController, project: &str) -> String {
    review(ctrl, project);
    let confirm = ThreadAction::ConfirmProjectArchive {
        project: project.into(),
        revision: "r1".into(),
    };
    act(ctrl, confirm);
    let (of, request) = ctrl.project().archive_request.clone().unwrap();
    assert_eq!(of, project);
    request
}

fn with_projects() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![books("one"), books("two")], None));
    ctrl
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ends {
    Archived,
    Kept,
    Refused,
}

const ENDS: [Ends; 3] = [Ends::Archived, Ends::Kept, Ends::Refused];

fn ends(ctrl: &mut AgentController, how: Ends, project: &str, request: Option<&str>) {
    let request = request.map(str::to_owned);
    ctrl.handle_event(match how {
        Ends::Archived => AgentEvent::ProjectArchived {
            project: project.into(),
            archive: Some("a1".into()),
            request,
        },
        Ends::Kept => AgentEvent::Kept {
            thread: "t-1".into(),
            request,
        },
        Ends::Refused if request.is_none() => AgentEvent::EndRefused {
            thread: "t-1".into(),
            code: "project-error".into(),
            message: "Work in this project changed.".into(),
        },
        Ends::Refused => AgentEvent::Error {
            code: "project-error".into(),
            message: "Work in this project changed.".into(),
            request,
        },
    });
    if how == Ends::Archived {
        let hidden = ProjectSummary {
            archive: Some("a1".into()),
            ..books(project)
        };
        ctrl.handle_event(AgentEvent::Projects(vec![hidden], vec![books("two")], None));
    }
}

fn says(ctrl: &AgentController, how: Ends) {
    let undo = ctrl.render_snapshot().undo.is_some();
    assert_eq!(undo, how == Ends::Archived, "{how:?}");
    let error = ctrl.state().error().is_some_and(|error| error.contains("changed"));
    assert_eq!(error, how == Ends::Refused, "{how:?}");
}

#[test]
fn a_project_that_waits_leaves_its_review_and_its_reply_still_counts() {
    for how in ENDS {
        let mut ctrl = with_projects();
        let request = confirm(&mut ctrl, "one");
        ctrl.handle_event(changes(closing(Some("another"))));
        assert!(ctrl.project().saving && ctrl.project_form_open());
        ctrl.handle_event(changes(closing(Some("one"))));
        assert!(!ctrl.project().saving && !ctrl.project_form_open());
        assert!(ctrl.project().archive_request.is_none());
        ends(&mut ctrl, how, "one", Some(&request));
        says(&ctrl, how);
    }
}

#[test]
fn a_project_that_waits_leaves_the_review_of_another_alone() {
    for how in ENDS {
        for confirmed in [true, false] {
            let mut ctrl = with_projects();
            let request = confirm(&mut ctrl, "one");
            ctrl.handle_event(changes(closing(Some("one"))));
            if confirmed {
                confirm(&mut ctrl, "two");
            } else {
                review(&mut ctrl, "two");
            }
            ctrl.handle_event(changes(closing(Some("one"))));
            assert_eq!(ctrl.project().saving, confirmed, "another request is still running");
            ends(&mut ctrl, how, "one", Some(&request));
            assert_eq!(ctrl.project().saving, confirmed);
            assert!(ctrl.project().error.is_none());
            assert!(matches!(&ctrl.project().panel,
                ProjectPanel::ReviewArchive { project, preview: Some(_), .. } if project == "two"));
            says(&ctrl, how);
        }
    }
}

#[test]
fn a_project_archived_again_while_it_waits_ends_with_its_last_request() {
    for listed_first in [true, false] {
        let mut ctrl = with_projects();
        let first = confirm(&mut ctrl, "one");
        ctrl.handle_event(changes(closing(Some("one"))));
        let second = confirm(&mut ctrl, "one");
        assert_ne!(first, second);
        if listed_first {
            ctrl.handle_event(changes(closing(Some("one"))));
        }
        ends(&mut ctrl, Ends::Kept, "one", Some(&first));
        if !listed_first {
            ctrl.handle_event(changes(closing(Some("one"))));
        }
        ends(&mut ctrl, Ends::Archived, "one", Some(&second));
        says(&ctrl, Ends::Archived);
    }
}

#[test]
fn a_project_kept_while_it_is_still_reviewed_can_be_archived_from_the_same_review() {
    let mut ctrl = with_projects();
    let request = confirm(&mut ctrl, "one");
    ends(&mut ctrl, Ends::Kept, "one", Some(&request));
    assert!(!ctrl.project().saving && ctrl.project().archive_request.is_none());
    assert!(ctrl.project().error.is_none());
    assert!(matches!(&ctrl.project().panel,
        ProjectPanel::ReviewArchive { project, preview: Some(_), .. } if project == "one"));
    let again = ThreadAction::ConfirmProjectArchive {
        project: "one".into(),
        revision: "r1".into(),
    };
    assert!(has_command(&act(&mut ctrl, again), |cmd| matches!(
        cmd,
        AgentCommand::ArchiveProject { .. }
    )));
}

#[test]
fn an_answer_for_a_request_the_drawer_does_not_know_still_says_how_it_ended() {
    for how in ENDS {
        for reviewing in [true, false] {
            let mut ctrl = with_projects();
            if reviewing {
                review(&mut ctrl, "two");
            }
            ctrl.handle_event(changes(closing(Some("one"))));
            act(&mut ctrl, answer("r1", true));
            ends(&mut ctrl, how, "one", None);
            says(&ctrl, how);
            assert_eq!(
                ctrl.project_form_open(),
                reviewing,
                "the review of another project stays"
            );
            assert!(ctrl.project().error.is_none());
        }
    }
}
