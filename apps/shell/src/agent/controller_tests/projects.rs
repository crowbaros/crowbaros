// SPDX-License-Identifier: MIT
mod archive;
mod clone;
mod drafts;
mod launch;
mod moves;

use super::*;
use crate::agent::controller::ProjectPanel;
use crowbar_protocol::lever::ProjectSummary;

fn only_view_change(effects: &[AgentEffect], thread: Option<&str>) {
    assert_eq!(drawer_thread(effects), Some(thread));
    assert!(!has_command(
        effects,
        |cmd| !matches!(cmd, AgentCommand::DrawerThread(id) if id.as_deref() == thread)
    ));
}

fn saved(id: &str, primary: &str) -> ProjectSummary {
    ProjectSummary {
        archive: None,
        pinned: false,
        icon: Default::default(),
        id: id.into(),
        name: "Books".into(),
        primary: primary.into(),
        folder_identities: Default::default(),
        start: Default::default(),
        folders: vec![],
    }
}

fn listing(path: &str, repository: Option<&str>) -> AgentEvent {
    AgentEvent::Dirs(DirListing {
        identity: None,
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
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project.clone()], None));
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
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![extended.clone()], None));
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
        vec![],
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
            vec![],
            vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
            None,
        ));
        ctrl.handle_event(list(&thread));
        ctrl.handle_intent(AgentIntent::DraftChanged("Next".into()));
        let ask = act(&mut ctrl, ThreadAction::AskChooseProject);
        assert!(ask.contains(&AgentEffect::ProjectFormOpened));
        only_view_change(&ask, None);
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
        vec![],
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

fn project_controller() -> AgentController {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
        Some("/home/person".into()),
    ));
    ctrl
}

fn catalog(scope: crate::agent::types::CatalogScope, reply: AgentEvent) -> AgentEvent {
    AgentEvent::Catalog {
        scope,
        instance: Some("opencode".into()),
        reply: Box::new(reply),
    }
}

fn effort(level: &str) -> AgentEvent {
    AgentEvent::Efforts {
        instance: Some("opencode".into()),
        model: "acme/large".into(),
        efforts: vec![EffortInfo {
            id: level.into(),
            name: level.into(),
        }],
    }
}

fn retarget(ctrl: &mut AgentController, project: Option<&str>) -> Vec<AgentEffect> {
    act(ctrl, ThreadAction::FindDestination { new_thread: false });
    act(ctrl, ThreadAction::SetDestination(project.map(str::to_owned)))
}

fn no_start(effects: &[AgentEffect]) {
    assert!(!has_command(effects, |cmd| matches!(
        cmd,
        AgentCommand::Send { .. }
            | AgentCommand::MakeProject { .. }
            | AgentCommand::ChooseProject { .. }
            | AgentCommand::Stop { .. }
            | AgentCommand::StopAll
    )));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, AgentEffect::SendWithShare { .. } | AgentEffect::ResumeAndSend { .. }))
    );
}

#[test]
fn retargeting_keeps_the_composer_and_rejects_old_choices_and_delayed_replies() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    let start = act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    no_start(&start);
    assert!(start.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    let first = ctrl.state().catalog_scope();
    assert_eq!(first.cwd.as_deref(), Some("/work/Books"));
    assert!(!has_command(&start, |c| matches!(
        c,
        AgentCommand::FetchModes { .. } | AgentCommand::FetchEfforts { .. }
    )));
    let opened = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(has_command(
        &opened,
        |c| matches!(c, AgentCommand::FetchModes{scope,..} if *scope == first)
    ));
    ctrl.handle_event(catalog(first.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::PickerClosed);
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "excerpt".into(),
        markdown: "excerpt".into(),
        is_code: false,
        code_language: None,
        comment: "source".into(),
        ..Default::default()
    })));
    let pick = ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    assert!(has_command(
        &pick,
        |c| matches!(c,AgentCommand::FetchEfforts{scope,model,..} if *scope==first && model=="acme/large")
    ));
    ctrl.handle_event(catalog(first.clone(), effort("high")));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    let before = ctrl.render_snapshot();
    let changed = retarget(&mut ctrl, Some("two"));
    no_start(&changed);
    let second = ctrl.state().catalog_scope();
    assert_eq!(second.cwd.as_deref(), Some("/other/Books"));
    assert!(has_command(
        &changed,
        |c| matches!(c,AgentCommand::FetchModes {scope,..} if *scope==second)
    ));
    assert!(changed.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.render_snapshot().active_unsent, before.active_unsent);
    assert_eq!(ctrl.render_snapshot().staged_quotes, before.staged_quotes);
    assert_eq!(ctrl.current_draft(), "Read this");
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("high"));
    assert_eq!(ctrl.state().pending_mode(), Some("full-access"));
    assert!(!ctrl.state().offer_known());
    assert!(!ctrl.state().has_efforts_for("acme/large"));
    ctrl.handle_event(AgentEvent::HomeOffer(sample_offer()));
    ctrl.handle_event(catalog(first.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_event(catalog(first, effort("high")));
    assert!(!ctrl.state().offer_known());
    assert!(!ctrl.state().has_efforts_for("acme/large"));
    let mut incompatible = sample_offer();
    incompatible.models.truncate(1);
    ctrl.handle_event(catalog(second.clone(), AgentEvent::Offer(incompatible)));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(
        ctrl.state()
            .error()
            .is_some_and(|e| e.contains("acme/large") && e.contains("folder"))
    );
    assert_eq!(ctrl.current_draft(), "Read this");
    let checked = ctrl.handle_event(catalog(second.clone(), AgentEvent::Offer(sample_offer())));
    let checking = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&checked);
    no_start(&checking);
    assert!(ctrl.render_snapshot().checking_start);
    assert!(has_command(
        &checked,
        |c| matches!(c,AgentCommand::FetchEfforts{scope,model,..} if *scope==second && model=="acme/large")
    ));
    no_start(&ctrl.handle_event(catalog(second.clone(), effort("low"))));
    assert!(!ctrl.render_snapshot().checking_start);
    assert!(ctrl.state().error().is_some_and(|e| e.contains("high")));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("low".into())));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &sent,
        |c| matches!(c,AgentCommand::Send{thread:None,project:Some(p),text,model:Some(model),effort:Some(effort),mode:Some(mode),..}
        if p.id=="two" && p.primary=="/other/Books" && text.contains("Read this") && text.contains("excerpt") && model=="acme/large" && effort=="low" && mode=="full-access")
    ));
    ctrl.handle_event(refusal(
        &sent,
        "project-error",
        "This project folder is missing or moved. Check its location.",
    ));
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.current_draft(), "Read this");
    assert_eq!(ctrl.render_snapshot().staged_quotes, before.staged_quotes);
    assert_eq!(ctrl.state().cwd(), Some("/other/Books"));
    assert!(ctrl.state().error().is_some_and(|e| e.contains("folder")));
    assert!(has_command(
        &ctrl.handle_intent(AgentIntent::Enter),
        |c| matches!(c,AgentCommand::Send{project:Some(p),..} if p.id=="two")
    ));
}

#[test]
fn a_pending_first_send_never_sends_an_edit_a_retarget_or_anything_after_stop() {
    for interruption in ["edit", "retarget", "stop", "close", "disconnect", "removed"] {
        let mut ctrl = project_controller();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        let scope = ctrl.state().catalog_scope();
        ctrl.handle_intent(AgentIntent::DraftChanged("Original".into()));
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        match interruption {
            "edit" => ctrl.handle_intent(AgentIntent::DraftChanged("Edited".into())),
            "retarget" => retarget(&mut ctrl, Some("two")),
            "stop" => ctrl.handle_intent(AgentIntent::StopAllFromCompositor),
            "close" => ctrl.handle_intent(AgentIntent::DrawerClosed),
            "disconnect" => ctrl.handle_event(AgentEvent::Disconnected),
            "removed" => ctrl.handle_event(AgentEvent::Projects(vec![], vec![], None)),
            _ => unreachable!(),
        };
        no_start(&ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer()))));
        assert!(!ctrl.state().sending());
        if interruption == "close" {
            no_start(&ctrl.handle_intent(AgentIntent::DrawerOpened));
        }
        assert_eq!(
            ctrl.current_draft(),
            if interruption == "edit" { "Edited" } else { "Original" }
        );
        if interruption == "removed" {
            assert!(
                ctrl.state()
                    .error()
                    .is_some_and(|e| e.contains("project folder changed"))
            );
        }
    }
}

#[test]
fn reopening_an_ordinary_draft_rechecks_the_last_model_used_in_another_folder() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::List);
    act(&mut ctrl, ThreadAction::New);
    assert!(!ctrl.state().destination_chosen());
    ctrl.handle_intent(AgentIntent::DraftChanged("At home".into()));
    let draft = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("In project".into()));
    act(&mut ctrl, ThreadAction::OpenDraft(draft));
    assert_eq!(ctrl.current_draft(), "At home");
    let scope = ctrl.state().catalog_scope();
    assert_eq!(scope.cwd, None);
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let mut offer = sample_offer();
    offer.models.truncate(1);
    let sent = ctrl.handle_event(catalog(scope, AgentEvent::Offer(offer)));
    assert!(has_command(&sent, |cmd| matches!(cmd,
        AgentCommand::Send { thread: None, project: None, text, model: None, effort: None, .. }
        if text == "At home"
    )));
}

