// SPDX-License-Identifier: MIT
mod clone;

use super::*;
use crate::agent::controller::ProjectPanel;
use crowbar_protocol::lever::ProjectSummary;

fn saved(id: &str, primary: &str) -> ProjectSummary {
    ProjectSummary {
        id: id.into(),
        name: "Books".into(),
        primary: primary.into(),
        folders: vec![],
    }
}

fn listing(path: &str, repository: Option<&str>) -> AgentEvent {
    AgentEvent::Dirs(DirListing {
        path: path.into(),
        home: "/home/person".into(),
        parent: None,
        repository: repository.map(str::to_owned),
        entries: Vec::new(),
    })
}

#[test]
fn open_and_extend_a_project_before_a_harness_or_a_thread_exists() {
    let mut ctrl = AgentController::new(true);
    ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            harness_started: false,
            harnesses: Vec::new(),
            harness_ids: Vec::new(),
            ..status(false, false)
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(ctrl.state().needs_first_run_card() && ctrl.state().no_harness());
    let opened = act(&mut ctrl, ThreadAction::AddProject);
    assert!(opened.contains(&AgentEffect::ProjectFormOpened));
    assert!(ctrl.project_form_open());
    assert!(!has_command(&opened, |_| true));
    assert!(!has_command(&act(&mut ctrl, ThreadAction::ConfirmMakeProject), |_| {
        true
    }));
    let browse = act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    assert!(has_command(
        &browse,
        |cmd| matches!(cmd, AgentCommand::ListDirs { path, exact: false } if path.as_deref() == Some("~"))
    ));
    ctrl.handle_event(listing("/work/Books/part", Some("/work/Books")));
    assert_eq!(ctrl.project().repository.as_deref(), Some("/work/Books"));
    let use_dir = |s: &str| ThreadAction::UseProjectFolder(s.into());
    assert!(!has_command(&act(&mut ctrl, use_dir("/work/Books")), |_| true));
    let browse = act(&mut ctrl, ThreadAction::BrowseProjectDir("/work/Books".into()));
    assert!(has_command(
        &browse,
        |cmd| matches!(cmd, AgentCommand::ListDirs { path, exact: true } if path.as_deref() == Some("/work/Books"))
    ));
    assert!(!has_command(&act(&mut ctrl, use_dir("/work/Books/part")), |_| true));
    ctrl.handle_event(listing("/work/Books", Some("/work/Books")));
    assert_eq!(ctrl.project().repository, None);
    let open = act(&mut ctrl, use_dir("/work/Books"));
    assert!(has_command(
        &open,
        |cmd| matches!(cmd, AgentCommand::OpenProject { path, create: false, expected_identity: None } if path == "/work/Books")
    ));
    assert!(ctrl.project().saving);
    assert!(!has_command(&act(&mut ctrl, use_dir("/work/Books")), |_| true));
    let project = saved("one", "/work/Books");
    ctrl.handle_event(AgentEvent::ProjectSaved(Some(project.id.clone())));
    ctrl.handle_event(AgentEvent::Projects(vec![project.clone()], None));
    assert_eq!(ctrl.project().panel, ProjectPanel::Inspect("one".into()));
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    ctrl.handle_event(listing("/srv/drawings", None));
    let addition = act(&mut ctrl, use_dir("/srv/drawings"));
    assert!(has_command(
        &addition,
        |cmd| matches!(cmd, AgentCommand::AddProjectFolder { project, path } if project == "one" && path == "/srv/drawings")
    ));
    let extended = ProjectSummary {
        folders: vec!["/srv/drawings".into()],
        ..project
    };
    ctrl.handle_event(AgentEvent::Projects(vec![extended.clone()], None));
    ctrl.handle_event(AgentEvent::ProjectSaved(Some("one".into())));
    let closed = act(&mut ctrl, ThreadAction::CancelMakeProject);
    assert!(closed.contains(&AgentEffect::Focus(FocusTarget::Surface)));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.project().get("one"), Some(&extended));
    assert!(!ctrl.state().harness_started());
    assert!(ctrl.state().thread().is_none());
    assert!(ctrl.state().turns().is_empty());
}

