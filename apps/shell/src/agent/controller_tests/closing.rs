use super::*;
use crate::agent::controller::ProjectPanel;
use crowbar_protocol::lever::{ProjectArchivePreview, ProjectSummary, ThreadEnding, ThreadSummary, WindowsClosing};
use serde_json::json;

fn closing(project: Option<&str>) -> Option<Box<WindowsClosing>> {
    Some(Box::new(WindowsClosing {
        end: ThreadEnding::Archive,
        project: project.map(str::to_owned),
        windows: vec!["Editor — notes.txt".into()],
        count: 1,
        asked: true,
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
fn an_answer_goes_to_lever_and_a_kept_thread_is_as_it_was() {
    for end in [true, false] {
        let mut ctrl = controller_with_two_threads();
        act(&mut ctrl, ThreadAction::Archive);
        ctrl.handle_event(changes(closing(None)));
        let answer = ThreadAction::AnswerClosing {
            thread: "t-1".into(),
            end,
        };
        let effects = act(&mut ctrl, answer.clone());
        assert!(has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::AnswerClosing { thread, end: sent } if thread == "t-1" && *sent == end)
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
fn ending_the_windows_of_a_project_does_not_hold_up_the_thread_in_front() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(changes(closing(Some("one"))));
    let answer = ThreadAction::AnswerClosing {
        thread: "t-1".into(),
        end: true,
    };
    let effects = act(&mut ctrl, answer);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::AnswerClosing { end: true, .. }
    )));
    assert!(
        !ctrl.state().is_busy(),
        "a refused or attached archive leaves it as it is"
    );
}

#[test]
fn a_project_that_waits_leaves_its_review_and_its_reply_still_counts() {
    for kept in [true, false] {
        let mut ctrl = controller_with_two_threads();
        let project = json!({ "id": "one", "name": "Books", "primary": "/work/Books" });
        let project: ProjectSummary = serde_json::from_value(project).unwrap();
        ctrl.handle_event(AgentEvent::Projects(vec![], vec![project.clone()], None));
        act(&mut ctrl, ThreadAction::PreviewProjectArchive("one".into()));
        let ProjectPanel::ReviewArchive { request, .. } = &ctrl.project().panel else {
            panic!("no review");
        };
        let preview = ProjectArchivePreview {
            project: "one".into(),
            revision: "r1".into(),
            request: Some(request.clone()),
            ..Default::default()
        };
        ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(preview)));
        let confirm = ThreadAction::ConfirmProjectArchive {
            project: "one".into(),
            revision: "r1".into(),
        };
        act(&mut ctrl, confirm);
        let (_, request) = ctrl.project().archive_request.clone().unwrap();
        ctrl.handle_event(changes(closing(Some("another"))));
        assert!(ctrl.project().saving && ctrl.project_form_open());
        ctrl.handle_event(changes(closing(Some("one"))));
        assert!(!ctrl.project().saving && !ctrl.project_form_open());

        if kept {
            ctrl.handle_event(AgentEvent::Kept {
                thread: "t-1".into(),
                request: Some(request),
            });
            assert!(ctrl.project().archive_request.is_none());
            continue;
        }
        ctrl.handle_event(AgentEvent::ProjectArchived {
            project: "one".into(),
            archive: Some("a1".into()),
            request: Some(request),
        });
        let hidden = ProjectSummary {
            archive: Some("a1".into()),
            ..project
        };
        ctrl.handle_event(AgentEvent::Projects(vec![hidden], vec![], None));
        assert!(ctrl.render_snapshot().undo.is_some());
    }
}