#[test]
fn sending_immediately_at_home_cannot_carry_over_a_projects_incompatible_model_or_effort() {
    use crate::agent::slash::Run;
    for same_model in [false, true] {
        let mut ctrl = project_controller();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        let folder = ctrl.state().catalog_scope();
        ctrl.handle_event(catalog(folder.clone(), AgentEvent::Offer(sample_offer())));
        ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
        ctrl.handle_event(catalog(folder, effort("high")));
        ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
        ctrl.handle_intent(AgentIntent::DraftChanged("Book draft".into()));
        act(&mut ctrl, ThreadAction::List);
        act(&mut ctrl, ThreadAction::New);
        let home = ctrl.state().catalog_scope();
        assert_eq!(home.cwd, None);
        ctrl.handle_intent(AgentIntent::DraftChanged("At home".into()));
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        let mut offer = sample_offer();
        if !same_model {
            offer.models.truncate(1);
        }
        let reply = ctrl.handle_event(catalog(home.clone(), AgentEvent::Offer(offer)));
        let sent = if same_model {
            no_start(&reply);
            assert!(has_command(
                &reply,
                |cmd| matches!(cmd, AgentCommand::FetchEfforts { scope, .. } if *scope == home)
            ));
            ctrl.handle_event(catalog(home, effort("low")))
        } else {
            reply
        };
        assert!(has_command(&sent, |cmd| matches!(cmd,
            AgentCommand::Send { thread: None, project: None, text, model, effort: None, .. }
            if text == "At home" && model.as_deref() == same_model.then_some("acme/large")
        )));
    }
}

#[test]
fn an_effort_check_failure_waits_for_a_retry_and_then_clears() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let first = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(first.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    ctrl.handle_event(catalog(first, effort("high")));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    retarget(&mut ctrl, Some("two"));
    let second = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(second.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::PickerOpened);
    let failed = ctrl.handle_event(catalog(
        second.clone(),
        AgentEvent::Error {
            code: "project-error".into(),
            message: "Could not check the folder.".into(),
            request: None,
        },
    ));
    assert!(!has_command(&failed, |cmd| matches!(
        cmd,
        AgentCommand::FetchEfforts { .. }
    )));
    assert!(ctrl.state().modes_error().is_some());
    ctrl.handle_intent(AgentIntent::PickerClosed);
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&retry);
    assert!(has_command(&retry, |cmd| matches!(
        cmd,
        AgentCommand::FetchEfforts { .. }
    )));
    let sent = ctrl.handle_event(catalog(second, effort("high")));
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { effort: Some(level), .. } if level == "high")
    ));
    assert!(ctrl.state().modes_error().is_none());
    assert!(ctrl.state().error().is_none());
}

#[test]
fn inline_commands_follow_the_caret_without_cancelling_a_pending_folder_check() {
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    let message = "Mention /delete here";
    ctrl.handle_intent(AgentIntent::DraftChanged(message.into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.render_snapshot().checking_start);
    no_start(&ctrl.handle_intent(AgentIntent::DraftAt {
        text: message.into(),
        caret: Some("Mention /delete".len()),
    }));
    assert!(ctrl.menu().is_some());
    assert!(ctrl.render_snapshot().checking_start);
    let sent = ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == message)
    ));
    assert!(!ctrl.confirm_delete());
}

#[test]
fn changed_harness_settings_cancel_a_check_and_let_the_same_draft_retry() {
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.render_snapshot().checking_start);
    no_start(&ctrl.handle_event(AgentEvent::FreeModels {
        instance: None,
        enabled: !ctrl.state().free_hosted_models(),
        models_chosen: Some(true),
    }));
    assert!(!ctrl.render_snapshot().checking_start);
    let next = ctrl.state().catalog_scope();
    assert_ne!(scope, next);
    no_start(&ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer()))));
    assert_eq!(ctrl.current_draft(), "Read this");
    assert!(ctrl.state().error().is_some_and(|e| e.contains("again")));
    assert!(has_command(
        &ctrl.handle_intent(AgentIntent::Enter),
        |cmd| matches!(cmd, AgentCommand::FetchModes { scope, .. } if scope == &next)
    ));
    let sent = ctrl.handle_event(catalog(next, AgentEvent::Offer(sample_offer())));
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == "Read this")
    ));
}

#[test]
fn an_unavailable_destination_keeps_the_draft_through_retry_and_ignores_a_late_failure() {
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_intent(AgentIntent::DraftChanged("Continue".into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let error = AgentEvent::Error {
        code: "project-error".into(),
        message: "The project folder is missing. Check its location.".into(),
        request: None,
    };
    no_start(&ctrl.handle_event(catalog(scope.clone(), error.clone())));
    assert!(ctrl.state().error().is_some_and(|e| e.contains("folder is missing")));
    assert_eq!(ctrl.current_draft(), "Continue");
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &retry,
        |c| matches!(c,AgentCommand::FetchModes{scope:s,..} if s==&scope)
    ));
    let start = ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
    assert!(has_command(
        &start,
        |c| matches!(c,AgentCommand::Send {thread:None,project:Some(project),text,..} if project.id=="one" && text=="Continue")
    ));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "first".into(),
        turn: 1,
    });
    assert!(ctrl.current_draft().is_empty());
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    assert!(ctrl.state().draft_project().is_none());
    act(&mut ctrl, ThreadAction::New);
    assert_eq!(ctrl.state().cwd(), None);
    ctrl.handle_intent(AgentIntent::DraftChanged("Outside".into()));
    let outside = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &outside,
        |c| matches!(c,AgentCommand::Send {thread:None,project:None,text,..} if text=="Outside")
    ));
    ctrl.handle_event(catalog(scope, error));
    assert!(ctrl.state().sending());
    assert!(ctrl.state().error().is_none());
}

#[test]
fn restored_drafts_keep_their_folder_and_an_offline_project_needs_no_model() {
    let mut ctrl = project_controller();
    ctrl.handle_event(AgentEvent::Disconnected);
    let opened = act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(!has_command(&opened, |c| matches!(
        c,
        AgentCommand::FetchModes { .. } | AgentCommand::FetchEfforts { .. }
    )));
    ctrl.handle_intent(AgentIntent::DraftChanged("Offline notes".into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let first = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    assert!(ctrl.current_draft().is_empty());
    assert!(!ctrl.state().is_busy());
    act(&mut ctrl, ThreadAction::OpenDraft(first));
    assert_eq!(ctrl.current_draft(), "Offline notes");
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    no_start(&retarget(&mut ctrl, None));
    assert_eq!(ctrl.state().cwd(), None);
    assert_eq!(ctrl.current_draft(), "Offline notes");
}

#[test]
fn replacing_the_model_in_another_project_still_requires_a_compatible_mode() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let mut offer = sample_offer();
    offer.instance = Some("opencode".into());
    let pick = |model: &str| {
        AgentIntent::Pick(Run::PickInstanceModel {
            instance: "opencode".into(),
            model: model.into(),
        })
    };
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer.clone())));
    ctrl.handle_intent(pick("acme/large"));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("ask-first".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
    retarget(&mut ctrl, Some("two"));
    offer.models.truncate(1);
    offer.modes.remove(0);
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_some_and(|why| why.contains("acme/large")));
    ctrl.handle_intent(pick("acme/small"));
    assert_eq!(ctrl.state().pending_mode(), Some("ask-first"));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_some_and(|why| why.contains("ask-first")));
    assert_eq!(ctrl.current_draft(), "Review this");
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    assert!(has_command(
        &ctrl.handle_intent(AgentIntent::Enter),
        |cmd| matches!(cmd, AgentCommand::Send {project: Some(p), mode: Some(mode), model: Some(model), ..}
            if p.id == "two" && mode == "full-access" && model == "acme/small")
    ));
}

#[test]
fn a_closed_folder_picker_cannot_consume_the_first_send_refusal() {
    for failed in [false, true] {
        let mut ctrl = project_controller();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
        ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
        act(&mut ctrl, ThreadAction::AddProject);
        act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
        act(&mut ctrl, ThreadAction::CancelMakeProject);
        assert!(ctrl.project().browse_loading);
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        assert!(!ctrl.state().sending());
        assert!(ctrl.state().error().is_some_and(|why| why.contains("folder")));
        let error = || AgentEvent::Error {
            code: "project-error".into(),
            message: "The folder is missing.".into(),
            request: None,
        };
        no_start(&ctrl.handle_event(if failed { error() } else { listing("/work", None) }));
        assert!(!ctrl.project().browse_loading);
        assert_eq!(ctrl.current_draft(), "Review this");
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { project: Some(p), .. } if p.id == "one")
        ));
        ctrl.handle_event(refusal(&sent, "project-error", "The folder is missing."));
        assert!(!ctrl.state().sending());
        assert_eq!(ctrl.state().error(), Some("The folder is missing."));
        assert_eq!(ctrl.current_draft(), "Review this");
    }
}

#[test]
fn changing_destination_keeps_the_explicit_mode_until_a_compatible_one_is_chosen() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check my book".into()));
    retarget(&mut ctrl, None);
    assert_eq!(ctrl.state().cwd(), None);
    let mut offer = sample_offer();
    offer.modes.truncate(1);
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_some_and(|why| why.contains("full-access")));
    assert_eq!(ctrl.current_draft(), "Check my book");
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("ask-first".into())));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &effects,
        |c| matches!(c,AgentCommand::Send{project:None,thread:None,mode:Some(mode),..} if mode=="ask-first")
    ));
}