#[test]
fn creating_a_project_is_explicit_and_a_refusal_never_takes_over_the_draft() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("A question".into()));
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::PickProjectPlace("~/Projects".into()));
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("bad/name".into()));
    assert!(!has_command(&act(&mut ctrl, ThreadAction::ConfirmMakeProject), |_| {
        true
    }));
    assert!(ctrl.project().error.is_some());
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("Books".into()));
    let create = act(&mut ctrl, ThreadAction::ConfirmMakeProject);
    assert!(has_command(
        &create,
        |cmd| matches!(cmd, AgentCommand::OpenProject { path, create: true, expected_identity: None } if path == "~/Projects/Books")
    ));
    assert!(!ctrl.state().is_busy());
    ctrl.handle_event(AgentEvent::Error {
        code: "project-error".into(),
        message: "Folder is unavailable.".into(),
        request: None,
    });
    assert_eq!(ctrl.project().error.as_deref(), Some("Folder is unavailable."));
    assert_eq!(ctrl.project().name, "Books");
    assert!(!ctrl.project().saving);
    assert_eq!(ctrl.current_draft(), "A question");
    let retry = act(&mut ctrl, ThreadAction::ConfirmMakeProject);
    assert!(has_command(&retry, |cmd| matches!(
        cmd,
        AgentCommand::OpenProject { create: true, .. }
    )));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    ctrl.handle_event(AgentEvent::ProjectSaved(Some("one".into())));
    ctrl.handle_event(AgentEvent::Projects(
        vec![saved("one", "/home/person/Projects/Books")],
        None,
    ));
    assert!(!ctrl.project_form_open());
    assert_eq!(ctrl.current_draft(), "A question");
    let send = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &send,
        |cmd| matches!(cmd, AgentCommand::Send { thread: None, text, .. } if text == "A question")
    ));
}

#[test]
fn choose_only_a_current_candidate_or_no_project_and_wait_for_the_thread_list() {
    for choice in [Some("two".to_string()), None] {
        let mut ctrl = controller_with_two_threads();
        let mut thread = listed_thread("t-1", "First", "/home/person/Code/site");
        thread.project_choices = vec!["one".into(), "two".into()];
        let list = |t: &ThreadSummary| AgentEvent::Threads {
            threads: vec![t.clone()],
            finished: false,
        };
        ctrl.handle_event(AgentEvent::Projects(
            vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
            None,
        ));
        ctrl.handle_event(list(&thread));
        ctrl.handle_intent(AgentIntent::DraftChanged("Next".into()));
        let ask = act(&mut ctrl, ThreadAction::AskChooseProject);
        assert!(ask.contains(&AgentEffect::ProjectFormOpened));
        assert!(!has_command(&ask, |_| true));
        let invalid = act(&mut ctrl, ThreadAction::ChooseProject(Some("other".into())));
        assert!(!has_command(&invalid, |_| true));
        let chosen = act(&mut ctrl, ThreadAction::ChooseProject(choice.clone()));
        assert!(has_command(
            &chosen,
            |cmd| matches!(cmd, AgentCommand::ChooseProject { thread, project } if thread == "t-1" && project == &choice)
        ));
        let saved = ctrl.handle_event(AgentEvent::ProjectSaved(choice.clone()));
        assert!(saved.contains(&AgentEffect::Focus(FocusTarget::Composer)));
        assert!(!ctrl.project_form_open());
        assert_eq!(ctrl.state().threads()[0].project_choices.len(), 2);
        thread.project_choices.clear();
        thread.project = choice;
        ctrl.handle_event(list(&thread));
        assert_eq!(ctrl.state().threads()[0].project, thread.project);
        assert_eq!(ctrl.state().cwd(), Some("/home/person/Code/site"));
        assert_eq!(ctrl.current_draft(), "Next");
        assert!(act(&mut ctrl, ThreadAction::AskChooseProject).is_empty());
    }
}

#[test]
fn a_stale_project_choice_cannot_assign_a_thread_and_stop_still_reaches_a_working_turn() {
    let mut ctrl = controller_with_two_threads();
    let mut thread = listed_thread("t-1", "First", "/home/person/Code/site");
    thread.project_choices = vec!["one".into(), "two".into()];
    ctrl.handle_event(AgentEvent::Projects(
        vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
        None,
    ));
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![thread.clone()],
        finished: false,
    });
    act(&mut ctrl, ThreadAction::AskChooseProject);
    thread.project_choices = vec!["two".into(), "three".into()];
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![thread],
        finished: false,
    });
    let stale = act(&mut ctrl, ThreadAction::ChooseProject(Some("one".into())));
    assert!(!has_command(&stale, |_| true));
    assert!(ctrl.project().error.as_deref().is_some_and(|e| e.contains("changed")));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(ctrl.state().can_stop());
    act(&mut ctrl, ThreadAction::AddProject);
    assert!(ctrl.project_form_open());
    let stop = ctrl.handle_intent(AgentIntent::StopTurn);
    assert!(has_command(
        &stop,
        |cmd| matches!(cmd, AgentCommand::Stop { thread, .. } if thread == "t-1")
    ));
    assert!(ctrl.project_form_open());
    assert_eq!(ctrl.state().thread(), Some("t-1"));
}