#[test]
fn a_project_draft_does_not_fall_back_to_another_harness_after_a_disconnect_or_removal() {
    use crate::agent::slash::Run;
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::InstancesSnapshot;
    let mut ctrl = project_controller();
    let first = harness_instance("opencode", "opencode", "OpenCode");
    let other = harness_instance("other", "opencode", "Other");
    ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![first.clone(), other],
        ..Default::default()
    }));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "other".into(),
        model: "acme/large".into(),
    }));
    ctrl.handle_intent(AgentIntent::DraftChanged("Consider this".into()));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![first],
        ..Default::default()
    }));
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.state().pending_model(), Some("acme/large"));
    assert!(ctrl.state().instance_unusable().is_some());
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(ctrl.current_draft(), "Consider this");
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "opencode".into(),
        model: "acme/large".into(),
    }));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &effects,
        |c| matches!(c,AgentCommand::Send{project:Some(p),thread:None,instance:Some(id),..} if id=="opencode" && p.id=="one")
    ));
}

#[test]
fn folder_actions_only_launch_the_inspected_location_and_leave_other_drafts_and_replies_alone() {
    use crowbar_protocol::launcher::{FolderApp, FolderLaunch};
    use crowbar_protocol::lever::DirectoryIdentity;

    let mut ctrl = project_controller();
    let mut books = saved("one", "/work/Books");
    books.folders.push("/docs".into());
    books.folder_identities = [
        ("/work/Books".into(), DirectoryIdentity("1:2".into())),
        ("/docs".into(), DirectoryIdentity("1:3".into())),
    ]
    .into();
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![books, saved("two", "/other/Books")],
        None,
    ));
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Hold this thought".into()));
    let before = ctrl.render_snapshot();
    let launch = |app, index, path: &str| ThreadAction::OpenProjectFolder {
        project: "one".into(),
        index,
        path: path.into(),
        app,
    };
    let files = launch(FolderApp::Files, 0, "/work/Books");
    let terminal = launch(FolderApp::Terminal, 1, "/docs");
    let launches = |effects: &[AgentEffect]| {
        no_start(effects);
        effects
            .iter()
            .filter_map(|e| match e {
                AgentEffect::OpenFolder(request, folder) => Some((*request, folder.clone())),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(launches(&act(&mut ctrl, files.clone())).is_empty());
    act(&mut ctrl, ThreadAction::InspectProject("one".into()));
    for stale in [
        launch(FolderApp::Files, 1, "/work/Books"),
        launch(FolderApp::Files, 0, "/other/Books"),
    ] {
        let effects = act(&mut ctrl, stale);
        assert!(launches(&effects).is_empty());
        assert!(!effects.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(false))));
        assert!(ctrl.project().error.is_some());
    }
    let effects = act(&mut ctrl, files.clone());
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(false))));
    let first = launches(&effects);
    assert_eq!(first.len(), 1);
    assert_eq!(
        first[0].1,
        FolderLaunch {
            app: FolderApp::Files,
            path: "/work/Books".into(),
            identity: DirectoryIdentity("1:2".into())
        }
    );
    assert!(ctrl.project().opening_folder);
    assert!(!ctrl.can_open_project_panel());
    assert!(launches(&act(&mut ctrl, files)).is_empty());
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    act(&mut ctrl, ThreadAction::InspectProject("one".into()));
    let second = launches(&act(&mut ctrl, terminal));
    assert_eq!(second.len(), 1);
    assert_eq!(
        second[0].1,
        FolderLaunch {
            app: FolderApp::Terminal,
            path: "/docs".into(),
            identity: DirectoryIdentity("1:3".into())
        }
    );
    let stale = ctrl.handle_intent(AgentIntent::FolderLaunchResult(first[0].0, Err("Stale".into())));
    assert!(!stale.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(true))));
    assert!(ctrl.project().opening_folder && ctrl.project().error.is_none());
    let failure = ctrl.handle_intent(AgentIntent::FolderLaunchResult(second[0].0, Err("Moved".into())));
    assert!(failure.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(true))));
    assert_eq!(ctrl.project().error.as_deref(), Some("Moved"));
    assert!(!ctrl.project().opening_folder);
    let retry = launches(&act(&mut ctrl, launch(FolderApp::Terminal, 1, "/docs")));
    let success = ctrl.handle_intent(AgentIntent::FolderLaunchResult(retry[0].0, Ok(())));
    assert!(!success.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(true))));
    assert!(!ctrl.project_form_open());
    assert_eq!(ctrl.current_draft(), "Hold this thought");
    assert_eq!(ctrl.render_snapshot().active_unsent, before.active_unsent);
    assert_eq!(ctrl.state().draft_project().unwrap().id, "two");
}

fn quote_for(target: crate::agent::QuoteTarget) -> AgentIntent {
    AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        at: crate::agent::controller::QuoteAt::Chosen(target),
        preview: "Selected paragraph".into(),
        markdown: "Selected paragraph".into(),
        is_code: false,
        code_language: None,
        comment: "Review this".into(),
        source: Some(crate::agent::QuoteSource {
            app_id: Some("com.crowbaros.Editor".into()),
            file_path: Some("/other/Books/notes.txt".into()),
            window_id: Some("source".into()),
            line_start: Some(2),
            line_end: Some(2),
            ..Default::default()
        }),
        images: Vec::new(),
    }))
}

#[test]
fn a_project_quote_stages_separately_from_the_source_app_and_preserves_each_unpublished_draft() {
    use crate::agent::{QuoteTarget, slash::Run};

    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unpublished notes".into()));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    let original = ctrl.render_snapshot().active_unsent.unwrap();
    let target = QuoteTarget::NewInProject(Box::new(saved("one", "/work/Books")));
    let choices = ctrl.quote_target_options();
    assert!(
        choices
            .iter()
            .any(|c| c.target == target && c.title == "New thread in Books" && c.detail == "/work/Books")
    );
    assert!(
        choices
            .iter()
            .any(|c| c.target == QuoteTarget::Draft(original.clone()) && c.detail.contains("/other/Books"))
    );
    no_start(&ctrl.handle_intent(quote_for(target)));
    let staged = ctrl.sticky_quote_target().unwrap().to_string();
    assert_ne!(staged, original);
    assert_eq!(ctrl.current_draft(), "Unpublished notes");
    assert_eq!(ctrl.state().cwd(), Some("/other/Books"));
    assert!(ctrl.render_snapshot().staged_quotes.is_empty());
    no_start(&act(&mut ctrl, ThreadAction::OpenDraft(staged.clone())));
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    assert_eq!(ctrl.state().pending_mode(), None);
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    let checked = ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    no_start(&checked);
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send {
        thread: None, project: Some(p), text, ..
    } if p.id == "one" && p.primary == "/work/Books" && text.contains("Selected paragraph") && text.contains("Review this") && !text.contains("Unpublished"))),
        "{sent:?}"
    );
    ctrl.handle_event(AgentEvent::Sent {
        thread: "sent".into(),
        turn: 1,
    });
    act(&mut ctrl, ThreadAction::OpenDraft(original));
    assert_eq!(ctrl.current_draft(), "Unpublished notes");
    assert_eq!(ctrl.state().pending_mode(), Some("full-access"));
    assert_eq!(ctrl.state().cwd(), Some("/other/Books"));
    no_start(&ctrl.handle_intent(quote_for(QuoteTarget::NewThread)));
    let home = ctrl.sticky_quote_target().unwrap().to_string();
    act(&mut ctrl, ThreadAction::OpenDraft(home));
    assert!(ctrl.state().draft_project().is_none() && ctrl.state().cwd().is_none());
}

#[test]
fn an_older_thread_is_a_distinct_quote_target_and_removed_projects_cannot_receive_a_new_draft() {
    use crate::agent::QuoteTarget;

    let mut ctrl = project_controller();
    let mut threads = (0..12)
        .map(|i| {
            let mut t = listed_thread(&format!("t-{i}"), "Review", "/work/Books");
            t.project = Some("one".into());
            t
        })
        .collect::<Vec<_>>();
    threads[1].archived = true;
    ctrl.handle_event(AgentEvent::Threads {
        threads,
        finished: false,
    });
    let choices = ctrl.quote_target_options();
    assert!(!choices.iter().any(|c| c.target == QuoteTarget::Thread("t-1".into())));
    let picked = choices
        .iter()
        .find(|c| c.target == QuoteTarget::Thread("t-11".into()))
        .unwrap();
    assert!(picked.detail.contains("t-11") && picked.detail.contains("Books"));
    no_start(&ctrl.handle_intent(quote_for(picked.target.clone())));
    assert_eq!(ctrl.staged_quotes_for_key("t-11"), 1);
    assert_eq!(ctrl.staged_quotes_for_key("t-0"), 0);
    let removed = QuoteTarget::NewInProject(Box::new(saved("one", "/work/Books")));
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/replaced")], None));
    assert!(ctrl.handle_intent(quote_for(removed)).is_empty());
    assert_eq!(ctrl.total_staged_quotes(), 1);
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
}

#[test]
fn a_clipboard_quote_does_not_return_to_the_document_that_had_focus() {
    use crate::agent::QuoteTarget;
    use crate::compositor::{Client, Snapshot, Workspace};

    let mut ctrl = controller_with_two_threads();
    let editor = Client {
        address: "source".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.txt".into(),
        workspace: Workspace { id: 1 },
        ..Default::default()
    };
    ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            connected: true,
            active: editor.clone(),
            clients: vec![editor],
            workspace: 1,
            ..Default::default()
        },
        displays: vec![],
    });
    let AgentIntent::AddQuote(mut quote) = quote_for(QuoteTarget::Thread("t-1".into())) else {
        unreachable!()
    };
    quote.source.as_mut().unwrap().from_clipboard = true;
    no_start(&ctrl.handle_intent(AgentIntent::AddQuote(quote)));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text.starts_with("From clipboard:") && !text.contains("notes.txt"))
    ));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(ctrl.quote_window().is_none());
}

#[test]
fn returning_to_a_sent_quote_uses_its_live_window_even_after_focus_and_workspace_changes() {
    use crate::agent::QuoteTarget;
    use crate::compositor::{Client, Snapshot, Workspace};

    let client = |id: &str, workspace| Client {
        address: id.into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.txt".into(),
        workspace: Workspace { id: workspace },
        ..Default::default()
    };
    let snapshot = |clients| AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            connected: true,
            active: client("other", 1),
            clients,
            workspace: 1,
            ..Default::default()
        },
        displays: vec![],
    };
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(snapshot(vec![client("source", 1), client("other", 1)]));
    no_start(&ctrl.handle_intent(quote_for(QuoteTarget::Thread("t-1".into()))));
    assert!(ctrl.quote_window().is_none());
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { thread: Some(thread), .. } if thread == "t-1")
    ));
    assert!(!sent.iter().any(|e| matches!(e, AgentEffect::SendWithShare { .. })));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert_eq!(ctrl.quote_window().unwrap().id, "source");
    ctrl.handle_intent(snapshot(vec![client("other", 1), client("source", 3)]));
    assert_eq!(ctrl.quote_window().unwrap().workspace, 3);
    assert!(ctrl.active_visual_allowances().is_empty() && ctrl.active_use_allowances().is_empty());
    act(&mut ctrl, ThreadAction::List);
    assert!(ctrl.quote_window().is_none());
    act(&mut ctrl, ThreadAction::Open("t-1".into()));
    ctrl.handle_event(
        crate::agent::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"t-1","turns":[]
        }))
        .unwrap(),
    );
    assert_eq!(ctrl.quote_window().unwrap().id, "source");
    ctrl.handle_intent(snapshot(vec![client("other", 1)]));
    assert!(ctrl.quote_window().is_none());
    ctrl.handle_intent(snapshot(vec![client("source", 1)]));
    assert!(ctrl.quote_window().is_none());
    let mut occupied = client("source", 2);
    occupied.thread = Some("t-2".into());
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(snapshot(vec![occupied]));
    ctrl.handle_intent(quote_for(QuoteTarget::Thread("t-1".into())));
    ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(ctrl.quote_window().is_none());
    ctrl.handle_intent(snapshot(vec![client("source", 2)]));
    assert!(ctrl.quote_window().is_none());
}

#[test]
fn a_home_draft_typed_before_the_offer_never_pins_a_project_preference_when_reopened() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    ctrl.handle_event(catalog(scope, effort("high")));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Book".into()));
    let book = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::New);
    assert!(!ctrl.state().offer_known());
    ctrl.handle_intent(AgentIntent::DraftChanged("At home".into()));
    let home = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::OpenDraft(book));
    assert_eq!(ctrl.state().pending_model(), Some("acme/large"));
    assert_eq!(ctrl.state().pending_effort(), Some("high"));
    act(&mut ctrl, ThreadAction::OpenDraft(home));
    assert_eq!(ctrl.state().pending_model(), None);
    assert_eq!(ctrl.state().pending_effort(), None);
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let mut offer = sample_offer();
    offer.models.truncate(1);
    let sent = ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
    assert!(has_command(&sent, |cmd| matches!(cmd,
        AgentCommand::Send { thread: None, project: None, text, model: None, effort: None, .. }
        if text == "At home"
    )));
}

fn with_start() -> ProjectSummary {
    let mut project = saved("one", "/work/Books");
    project.start = crowbar_protocol::lever::ProjectStart {
        instance: Some("opencode".into()),
        model: Some("acme/large".into()),
        effort: Some("high".into()),
        switches: Default::default(),
        mode: Some("ask-first".into()),
    };
    project
}

fn settings_event() -> AgentEvent {
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::{InstancesSnapshot, NewThreadStart};
    AgentEvent::Instances(InstancesSnapshot {
        instances: vec![
            harness_instance("other", "opencode", "Other"),
            harness_instance("opencode", "opencode", "OpenCode"),
        ],
        new_thread: NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some("other".into()),
            model: Some("beta/pro".into()),
            mode: Some("full-access".into()),
            effort: Some("low".into()),
            switches: Default::default(),
        },
        ..Default::default()
    })
}

fn project_with_settings() -> AgentController {
    let mut ctrl = project_controller();
    ctrl.handle_event(settings_event());
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![with_start(), saved("two", "/other/Books")],
        None,
    ));
    ctrl
}

#[test]
fn a_loaded_project_catalog_refreshes_without_losing_its_own_model() {
    let settings = |hidden: bool| {
        let AgentEvent::Instances(mut snapshot) = settings_event() else {
            unreachable!()
        };
        snapshot.new_thread.instance = Some("opencode".into());
        snapshot.new_thread.model = Some("acme/large".into());
        snapshot.new_thread.effort = None;
        if hidden {
            snapshot.instances[1].config.models.hidden.push("acme/large".into());
        }
        AgentEvent::Instances(snapshot)
    };
    let has_offer = |effects: &[AgentEffect]| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::FetchModes {instance:Some(id), ..} if id == "opencode"),
        )
    };
    for (project, own) in [("one", true), ("two", false)] {
        let mut ctrl = project_with_settings();
        ctrl.handle_event(settings(false));
        let opened = act(&mut ctrl, ThreadAction::NewInProject(project.into()));
        assert!(!has_offer(&opened));
        assert!(!has_offer(&ctrl.handle_event(settings(true))));
        assert!(!has_offer(&ctrl.handle_event(settings(false))));
        assert!(has_offer(&ctrl.handle_intent(AgentIntent::PickerOpened)));
        let mut offer = sample_offer();
        offer.instance = Some("opencode".into());
        ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer.clone())));
        ctrl.handle_intent(AgentIntent::PickerClosed);
        assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
        ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
        let hidden = ctrl.handle_event(settings(true));
        assert!(has_offer(&hidden), "{project}: {hidden:?}");
        assert_eq!(
            ctrl.render_snapshot().unsent_threads[0].model.as_deref(),
            own.then_some("acme/large")
        );
        let mut filtered = offer.clone();
        if !own {
            filtered.models.retain(|model| model.id != "acme/large");
        }
        let refreshed = ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(filtered)));
        assert!(!has_offer(&refreshed));
        assert_eq!(
            ctrl.state().shown_model().as_deref(),
            Some(if own { "acme/large" } else { "acme/small" })
        );
        assert!(ctrl.state().models().iter().all(|model| model.id != "acme/large"));
        assert!(has_offer(&ctrl.handle_event(settings(false))));
        ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
        assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
        assert!(ctrl.state().pending_model().is_none());
        assert!(ctrl.state().turns().is_empty());
    }
}

#[test]
fn inherited_defaults_require_a_harness_that_can_select_the_model() {
    for project in [false, true] {
        for (supported, added) in [(false, false), (false, true), (true, false)] {
            let mut ctrl = project_with_settings();
            act(
                &mut ctrl,
                if project {
                    ThreadAction::NewInProject("two".into())
                } else {
                    ThreadAction::New
                },
            );
            assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
            ctrl.handle_intent(AgentIntent::PickerOpened);
            let mut offer = sample_offer();
            offer.instance = Some("other".into());
            offer.supported = supported;
            offer.models.retain(|model| added && model.id == "beta/pro");
            for model in &mut offer.models {
                model.added = true;
            }
            offer.default_model = None;
            ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
            ctrl.handle_intent(AgentIntent::PickerClosed);
            assert_eq!(
                ctrl.state().shown_model(),
                None,
                "project={project}, supported={supported}, added={added}"
            );
            assert_eq!(ctrl.state().shown_effort(), None);
            assert!(ctrl.state().draft_problem().is_none());
            assert_eq!(ctrl.state().no_models_available(), supported);
            ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
            assert_eq!(
                ctrl.render_snapshot().unsent_threads[0].model,
                None,
                "project={project}, supported={supported}, added={added}"
            );
            let effects = ctrl.handle_intent(AgentIntent::Enter);
            if supported {
                no_start(&effects);
                assert!(ctrl.state().missing_model().is_some());
                assert_eq!(ctrl.current_draft(), "Read this");
            } else {
                assert!(
                    has_command(&effects, |cmd| matches!(cmd,
                        AgentCommand::Send { project: target, model: None, effort: None, text, .. }
                            if target.is_some() == project && text == "Read this"
                    )),
                    "{effects:?}"
                );
            }
        }
    }
}

#[test]
fn an_unavailable_inherited_model_only_changes_draft_labels_in_the_checked_folder() {
    let mut ctrl = project_with_settings();
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("At home".into()));
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("In project".into()));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("low"));
    ctrl.handle_intent(AgentIntent::PickerOpened);
    let mut offer = sample_offer();
    offer.instance = Some("other".into());
    offer.models.retain(|model| model.id != "beta/pro");
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/small"));
    assert_eq!(ctrl.state().shown_effort(), None);
    let snapshot = ctrl.render_snapshot();
    assert_eq!(snapshot.unsent_threads.len(), 2);
    for draft in &snapshot.unsent_threads {
        assert_eq!(
            draft.model.as_deref(),
            draft.project.is_none().then_some("beta/pro"),
            "{}",
            draft.text
        );
    }
}