#[test]
fn reopening_the_folder_picker_discards_the_old_listing_and_waits_for_its_own() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    ctrl.handle_event(listing("/home/person", None));
    act(&mut ctrl, ThreadAction::BrowseProjectDir("/old".into()));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    act(&mut ctrl, ThreadAction::AddProject);
    let again = act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    assert!(!has_command(&again, |_| true));
    let retry = ctrl.handle_event(listing("/old", None));
    assert!(has_command(
        &retry,
        |cmd| matches!(cmd, AgentCommand::ListDirs { path, exact: false } if path.as_deref() == Some("~"))
    ));
    assert!(ctrl.project().browse_dir.is_none());
    assert!(ctrl.project().browse_loading);
    assert!(!has_command(
        &act(&mut ctrl, ThreadAction::UseProjectFolder("/old".into())),
        |_| true
    ));
    ctrl.handle_event(listing("/home/person", None));
    assert_eq!(ctrl.project().browse_dir.as_deref(), Some("/home/person"));
}

#[test]
fn an_unrelated_failure_cannot_finish_a_folder_request() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    ctrl.handle_event(AgentEvent::Error {
        code: "harness-error".into(),
        message: "The harness did not answer.".into(),
        request: None,
    });
    assert!(ctrl.project().browse_loading);
    assert!(ctrl.project().error.is_none());
    ctrl.handle_event(AgentEvent::Error {
        code: "project-error".into(),
        message: "Cannot read the folder.".into(),
        request: None,
    });
    assert!(!ctrl.project().browse_loading);
    assert_eq!(ctrl.project().error.as_deref(), Some("Cannot read the folder."));
}

#[test]
fn a_make_project_refusal_cannot_be_mistaken_for_a_browse_error() {
    let mut ctrl = controller_with_two_threads();
    act(&mut ctrl, ThreadAction::AskMakeProject);
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("Notes".into()));
    assert!(has_command(
        &act(&mut ctrl, ThreadAction::ConfirmMakeProject),
        |cmd| matches!(cmd, AgentCommand::MakeProject { .. })
    ));
    assert!(ctrl.state().loading());
    assert!(!has_command(&act(&mut ctrl, ThreadAction::ToggleProjectBrowse), |_| {
        true
    }));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    act(&mut ctrl, ThreadAction::AddProject);
    assert!(!ctrl.project_form_open());
    ctrl.handle_event(AgentEvent::Error {
        code: "project-error".into(),
        message: "The folder is unavailable.".into(),
        request: None,
    });
    assert!(!ctrl.state().loading());
    act(&mut ctrl, ThreadAction::AddProject);
    assert!(ctrl.project_form_open());
}

#[test]
fn interrupted_first_listing_offers_a_retry_with_no_folder_selected() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    assert!(ctrl.project().browse_failed);
    assert!(ctrl.project().browse_dir.is_none());
    let retry = act(&mut ctrl, ThreadAction::BrowseProjectDir("~".into()));
    assert!(has_command(
        &retry,
        |cmd| matches!(cmd, AgentCommand::ListDirs {path, exact:true} if path.as_deref() == Some("~"))
    ));
    ctrl.handle_event(listing("/home/person", None));
    assert!(!ctrl.project().browse_failed);
    assert!(!ctrl.project().can_use_folder());
}

#[test]
fn interrupted_navigation_cannot_confirm_the_previous_folder_after_reconnecting() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    ctrl.handle_event(listing("/work/A", None));
    assert!(ctrl.project().can_use_folder());
    act(&mut ctrl, ThreadAction::BrowseProjectDir("/work/B".into()));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    assert!(!ctrl.project().can_use_folder());
    assert!(!has_command(
        &act(&mut ctrl, ThreadAction::UseProjectFolder("/work/A".into())),
        |_| true
    ));
    act(&mut ctrl, ThreadAction::BrowseProjectDir("/work/B".into()));
    ctrl.handle_event(listing("/work/B", None));
    assert!(has_command(
        &act(&mut ctrl, ThreadAction::UseProjectFolder("/work/B".into())),
        |cmd| matches!(cmd, AgentCommand::OpenProject { path, create: false, expected_identity: None } if path == "/work/B")
    ));
}