#[test]
fn a_project_does_not_send_an_inherited_effort_without_a_selectable_model() {
    let mut ctrl = project_with_settings();
    let AgentEvent::Instances(mut snapshot) = settings_event() else {
        unreachable!()
    };
    snapshot.new_thread.model = None;
    ctrl.handle_event(AgentEvent::Instances(snapshot));
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::PickerOpened);
    let mut offer = sample_offer();
    offer.instance = Some("other".into());
    offer.supported = false;
    offer.models.clear();
    offer.default_model = None;
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(offer)));
    ctrl.handle_intent(AgentIntent::PickerClosed);
    assert_eq!(ctrl.state().shown_model(), None);
    assert_eq!(ctrl.state().shown_effort(), None);
    assert!(ctrl.state().draft_problem().is_none());
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::Send {
                model: None,
                effort: None,
                ..
            }
        )),
        "{effects:?}"
    );
}

#[test]
fn an_open_picker_rechecks_a_changed_hidden_project_model_before_accepting_results() {
    let mut ctrl = project_with_settings();
    let AgentEvent::Instances(mut settings) = settings_event() else {
        unreachable!()
    };
    settings.instances[1].config.models.hidden = vec!["acme/large".into(), "beta/pro".into()];
    ctrl.handle_event(AgentEvent::Instances(settings));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let before = ctrl.state().catalog_scope();
    let opened = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(has_command(&opened, |cmd| matches!(cmd,
        AgentCommand::FetchModes { instance: Some(id), scope, .. } if id == "opencode" && *scope == before)));
    let mut changed = with_start();
    changed.start.model = Some("beta/pro".into());
    changed.start.effort = None;
    let refresh = ctrl.handle_event(AgentEvent::Projects(vec![], vec![changed], None));
    let after = ctrl.state().catalog_scope();
    assert_ne!(before, after);
    assert_eq!(after.hidden_project_model, Some(("opencode".into(), "beta/pro".into())));
    assert!(has_command(&refresh, |cmd| matches!(cmd,
        AgentCommand::FetchModes { instance: Some(id), scope, .. } if id == "opencode" && *scope == after)));
    let mut offer = sample_offer();
    offer.instance = Some("opencode".into());
    no_start(&ctrl.handle_event(catalog(before, AgentEvent::Offer(offer.clone()))));
    assert!(!ctrl.state().offer_known());
    no_start(&ctrl.handle_event(catalog(after, AgentEvent::Offer(offer))));
    assert!(ctrl.state().offer_known());
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
    assert_eq!(ctrl.state().offer_models("opencode").unwrap().len(), 1);
}

#[test]
fn a_hidden_project_model_must_be_available_in_this_folder_but_stays_out_of_the_picker() {
    for (offered, only_model) in [(false, false), (true, false), (true, true)] {
        let mut ctrl = project_with_settings();
        let AgentEvent::Instances(mut settings) = settings_event() else {
            unreachable!()
        };
        settings.instances[1].config.models.hidden = vec!["acme/large".into(), "beta/pro".into()];
        if only_model {
            settings.instances[1].state = crowbar_protocol::lever::InstanceState::NotSignedIn;
            settings.instances[1].config.free_hosted_models = false;
        }
        ctrl.handle_event(AgentEvent::Instances(settings));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
        let scope = ctrl.state().catalog_scope();
        assert_eq!(
            scope.hidden_project_model,
            Some(("opencode".into(), "acme/large".into()))
        );
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        let mut offer = sample_offer();
        offer.instance = Some("opencode".into());
        if !offered {
            offer.models.retain(|model| model.id != "acme/large");
        } else if only_model {
            offer.models.retain(|model| model.id == "acme/large");
        }
        no_start(&ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(offer))));
        let choices = ctrl.state().offer_models("opencode").unwrap();
        if only_model {
            assert!(choices.is_empty());
            assert!(!ctrl.state().no_models_available());
            assert_eq!(ctrl.state().instance_unusable(), None);
        } else {
            assert_eq!(
                choices.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
                ["acme/small"]
            );
        }
        assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
        let result = ctrl.handle_event(catalog(scope, effort("high")));
        if offered {
            assert_eq!(ctrl.state().model_label("acme/large"), "Large");
            assert!(has_command(&result, |cmd| matches!(cmd,
                AgentCommand::Send { project: Some(project), model: None, text, .. }
                    if **project == with_start() && text == "Read this"
            )));
        } else {
            no_start(&result);
            assert!(ctrl.state().draft_problem().is_some_and(|e| e.contains("acme/large")));
            assert_eq!(ctrl.current_draft(), "Read this");
        }
    }
}

#[test]
fn a_project_start_is_checked_in_its_folder_and_kept_separate_from_explicit_picks() {
    let mut ctrl = project_with_settings();
    let opened = act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    assert!(!has_command(&opened, |c| matches!(
        c,
        AgentCommand::FetchModes { .. } | AgentCommand::FetchEfforts { .. } | AgentCommand::SetLastPick { .. }
    )));
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("high"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("ask-first"));
    assert_eq!(ctrl.state().pending_instance(), None);
    assert_eq!(ctrl.state().pending_model(), None);
    assert_eq!(ctrl.state().pending_effort(), None);
    assert_eq!(ctrl.state().pending_mode(), None);
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    let checking = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&checking);
    assert!(has_command(
        &checking,
        |c| matches!(c,AgentCommand::FetchModes{instance:Some(id),scope:s,..} if id=="opencode" && *s==scope)
    ));
    let checked = ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
    no_start(&checked);
    assert!(has_command(
        &checked,
        |c| matches!(c,AgentCommand::FetchEfforts{instance:Some(id),model,scope:s} if id=="opencode" && model=="acme/large" && *s==scope)
    ));
    let start = ctrl.handle_event(catalog(scope, effort("high")));
    assert!(has_command(
        &start,
        |c| matches!(c,AgentCommand::Send{thread:None,project:Some(p),text,mode:None,model:None,effort:None,..} if **p==with_start() && text=="Read this")
    ));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t".into(),
        turn: 1,
    });
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None));
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("high"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("ask-first"));
}

#[test]
fn changing_project_defaults_cancels_a_check_but_keeps_the_draft_and_any_explicit_picks() {
    use crate::agent::slash::Run;
    let mut ctrl = project_with_settings();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Stay here".into()));
    let scope = ctrl.state().catalog_scope();
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    no_start(&ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer()))));
    assert!(ctrl.render_snapshot().checking_start);
    let reset = ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None));
    no_start(&reset);
    assert!(!ctrl.render_snapshot().checking_start);
    assert_ne!(scope, ctrl.state().catalog_scope());
    no_start(&ctrl.handle_event(catalog(scope, effort("high"))));
    assert!(ctrl.state().error().is_some_and(|e| e.contains("again")));
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("low"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "other".into(),
        model: "acme/small".into(),
    }));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("medium".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    no_start(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![with_start()], None)));
    assert_eq!(ctrl.current_draft(), "Stay here");
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/small"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("medium"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
}

#[test]
fn decision_back_restores_the_project_defaults_in_effect_at_return() {
    use crate::agent::slash::Run;
    for picked in [false, true] {
        let mut ctrl = project_with_settings();
        ctrl.handle_event(requests::threads(&[requests::link("second")]));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        assert_eq!(ctrl.state().active_instance(), Some("opencode"));
        if picked {
            ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
                instance: "opencode".into(),
                model: "acme/small".into(),
            }));
            ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("medium".into())));
        }
        let key = ctrl.current_draft_key();
        let link = requests::link("second");
        act(&mut ctrl, ThreadAction::OpenRequest(link.clone()));
        ctrl.handle_event(requests::source(&link));
        assert_eq!(ctrl.state().thread(), Some("second"));
        let mut changed = with_start();
        changed.name = "Editions".into();
        changed.start.instance = Some("other".into());
        changed.start.model = Some("beta/pro".into());
        ctrl.handle_event(AgentEvent::Projects(vec![], vec![changed], None));
        let back = act(&mut ctrl, ThreadAction::BackFromVisit);
        assert_eq!(ctrl.state().draft_project().unwrap().name, "Editions");
        if picked {
            assert_eq!(ctrl.state().active_instance(), Some("opencode"));
            assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/small"));
            assert_eq!(ctrl.state().shown_effort().as_deref(), Some("medium"));
        } else {
            assert_eq!(ctrl.state().active_instance(), Some("other"));
            assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
        }
        assert_eq!(ctrl.current_draft_key(), key);
        assert!(ctrl.current_draft().is_empty());
        assert!(!has_command(&back, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    }
}

#[test]
fn project_choices_are_resolved_again_on_retarget_and_when_a_draft_reopens() {
    let mut ctrl = project_with_settings();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    let first = ctrl.render_snapshot().active_unsent.unwrap();
    assert_eq!(
        ctrl.render_snapshot().unsent_threads[0].instance.as_deref(),
        Some("opencode")
    );
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Other text".into()));
    let mut updated = with_start();
    updated.start.model = Some("beta/pro".into());
    updated.start.effort = None;
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![updated, saved("two", "/other/Books")],
        None,
    ));
    act(&mut ctrl, ThreadAction::OpenDraft(first));
    assert_eq!(ctrl.current_draft(), "Read this");
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
    assert_eq!(ctrl.state().shown_effort(), None);
    no_start(&retarget(&mut ctrl, Some("two")));
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("low"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
    assert_eq!(ctrl.current_draft(), "Read this");
}

#[test]
fn an_unavailable_project_choice_keeps_the_text_quotes_and_attachments_for_a_deliberate_retry() {
    use crate::agent::controller::StagedDocument;
    let mut ctrl = project_with_settings();
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Consider this".into()));
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "excerpt".into(),
        markdown: "excerpt".into(),
        is_code: false,
        code_language: None,
        comment: "source".into(),
        ..Default::default()
    })));
    let target_key = ctrl.attachment_intake_context().0;
    ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key,
        images: vec![],
        documents: vec![StagedDocument {
            id: 0,
            name: "Notes".into(),
            path: "/work/Notes".into(),
            canonical_path: "/work/Notes".into(),
            size: Some(16),
        }],
        notice: None,
    });
    let before = ctrl.render_snapshot();
    assert_eq!(before.staged_documents.len(), 1);
    no_start(&retarget(&mut ctrl, Some("one")));
    let scope = ctrl.state().catalog_scope();
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let mut offer = sample_offer();
    offer.models.truncate(1);
    no_start(&ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(offer))));
    assert!(ctrl.state().draft_problem().is_some_and(|e| e.contains("acme/large")));
    no_start(&ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer()))));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    no_start(&ctrl.handle_event(catalog(scope, effort("low"))));
    assert!(ctrl.state().draft_problem().is_some_and(|e| e.contains("high")));
    assert_eq!(ctrl.current_draft(), "Consider this");
    assert_eq!(ctrl.render_snapshot().staged_documents, before.staged_documents);
    assert_eq!(ctrl.render_snapshot().staged_quotes, before.staged_quotes);
    assert_eq!(ctrl.state().thread(), None);
}

#[test]
fn project_modes_cannot_widen_settings_and_removed_harnesses_do_not_fall_back() {
    let mut ctrl = project_with_settings();
    ctrl.handle_event(AgentEvent::DefaultMode("ask-first".into()));
    let mut project = with_start();
    project.start.mode = Some("full-access".into());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project.clone()], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Draft".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().draft_problem().is_some_and(|e| e.contains("access")));
    project.start.instance = Some("gone".into());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    ctrl.handle_event(AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
        instances: vec![crate::agent::tests::harness_instance(
            "opencode", "opencode", "OpenCode",
        )],
        ..Default::default()
    }));
    assert_eq!(ctrl.state().active_instance(), Some("gone"));
    assert!(ctrl.state().instance_unusable().is_some());
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(ctrl.current_draft(), "Draft");
}

#[test]
fn a_late_refusal_after_the_start_changed_keeps_the_message_and_shows_the_new_choices() {
    let mut ctrl = project_with_settings();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_event(catalog(scope, effort("high")));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None));
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
    ctrl.handle_event(refusal(&sent, "project-error", "Check the new choices and try again."));
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.current_draft(), "Read this");
    assert_eq!(ctrl.state().error(), Some("Check the new choices and try again."));
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &retry,
        |c| matches!(c,AgentCommand::FetchModes{instance:Some(id),..} if id=="other")
    ));
    no_start(&retry);
}

#[test]
fn an_echo_of_a_picker_choice_does_not_cancel_the_effort_query_for_that_choice() {
    use crate::agent::slash::Run;
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
    let pick = ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    assert!(has_command(
        &pick,
        |c| matches!(c,AgentCommand::FetchEfforts{model,..} if model=="acme/large")
    ));
    let mut echoed = status(true, true);
    echoed.last_pick.instance = Some("opencode".into());
    echoed.last_pick.model = Some("acme/large".into());
    ctrl.handle_event(AgentEvent::Status(echoed));
    ctrl.handle_event(catalog(scope, effort("high")));
    assert!(ctrl.state().has_efforts_for("acme/large"));
}

#[test]
fn a_first_send_names_the_default_harness_that_supplied_the_project_mode() {
    let mut ctrl = project_controller();
    let AgentEvent::Instances(mut settings) = settings_event() else {
        unreachable!()
    };
    settings.new_thread.instance = Some("opencode".into());
    settings.new_thread.model = None;
    settings.new_thread.effort = None;
    ctrl.handle_event(AgentEvent::Instances(settings));
    let mut project = saved("one", "/work/Books");
    project.start.mode = Some("ask-first".into());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Review the last chapter".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |cmd| matches!(
        cmd, AgentCommand::Send { project: Some(p), mode: None, .. }
            if p.start.instance.as_deref() == Some("opencode") && p.start.mode.as_deref() == Some("ask-first")
    )));
    assert!(ctrl.state().draft_project().unwrap().start.instance.is_none());
}

#[test]
fn a_pinned_harness_losing_the_project_mode_cancels_a_pending_folder_check() {
    use crate::agent::slash::Run;
    for update in ["instances", "status", "order"] {
        let mut ctrl = project_controller();
        let AgentEvent::Instances(mut settings) = settings_event() else {
            unreachable!()
        };
        settings.new_thread.model = None;
        settings.new_thread.effort = None;
        settings.new_thread.instance = (update != "order").then(|| "opencode".into());
        settings.instances.reverse();
        ctrl.handle_event(AgentEvent::Instances(settings.clone()));
        let mut project = saved("one", "/work/Books");
        project.start.mode = Some("ask-first".into());
        ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
            instance: "opencode".into(),
            model: "acme/large".into(),
        }));
        assert_eq!(ctrl.state().pending_instance(), Some("opencode"));
        assert_eq!(ctrl.state().shown_mode().as_deref(), Some("ask-first"));
        let scope = ctrl.state().catalog_scope();
        ctrl.handle_intent(AgentIntent::DraftChanged("Review the last chapter".into()));
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        assert!(ctrl.render_snapshot().checking_start);
        let changed = if update == "status" {
            let mut info = status(true, true);
            info.harness_ids = vec!["other".into(), "opencode".into()];
            info.new_thread = settings.new_thread;
            info.new_thread.instance = Some("other".into());
            AgentEvent::Status(info)
        } else {
            if update == "order" {
                settings.instances.reverse();
            } else {
                settings.new_thread.instance = Some("other".into());
            }
            AgentEvent::Instances(settings)
        };
        no_start(&ctrl.handle_event(changed));
        assert_eq!(ctrl.state().active_instance(), Some("opencode"));
        assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
        assert!(!ctrl.render_snapshot().checking_start, "{update}");
        no_start(&ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer()))));
        assert_eq!(ctrl.current_draft(), "Review the last chapter");
        assert!(ctrl.state().error().is_some_and(|e| e.contains("again")));
    }
}

#[test]
fn a_changed_inherited_start_does_not_submit_a_draft_waiting_for_folder_capabilities() {
    let mut ctrl = project_controller();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_intent(AgentIntent::DraftChanged("Consider this".into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let mut settings = status(true, true);
    settings.new_thread.model = Some("acme/large".into());
    no_start(&ctrl.handle_event(AgentEvent::Status(settings)));
    no_start(&ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer()))));
    assert_eq!(ctrl.current_draft(), "Consider this");
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    assert!(!ctrl.render_snapshot().checking_start);
    assert!(ctrl.state().error().is_some_and(|e| e.contains("again")));
}

#[test]
fn a_first_message_waits_for_the_access_a_harness_sets_itself_and_then_goes() {
    use crowbar_protocol::lever::AccessMode;
    let asks = |effects: &[AgentEffect]| has_command(effects, |cmd| matches!(cmd, AgentCommand::FetchModes { .. }));
    let all = ["read-only", "workspace-write", AccessMode::AUTO_ID];
    for (saved, started, offered) in [
        (None, false, &all[..]),
        (Some("read-only"), false, &all[..]),
        (None, true, &all[..]),
        (None, false, &all[..2]),
    ] {
        let (mut ctrl, before) = codex_draft(saved, started);
        assert!(!ctrl.state().destination_chosen() && !ctrl.state().offer_known());
        assert_eq!(ctrl.render_snapshot().send_blocker(), None, "{saved:?}");
        let held = ctrl.handle_intent(AgentIntent::Enter);
        no_start(&held);
        assert_eq!(ctrl.state().error(), None, "{saved:?}");
        assert_eq!(
            ctrl.render_snapshot().send_blocker(),
            Some("Checking access for this harness…")
        );
        assert_eq!((asks(&before), asks(&held)), (started, !started));
        let answered = codex_offers(&mut ctrl, offered);
        let sent: Vec<_> = answered
            .iter()
            .filter_map(|effect| match effect {
                AgentEffect::SendLeverCommand(AgentCommand::Send {
                    thread,
                    instance,
                    text,
                    mode,
                    ..
                }) => Some((thread.as_deref(), instance.as_deref(), text.as_str(), mode.as_deref())),
                _ => None,
            })
            .collect();
        if offered.len() == all.len() {
            assert_eq!(sent, [(None, Some("coding"), "Check this", None)], "{saved:?}");
            assert_eq!(
                ctrl.state().shown_mode().as_deref(),
                saved.or(Some(AccessMode::AUTO_ID))
            );
        } else {
            assert!(sent.is_empty());
            assert!(ctrl.state().error().is_some_and(|e| e.starts_with("Choose access.")));
            assert_eq!(ctrl.current_draft(), "Check this");
        }
        assert!(!ctrl.render_snapshot().checking_start);
    }
}

#[test]
fn a_first_message_held_for_access_stays_with_a_reason_when_the_check_fails_or_the_start_changes() {
    let changes = [
        "failed",
        "error",
        "disconnected",
        "mode",
        "remembered",
        "last pick",
        "default",
        "kind",
    ];
    for (changed, reopened) in changes
        .into_iter()
        .flat_map(|changed| [(changed, false), (changed, true)])
    {
        let (mut ctrl, _) = codex_draft(Some("read-only"), false);
        if reopened {
            let draft = ctrl.render_snapshot().active_unsent.unwrap();
            act(&mut ctrl, ThreadAction::NewInProject("one".into()));
            act(&mut ctrl, ThreadAction::OpenDraft(draft));
            assert!(ctrl.state().destination_chosen() && ctrl.state().draft_project().is_none());
        }
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        assert!(ctrl.render_snapshot().checking_start, "{changed}, reopened: {reopened}");
        assert_eq!(
            ctrl.render_snapshot().send_blocker(),
            Some("Checking access for this harness…")
        );
        let mut settings = codex_settings(Some("read-only"));
        let told = match changed {
            "failed" => {
                let scope = ctrl.state().catalog_scope();
                ctrl.handle_event(AgentEvent::Catalog {
                    scope,
                    instance: Some("coding".into()),
                    reply: Box::new(AgentEvent::Error {
                        code: "harness".into(),
                        message: "Codex did not answer.".into(),
                        request: None,
                    }),
                })
            }
            "error" => ctrl.handle_event(AgentEvent::Error {
                code: "harness".into(),
                message: "Codex did not answer.".into(),
                request: None,
            }),
            "disconnected" => ctrl.handle_event(AgentEvent::Disconnected),
            "default" => ctrl.handle_event(AgentEvent::DefaultMode("full-access".into())),
            _ => {
                match changed {
                    "mode" => settings.new_thread.mode = Some("full-access".into()),
                    "remembered" => {
                        settings
                            .new_thread
                            .remembered_modes
                            .insert("coding".into(), "full-access".into());
                    }
                    "kind" => {
                        settings.instances =
                            vec![crate::agent::tests::harness_instance("coding", "claude-code", "Coding")];
                    }
                    _ => settings.last_pick.model = Some("acme/large".into()),
                }
                ctrl.handle_event(AgentEvent::Instances(settings))
            }
        };
        no_start(&told);
        assert!(!ctrl.render_snapshot().checking_start, "{changed}");
        if matches!(changed, "failed" | "error") {
            assert_eq!(ctrl.state().error(), Some("Codex did not answer."));
        }
        no_start(&codex_offers(&mut ctrl, &["read-only", "full-access"]));
        assert_eq!(ctrl.current_draft(), "Check this", "{changed}");
        if changed != "disconnected" {
            let reason = match changed {
                "failed" | "error" => "Codex did not answer.",
                _ => "again",
            };
            assert!(
                ctrl.state().error().is_some_and(|e| e.contains(reason)),
                "{changed}, reopened: {reopened}"
            );
            ctrl.handle_intent(AgentIntent::DraftChanged("Check this now".into()));
            no_start(&codex_offers(&mut ctrl, &["read-only", "full-access"]));
            assert_eq!(ctrl.state().error(), None, "{changed}");
            ctrl.handle_event(AgentEvent::Error {
                code: "harness".into(),
                message: "Something else.".into(),
                request: None,
            });
            assert!(ctrl.state().error().is_some());
            no_start(&codex_offers(&mut ctrl, &["read-only", "full-access"]));
            assert_eq!(ctrl.state().error(), None, "{changed}: an offer ends other errors");
        }
    }
}

#[test]
fn a_first_message_held_for_access_goes_though_the_harness_starts_meanwhile() {
    let (mut ctrl, _) = codex_draft(Some("read-only"), false);
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let settings = codex_settings(Some("read-only"));
    let started = StatusInfo {
        harness_started: true,
        harness_ids: vec!["coding".into()],
        harnesses: vec!["Coding".into()],
        new_thread: settings.new_thread.clone(),
        ..status(true, true)
    };
    no_start(&ctrl.handle_event(AgentEvent::Instances(settings)));
    no_start(&ctrl.handle_event(AgentEvent::Status(started)));
    assert!(ctrl.render_snapshot().checking_start, "{:?}", ctrl.state().error());
    let sent = codex_offers(&mut ctrl, &["read-only"]);
    assert!(has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send { .. })));
}

fn codex_settings(mode: Option<&str>) -> crowbar_protocol::lever::InstancesSnapshot {
    crowbar_protocol::lever::InstancesSnapshot {
        instances: vec![crate::agent::tests::harness_instance("coding", "codex", "Coding")],
        new_thread: crowbar_protocol::lever::NewThreadStart {
            instance: Some("coding".into()),
            mode: mode.map(Into::into),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A new thread outside a project with a message typed for Codex, whose own
/// access is not known yet, and what the drawer asked for on the way.
fn codex_draft(saved: Option<&str>, started: bool) -> (AgentController, Vec<AgentEffect>) {
    let mut ctrl = AgentController::new(true);
    ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            harness_started: started,
            ..status(true, true)
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![self::saved("one", "/work/Books")],
        None,
    ));
    let mut asked = ctrl.handle_event(AgentEvent::Instances(codex_settings(saved)));
    asked.extend(act(&mut ctrl, ThreadAction::New));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check this".into()));
    (ctrl, asked)
}

fn codex_offers(ctrl: &mut AgentController, modes: &[&str]) -> Vec<AgentEffect> {
    let mut offer = sample_offer();
    offer.instance = Some("coding".into());
    offer.modes = modes
        .iter()
        .map(|id| ModeInfo {
            id: (*id).into(),
            name: (*id).into(),
        })
        .collect();
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(AgentEvent::Catalog {
        scope,
        instance: Some("coding".into()),
        reply: Box::new(AgentEvent::Offer(offer)),
    })
}

#[test]
fn a_kept_auto_pick_uses_the_new_harness_mode_even_with_full_access_saved() {
    use crate::agent::slash::Run;
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::{AccessMode, InstancesSnapshot, NewThreadStart};
    let instances = |default: &str| {
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("coding", "codex", "Coding"),
                harness_instance("writing", "antigravity", "Writing"),
            ],
            new_thread: NewThreadStart {
                instance: Some(default.into()),
                mode: Some("full-access".into()),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    let offer = |id: &str, auto: &str| {
        let mut offer = sample_offer();
        offer.instance = Some(id.into());
        offer.modes.push(ModeInfo {
            id: auto.into(),
            name: "Auto".into(),
        });
        AgentEvent::Offer(offer)
    };
    for reconnect in [false, true] {
        let mut ctrl = project_controller();
        ctrl.handle_event(instances("coding"));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_event(offer("coding", AccessMode::AUTO_ID));
        ctrl.handle_intent(AgentIntent::Pick(Run::PickMode(AccessMode::AUTO_ID.into())));
        ctrl.handle_intent(AgentIntent::DraftChanged("Check this".into()));
        assert_eq!(ctrl.state().pending_mode(), Some(AccessMode::AUTO_ID));
        if reconnect {
            ctrl.handle_event(AgentEvent::Disconnected);
            no_start(&ctrl.handle_intent(AgentIntent::Enter));
            assert!(!ctrl.state().error().is_some_and(|e| e.contains("Checking access")));
            let connected = ctrl.handle_event(AgentEvent::Connected {
                status: StatusInfo {
                    harnesses: vec!["Coding".into(), "Writing".into()],
                    harness_ids: vec!["coding".into(), "writing".into()],
                    sign_in: Default::default(),
                    default_mode: Some("full-access".into()),
                    new_thread: NewThreadStart {
                        instance: Some("writing".into()),
                        mode: Some("full-access".into()),
                        ..Default::default()
                    },
                    ..status(true, true)
                },
                resumed: None,
                preserved_thread: None,
                resume_error: None,
            });
            let early = ctrl.handle_event(offer("writing", "auto"));
            assert_eq!(ctrl.state().active_instance(), Some("writing"));
            assert_eq!(ctrl.state().shown_mode(), None);
            assert!(ctrl.state().draft_problem().is_none());
            assert_eq!(
                ctrl.render_snapshot().send_blocker(),
                Some("Checking access for this harness…")
            );
            let held = ctrl.handle_intent(AgentIntent::Enter);
            no_start(&held);
            assert!(
                [connected, early, held]
                    .iter()
                    .any(|effects| has_command(effects, |cmd| matches!(cmd, AgentCommand::FetchInstances)))
            );
            assert_eq!(ctrl.current_draft(), "Check this");
        }
        ctrl.handle_event(instances("writing"));
        ctrl.handle_event(offer("writing", "auto"));
        assert_eq!(ctrl.state().shown_mode().as_deref(), Some("auto"));
        assert!(ctrl.state().picker_modes().contains(&"auto"));
        assert!(ctrl.state().draft_problem().is_none());
        assert!(has_command(
            &ctrl.handle_intent(AgentIntent::Enter),
            |cmd| matches!(cmd, AgentCommand::Send { instance: Some(instance), mode: Some(mode), .. }
            if instance == "writing" && mode == "auto")
        ));
    }
}

#[test]
fn an_offer_before_the_instance_snapshot_cannot_send_with_the_wrong_default() {
    use crate::agent::slash::Run;
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::{InstancesSnapshot, NewThreadStart};
    let mut ctrl = project_controller();
    let settings = NewThreadStart {
        instance: Some("work".into()),
        remembered_modes: [("work".into(), "full-access".into())].into(),
        ..Default::default()
    };
    ctrl.handle_event(AgentEvent::Status(StatusInfo {
        harnesses: vec!["Work".into(), "Personal".into()],
        harness_ids: vec!["work".into(), "personal".into()],
        sign_in: Default::default(),
        default_mode: Some("full-access".into()),
        new_thread: settings.clone(),
        ..status(true, true)
    }));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let pick = ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "personal".into(),
        model: "acme/small".into(),
    }));
    let offer = Offer {
        instance: Some("personal".into()),
        ..sample_offer()
    };
    let offered = ctrl.handle_event(AgentEvent::Offer(offer.clone()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
    let send = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&send);
    assert!(
        [pick, offered, send]
            .iter()
            .any(|effects| has_command(effects, |cmd| matches!(cmd, AgentCommand::FetchInstances)))
    );
    assert_eq!(ctrl.state().shown_mode(), None);
    assert_eq!(ctrl.current_draft(), "Review this");
    no_start(&ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![
            harness_instance("work", "claude-code", "Work"),
            harness_instance("personal", "opencode", "Personal"),
        ],
        new_thread: settings,
        ..Default::default()
    })));
    assert!(ctrl.state().modes().is_empty());
    no_start(&ctrl.handle_event(AgentEvent::Offer(offer)));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
    assert!(has_command(
        &ctrl.handle_intent(AgentIntent::Enter),
        |cmd| matches!(cmd, AgentCommand::Send { instance: Some(instance), mode: None, .. } if instance == "personal")
    ));
}

#[test]
fn the_project_ceiling_waits_for_the_harness_even_when_the_offer_arrives_first() {
    use crate::agent::slash::Run;
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::{InstancesSnapshot, NewThreadStart};
    for (mode, explicit) in [
        ("ask-first", false),
        ("auto", false),
        ("full-access", false),
        ("ask-first", true),
    ] {
        let mut ctrl = project_controller();
        let settings = NewThreadStart {
            mode: Some("full-access".into()),
            ..Default::default()
        };
        ctrl.handle_event(AgentEvent::Status(StatusInfo {
            harnesses: vec!["Work".into()],
            harness_ids: vec!["work".into()],
            sign_in: Default::default(),
            default_mode: Some("full-access".into()),
            new_thread: settings.clone(),
            ..status(true, true)
        }));
        let mut project = saved("one", "/work/Books");
        project.start.mode = Some(mode.into());
        ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
        let opened = act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        let mut offer = sample_offer();
        offer.instance = Some("work".into());
        offer.modes.push(ModeInfo {
            id: "auto".into(),
            name: "Auto".into(),
        });
        let offered = ctrl.handle_event(AgentEvent::Offer(offer.clone()));
        if explicit {
            ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
        }
        ctrl.handle_intent(AgentIntent::DraftChanged("Read this".into()));
        if !explicit {
            let held = ctrl.handle_intent(AgentIntent::Enter);
            no_start(&held);
            assert!(
                [opened, offered, held]
                    .iter()
                    .any(|effects| has_command(effects, |cmd| matches!(cmd, AgentCommand::FetchInstances)))
            );
            assert!(ctrl.state().draft_problem().is_none());
            assert!(!ctrl.state().error().is_some_and(|e| e.contains("widen")));
            assert_eq!(ctrl.current_draft(), "Read this");
            no_start(&ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
                instances: vec![harness_instance("work", "claude-code", "Work")],
                new_thread: settings,
                ..Default::default()
            })));
            no_start(&ctrl.handle_event(AgentEvent::Offer(offer)));
            assert_eq!(ctrl.state().shown_mode().as_deref(), Some(mode));
        }
        let picked = explicit.then_some("full-access");
        assert!(has_command(
            &ctrl.handle_intent(AgentIntent::Enter),
            |cmd| matches!(cmd, AgentCommand::Send { project: Some(project), mode: choice, .. }
                if choice.as_deref() == picked && project.start.mode.as_deref() == Some(mode))
        ));
    }
}

#[test]
fn the_folder_check_tracks_effective_access_even_when_the_settings_alone_do_not_tell_it() {
    let mut ctrl = project_controller();
    let mut info = status(true, true);
    info.default_mode = Some("full-access".into());
    info.new_thread.mode = Some("auto".into());
    ctrl.handle_event(AgentEvent::Status(info.clone()));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
    info.new_thread.mode = None;
    ctrl.handle_event(AgentEvent::Status(info.clone()));
    assert_eq!(ctrl.state().catalog_scope(), scope);
    ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.render_snapshot().checking_start);
    info.default_mode = Some("ask-first".into());
    no_start(&ctrl.handle_event(AgentEvent::Status(info)));
    assert_ne!(ctrl.state().catalog_scope(), scope);
    assert!(!ctrl.render_snapshot().checking_start);
    no_start(&ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer()))));
    assert_eq!(ctrl.current_draft(), "Review this");
}

#[test]
fn an_early_offer_never_uses_codex_home_access_in_place_of_the_project_file() {
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::{AccessMode, AccessSource, InstancesSnapshot, NewThreadStart};
    for (home, folder, disabled) in [
        (AccessMode::AUTO_ID, Some("unrestricted"), false),
        ("read-only", Some("unrestricted"), false),
        ("unrestricted", Some("read-only"), false),
        ("read-only", Some("unrestricted"), true),
        (AccessMode::AUTO_ID, None, false),
    ] {
        let mut ctrl = project_controller();
        let settings = NewThreadStart {
            instance: disabled.then(|| "offline".into()),
            mode: disabled.then(|| "read-only".into()),
            ..Default::default()
        };
        let updated = ctrl.handle_event(AgentEvent::Status(StatusInfo {
            harnesses: vec!["Work".into()],
            harness_ids: vec!["work".into()],
            sign_in: Default::default(),
            default_mode: Some(home.into()),
            new_thread: settings.clone(),
            ..status(true, true)
        }));
        let opened = act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        let offer = Offer {
            instance: Some("work".into()),
            access_source: folder.map(|_| AccessSource::Project),
            requires_mode: folder.is_none(),
            modes: [folder.unwrap_or("read-only"), home]
                .map(|id| ModeInfo {
                    id: id.into(),
                    name: id.into(),
                })
                .to_vec(),
            ..sample_offer()
        };
        let offered = ctrl.handle_event(AgentEvent::Offer(offer.clone()));
        ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
        let held = ctrl.handle_intent(AgentIntent::Enter);
        no_start(&held);
        assert!(
            [updated, opened, offered, held]
                .iter()
                .any(|effects| has_command(effects, |cmd| matches!(cmd, AgentCommand::FetchInstances)))
        );
        assert_eq!(ctrl.current_draft(), "Review this");
        assert!(ctrl.state().awaiting_instance_access());
        assert_eq!(ctrl.state().shown_mode(), None);
        no_start(&ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
            instances: vec![harness_instance("work", "codex", "Work")],
            new_thread: settings,
            ..Default::default()
        })));
        no_start(&ctrl.handle_event(AgentEvent::Offer(offer)));
        let Some(folder) = folder else {
            assert_eq!(
                ctrl.render_snapshot().send_blocker(),
                Some("Choose access before sending")
            );
            no_start(&ctrl.handle_intent(AgentIntent::Enter));
            assert_eq!(ctrl.current_draft(), "Review this");
            continue;
        };
        assert_eq!(ctrl.state().shown_mode().as_deref(), Some(folder));
        assert_eq!(ctrl.state().shown_access_source(), Some("Project config.toml"));
        assert!(has_command(&ctrl.handle_intent(AgentIntent::Enter), |cmd| matches!(
            cmd,
            AgentCommand::Send {
                project: Some(_),
                mode: None,
                ..
            }
        )));
    }
}

#[test]
fn a_project_waiting_for_access_still_reports_when_all_harnesses_are_off() {
    let mut ctrl = project_controller();
    let mut project = saved("one", "/work/Books");
    project.start.instance = Some("work".into());
    project.start.mode = Some("auto".into());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(AgentEvent::Status(StatusInfo {
        harnesses: Vec::new(),
        harness_ids: Vec::new(),
        ..status(false, false)
    }));
    ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
    assert!(ctrl.state().awaiting_instance_access());
    assert_eq!(
        ctrl.render_snapshot().send_blocker(),
        Some("Turn on a harness in Lever Settings")
    );
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(
        ctrl.state().error(),
        Some("Draft not sent. Turn on a harness in Lever Settings.")
    );
    assert_eq!(ctrl.current_draft(), "Review this");
    no_start(&ctrl.handle_event(AgentEvent::Status(status(true, true))));
    assert_eq!(ctrl.state().error(), None);
    assert_eq!(ctrl.current_draft(), "Review this");
}

#[test]
fn a_project_draft_survives_a_refused_send_and_settings_repair() {
    use crowbar_protocol::lever::InstancesSnapshot;

    for repaired in [
        AgentEvent::Status(status(true, true)),
        AgentEvent::Instances(codex_settings(None)),
    ] {
        let mut ctrl = project_controller();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
            settings_error: Some("Invalid field".into()),
            ..Default::default()
        }));
        ctrl.handle_intent(AgentIntent::DraftChanged("Review this".into()));
        no_start(&ctrl.handle_intent(AgentIntent::Enter));
        assert_eq!(
            ctrl.state().error(),
            Some("Lever couldn’t read its settings file. Open Lever Settings for details.")
        );
        no_start(&ctrl.handle_event(repaired));
        assert!(!ctrl.state().no_harness());
        assert_eq!(ctrl.state().error(), None);
        assert_eq!(ctrl.current_draft(), "Review this");
    }
}
