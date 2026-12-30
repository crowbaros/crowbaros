// SPDX-License-Identifier: MIT
mod conversations;
mod linked;
mod paired;
mod secrets;
mod work_folder;

use super::*;
use crate::agent::controller::{
    ClipboardShareMode, DraftArchive, QuoteSource, QuoteTarget, StagedDocument, StagedImage,
};
use crate::agent::slash::Run;

fn connected(available: bool) -> AgentEvent {
    let mut status = status(true, available);
    status.harness_started = false;
    if !available {
        status.harness_ids.clear();
        status.harnesses.clear();
    }
    AgentEvent::Connected {
        status,
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    }
}

fn restored() -> AgentController {
    let mut ctrl = AgentController::restore(DraftArchive::default(), 12);
    ctrl.handle_event(connected(true));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
        Some("/home/person".into()),
    ));
    ctrl
}

fn archive(effects: &[AgentEffect]) -> DraftArchive {
    let saved: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            AgentEffect::SaveDrafts(value) => Some(value.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 1);
    let bytes = serde_json::to_vec(saved[0]).unwrap();
    let result: DraftArchive = serde_json::from_slice(&bytes).unwrap();
    assert!(result.valid());
    result
}

fn ordered(ctrl: &AgentController) -> Vec<&str> {
    ctrl.project().saved.iter().map(|p| p.id.as_str()).collect()
}

#[test]
fn leaving_manual_order_restores_the_order_of_unvisited_projects_before_the_next_watch_update() {
    let mut ctrl = restored();
    act(
        &mut ctrl,
        ThreadAction::MoveProject {
            project: "one".into(),
            up: false,
        },
    );
    assert_eq!(ordered(&ctrl), ["two", "one"]);
    act(&mut ctrl, ThreadAction::RecentProjects);
    assert_eq!(ordered(&ctrl), ["one", "two"]);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
        None,
    ));
    assert_eq!(ordered(&ctrl), ["one", "two"]);
}

#[test]
fn a_keyboard_summon_applies_recent_use_to_a_list_that_never_left_the_screen() {
    let mut ctrl = restored();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    assert_eq!(ordered(&ctrl), ["one", "two"]);
    let effects = ctrl.handle_intent(AgentIntent::TakeKeyboard);
    assert_eq!(ordered(&ctrl), ["two", "one"]);
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::SyncAgentView)));
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::NotifyDrawer)));
    let effects = ctrl.handle_intent(AgentIntent::TakeKeyboard);
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::SyncAgentView)));
}

#[test]
fn recent_use_and_manual_order_keep_pins_first_and_remember_the_last_draft_in_each_project() {
    use crate::agent::controller::ListPlace;
    let projects = || {
        let mut pinned = saved("pin", "/art");
        pinned.pinned = true;
        AgentEvent::Projects(vec![], vec![saved("one", "/one"), saved("two", "/two"), pinned], None)
    };
    let mut ctrl = restored();
    ctrl.handle_event(projects());
    assert_eq!(ordered(&ctrl), ["pin", "one", "two"]);
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    assert_eq!(ordered(&ctrl), ["pin", "one", "two"]);
    ctrl.handle_intent(AgentIntent::ListShown);
    assert_eq!(ordered(&ctrl), ["pin", "two", "one"]);
    ctrl.handle_intent(AgentIntent::DraftChanged("Second".into()));
    let second = active(&ctrl);
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("First".into()));
    let first = active(&ctrl);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ordered(&ctrl), ["pin", "one", "two"]);
    let up = |id: &str| ThreadAction::MoveProject {
        project: id.into(),
        up: true,
    };
    act(&mut ctrl, up("one"));
    assert!(!ctrl.manual_order());
    act(&mut ctrl, up("two"));
    assert!(ctrl.manual_order());
    act(&mut ctrl, ThreadAction::FocusProject(Some("one".into())));
    assert_eq!(ordered(&ctrl), ["pin", "two", "one"]);
    assert_eq!(ctrl.render_snapshot().active_unsent.as_ref(), Some(&first));
    let place = ListPlace {
        expanded: ["one".into(), "two".into()].into(),
        pages: [("one".into(), 2)].into(),
        focus: Some(first.clone()),
        offset: -140,
        ..Default::default()
    };
    let saved = archive(&ctrl.handle_intent(AgentIntent::RememberList(place.clone())));
    let mut ctrl = AgentController::restore(saved, 14);
    ctrl.handle_event(connected(true));
    ctrl.handle_event(projects());
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(ctrl.state().list_view());
    assert_eq!(ctrl.list_place(), &place);
    assert_eq!(ctrl.focused_project(), Some("one"));
    assert_eq!(ctrl.render_snapshot().active_unsent.as_ref(), Some(&first));
    assert_eq!(ordered(&ctrl), ["pin", "two", "one"]);
    assert_eq!(ctrl.new_thread_action(), ThreadAction::NewInProject("one".into()));
    act(&mut ctrl, ThreadAction::FocusProject(None));
    assert_eq!(ctrl.new_thread_action(), ThreadAction::New);
    act(&mut ctrl, ThreadAction::RecentProjects);
    assert_eq!(ordered(&ctrl), ["pin", "one", "two"]);
    act(&mut ctrl, ThreadAction::FocusProject(Some("two".into())));
    assert_eq!(ctrl.render_snapshot().active_unsent.as_ref(), Some(&second));
    assert_eq!(ordered(&ctrl), ["pin", "one", "two"]);
    ctrl.handle_intent(AgentIntent::ListShown);
    assert_eq!(ordered(&ctrl), ["pin", "two", "one"]);
    ctrl.handle_event(AgentEvent::Projects(vec![], Vec::new(), None));
    assert_eq!(ctrl.focused_project(), None);
    assert_eq!(ctrl.render_snapshot().unsent_threads.len(), 2);
}

#[test]
fn a_list_with_no_drafts_recovers_its_thread_selection_and_reading_position() {
    use crate::agent::controller::{ListPlace, ReadingPlace};
    let mut ctrl = restored();
    let mut thread = listed_thread("older", "Read on", "/work/Books");
    thread.project = Some("one".into());
    let list = AgentEvent::Threads {
        threads: vec![thread],
        finished: false,
    };
    ctrl.handle_event(list.clone());
    act(&mut ctrl, ThreadAction::Open("older".into()));
    ctrl.handle_event(
        crate::agent::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"older","turns":[]
        }))
        .unwrap(),
    );
    let reading = ReadingPlace {
        message: None,
        offset: -123,
        turn: 7,
        distance: -13,
        height: 87,
        at_bottom: false,
        composer: false,
    };
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: "older".into(),
        place: reading,
    });
    act(&mut ctrl, ThreadAction::FocusProject(Some("one".into())));
    let place = ListPlace {
        focus: Some("thread:older".into()),
        ..Default::default()
    };
    let saved = archive(&ctrl.handle_intent(AgentIntent::RememberList(place.clone())));
    assert!(saved.drafts.is_empty() && saved.listed);
    let mut ctrl = AgentController::restore(saved, 13);
    ctrl.handle_event(connected(true));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![super::saved("one", "/work/Books")],
        None,
    ));
    ctrl.handle_event(list);
    assert!(ctrl.state().list_view());
    assert_eq!(ctrl.list_place(), &place);
    assert_eq!(ctrl.render_snapshot().selected_thread.as_deref(), Some("older"));
    act(&mut ctrl, ThreadAction::Open("older".into()));
    assert_eq!(ctrl.render_snapshot().place, Some(reading));
}

#[test]
fn a_request_elsewhere_keeps_the_saved_destination_even_if_the_shell_restarts_during_the_visit() {
    for listed in [false, true] {
        let mut ctrl = restored();
        act(&mut ctrl, ThreadAction::FocusProject(Some("one".into())));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        let mut saved = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Keep writing".into())));
        let draft = saved.active.clone().unwrap();
        if listed {
            saved = archive(&act(&mut ctrl, ThreadAction::List));
        }
        let link = requests::link("second");
        ctrl.handle_event(requests::threads(std::slice::from_ref(&link)));
        act(&mut ctrl, ThreadAction::OpenRequest(link.clone()));
        let visiting = ctrl.handle_event(requests::source(&link));
        assert_eq!(ctrl.state().thread(), Some("second"));
        assert!(
            !visiting
                .iter()
                .any(|effect| matches!(effect, AgentEffect::SaveDrafts(_)))
        );
        let mut ctrl = AgentController::restore(saved, 15);
        ctrl.handle_event(connected(true));
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        assert_eq!(ctrl.focused_project(), Some("one"));
        assert_eq!(ctrl.state().list_view(), listed);
        assert_eq!(ctrl.render_snapshot().active_unsent.as_ref(), Some(&draft));
        if !listed {
            assert_eq!(ctrl.current_draft(), "Keep writing");
        }
    }
}

#[test]
fn a_restored_project_draft_waits_for_the_first_list_before_reporting_a_changed_folder() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let drafts = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Keep writing".into())));
    let mut ctrl = AgentController::restore(drafts, 13);
    ctrl.handle_event(connected(true));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.render_snapshot().send_blocker(), Some("Loading projects…"));
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_none());
    let list = || AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None);
    no_replay(&ctrl.handle_event(list()));
    assert!(ctrl.render_snapshot().send_blocker().is_none());
    ctrl.handle_event(AgentEvent::Projects(vec![], Vec::new(), None));
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().unwrap().contains("folder changed"));
    no_replay(&ctrl.handle_event(list()));
    assert!(ctrl.state().error().is_none());
    assert!(ctrl.render_snapshot().send_blocker().is_none());
    assert_eq!(ctrl.current_draft(), "Keep writing");
}

#[test]
fn project_edits_refresh_the_visible_and_saved_labels_without_retargeting_drafts() {
    use crowbar_protocol::lever::{ProjectIcon, UpdateProject};
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Read".into()));
    let change = UpdateProject {
        project: "one".into(),
        name: Some("Notes".into()),
        pinned: Some(true),
        icon: Some(ProjectIcon::Image),
        ..Default::default()
    };
    let effects = act(&mut ctrl, ThreadAction::UpdateProject(Box::new(change.clone())));
    assert!(effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::UpdateProject(change))));
    assert_eq!(ctrl.state().draft_project().unwrap().name, "Books");
    let mut updated = saved("one", "/replaced");
    updated.name = "Notes".into();
    updated.icon = ProjectIcon::Image;
    updated.pinned = true;
    let saved = archive(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![updated], None)));
    let current = ctrl.state().draft_project().unwrap();
    assert_eq!(current.name, "Notes");
    assert_eq!(current.icon, ProjectIcon::Image);
    assert!(current.pinned);
    assert_eq!(current.primary, "/work/Books");
    assert_eq!(saved.drafts[0].project.as_ref(), Some(current));
    assert_eq!(saved.drafts[0].text, "Read");
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().unwrap().contains("folder changed"));
}

fn image(label: &str) -> StagedImage {
    StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: Some(label.into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: None,
    }
}

fn attachment(target_key: String, name: &str) -> AgentIntent {
    AgentIntent::StageAttachments {
        target_key,
        images: vec![image("diagram.png")],
        documents: vec![StagedDocument {
            id: 0,
            name: name.into(),
            path: format!("/work/{name}"),
            canonical_path: format!("/work/{name}"),
            size: Some(42),
        }],
        notice: None,
    }
}

fn quote(owner: String, comment: &str) -> AgentIntent {
    AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Draft(owner)),
        preview: "Excerpt".into(),
        markdown: "Excerpt".into(),
        is_code: false,
        code_language: None,
        comment: comment.into(),
        source: Some(QuoteSource {
            app_id: Some("editor".into()),
            title: Some("Report".into()),
            file_path: Some("/work/Notes.md".into()),
            line_start: Some(7),
            ..Default::default()
        }),
        images: vec![image("source.png")],
    }))
}

fn active(ctrl: &AgentController) -> String {
    ctrl.render_snapshot().active_unsent.unwrap()
}

#[test]
fn losing_a_thread_with_staged_content_and_no_text_returns_to_the_list() {
    for content in [
        attachment("older".into(), "outline.txt"),
        quote_for(QuoteTarget::Thread("older".into())),
    ] {
        let mut ctrl = restored();
        ctrl.handle_event(AgentEvent::Threads {
            threads: vec![listed_thread("older", "Read on", "/work/Books")],
            finished: false,
        });
        act(&mut ctrl, ThreadAction::Open("older".into()));
        ctrl.handle_event(
            crate::agent::wire::parse_agent_event(&serde_json::json!({
                "reply":"resumed","thread":"older","cwd":"/work/Books","turns":[]
            }))
            .unwrap(),
        );
        ctrl.handle_intent(content);
        assert!(ctrl.current_draft().is_empty());
        assert!(ctrl.has_staged_quotes() || !ctrl.render_snapshot().staged_documents.is_empty());
        ctrl.handle_event(AgentEvent::Disconnected);
        ctrl.handle_event(connected(true));
        assert!(ctrl.state().list_view());
        no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    }
}

#[test]
fn changing_draft_material_keeps_the_folder_warning_until_a_fresh_check() {
    use crowbar_protocol::lever::DirectoryIdentity;

    let mut ctrl = restored();
    let mut project = saved("one", "/work/Books");
    project
        .folder_identities
        .insert(project.primary.clone(), DirectoryIdentity("1:2".into()));
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this note".into()));
    let id = active(&ctrl);
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    let warning = "The project folder is missing.";
    no_replay(&ctrl.handle_event(catalog(
        ctrl.state().catalog_scope(),
        AgentEvent::Error {
            code: "project-error".into(),
            message: warning.into(),
            request: None,
        },
    )));
    let recovery = ctrl.render_snapshot().draft_recovery.unwrap();
    for change in [
        attachment(id.clone(), "Chapter.pdf"),
        quote(id.clone(), "Keep this excerpt"),
        AgentIntent::ClearQuotes,
        AgentIntent::RestoreQuotes,
    ] {
        no_replay(&ctrl.handle_intent(change));
        assert_eq!(ctrl.state().error(), Some(warning));
        assert_eq!(ctrl.render_snapshot().draft_recovery.as_ref(), Some(&recovery));
    }
    no_replay(&act(&mut ctrl, ThreadAction::ToggleShareMenu));
    assert!(ctrl.render_snapshot().share_menu.is_some());
    assert_eq!(ctrl.state().error(), Some(warning));
    no_replay(&act(
        &mut ctrl,
        ThreadAction::PickClipboardShare(ClipboardShareMode::Once),
    ));
    assert!(ctrl.render_snapshot().share_menu.is_none());
    assert_eq!(ctrl.state().error(), Some(warning));
    no_replay(&act(&mut ctrl, ThreadAction::ClearClipboardShare));
    assert_eq!(ctrl.render_snapshot().draft_recovery.as_ref(), Some(&recovery));
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::CloneProject);
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("/other".into()));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    let draft = ctrl.render_snapshot();
    assert_eq!(draft.draft_recovery, Some(recovery));
    assert_eq!(draft.draft, "Keep this note");
    assert_eq!(draft.staged_documents.len(), 1);
    assert_eq!(draft.staged_quotes.len(), 1);
    act(&mut ctrl, ThreadAction::FindDestination { new_thread: false });
    no_replay(&act(&mut ctrl, ThreadAction::SetDestination(None)));
    assert!(!ctrl.state().showing_project_error());
    assert!(ctrl.render_snapshot().draft_recovery.is_none());
}

fn no_replay(effects: &[AgentEffect]) {
    no_start(effects);
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        AgentEffect::GrantShare(_)
            | AgentEffect::BindShare { .. }
            | AgentEffect::Root(_)
            | AgentEffect::SendWithShare { .. }
            | AgentEffect::ResumeAndSend { .. }
    )));
}

fn saved_event(drafts: &DraftArchive, saved: bool) -> AgentEvent {
    AgentEvent::DraftStorage {
        key: drafts.key().map(str::to_owned),
        saved,
    }
}

#[test]
fn a_staged_editor_quote_recovers_its_selection_without_a_window_from_the_old_session() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the location".into()));
    let id = active(&ctrl);
    let effects = ctrl.handle_intent(quote_for(QuoteTarget::Draft(id)));
    let before = ctrl.render_snapshot();
    let mut expected = before.staged_quotes[0].clone();
    assert_eq!(
        expected.source.as_mut().unwrap().window_id.take().as_deref(),
        Some("source")
    );
    let mut ctrl = AgentController::restore(archive(&effects), 101);
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    let after = ctrl.render_snapshot();
    assert_eq!(after.staged_quotes, vec![expected]);
    assert_eq!(ctrl.current_draft(), "Check the location");
}

#[test]
fn an_archived_project_puts_its_draft_away_and_restore_leaves_the_share_off() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep for tomorrow".into()));
    let key = active(&ctrl);
    act(
        &mut ctrl,
        ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance),
    );
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);
    let project = saved("one", "/work/Books");
    let mut hidden = project.clone();
    hidden.archive = Some("a1".into());
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![hidden], vec![], None)));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_some_and(|text| text.contains("Archived")));
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None)));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    assert_eq!(ctrl.render_snapshot().unsent_threads[0].id, key);
    assert_eq!(ctrl.current_draft(), "Keep for tomorrow");
}

#[test]
fn undo_of_the_open_draft_has_no_permission_to_share() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep for tomorrow".into()));
    let key = active(&ctrl);
    act(
        &mut ctrl,
        ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance),
    );
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);
    no_replay(&act(&mut ctrl, ThreadAction::DiscardDraft(key)));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    no_replay(&act(&mut ctrl, ThreadAction::UndoOrganization));
    let restored = ctrl.render_snapshot().unsent_threads[0].id.clone();
    no_replay(&act(&mut ctrl, ThreadAction::OpenDraft(restored)));
    assert_eq!(ctrl.current_draft(), "Keep for tomorrow");
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
}

#[test]
fn undo_restores_only_the_discarded_material_with_a_fresh_owner_and_no_replay() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("First\n  Keep spacing ".into()));
    let first = active(&ctrl);
    ctrl.handle_intent(quote(first.clone(), "Check the source"));
    ctrl.handle_intent(attachment(first.clone(), "Plan.pdf"));
    let before = ctrl.render_snapshot();
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("Other work".into()));
    let current = active(&ctrl);
    no_replay(&act(&mut ctrl, ThreadAction::DiscardDraft(first.clone())));
    assert_eq!(ctrl.render_snapshot().undo, Some("Draft discarded"));
    let undo = act(&mut ctrl, ThreadAction::UndoOrganization);
    no_replay(&undo);
    assert_eq!(active(&ctrl), current);
    assert_eq!(ctrl.current_draft(), "Other work");
    assert_eq!(ctrl.render_snapshot().undo, None);
    let stored = archive(&undo);
    let restored = stored.drafts.iter().find(|draft| draft.id != current).unwrap();
    assert_ne!(restored.id, first);
    assert_eq!(stored.drafts.len(), 2);
    assert!(!stored.images.contains_key(&first));
    no_replay(&act(&mut ctrl, ThreadAction::OpenDraft(restored.id.clone())));
    let after = ctrl.render_snapshot();
    assert_eq!(ctrl.current_draft(), "First\n  Keep spacing ");
    assert_eq!(ctrl.state().draft_project().unwrap().id, "one");
    assert_eq!(after.staged_quotes, before.staged_quotes);
    assert_eq!(after.staged_images, before.staged_images);
    assert_eq!(after.staged_documents, before.staged_documents);
    no_replay(&act(&mut ctrl, ThreadAction::UndoOrganization));
    assert_eq!(ctrl.render_snapshot().unsent_threads.len(), 2);
}

#[test]
fn three_started_drafts_recover_once_with_destinations_staging_and_the_first_keystroke_offline() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickSwitch {
        id: "fast".into(),
        on: true,
    }));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("First\n  Keep spacing ".into()));
    let first = active(&ctrl);
    ctrl.handle_intent(quote(first.clone(), "Check the source"));
    ctrl.handle_intent(attachment(first.clone(), "Budget.pdf"));
    let before = ctrl.render_snapshot();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "work".into(),
        model: "beta/pro".into(),
    }));
    ctrl.handle_intent(AgentIntent::DraftChanged("Second".into()));
    let second = active(&ctrl);
    act(&mut ctrl, ThreadAction::New);
    let drafts = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Home".into())));
    let home = active(&ctrl);
    assert_eq!(
        drafts.drafts.iter().map(|d| &d.id).collect::<Vec<_>>(),
        [&home, &second, &first]
    );
    assert_eq!(drafts.active.as_ref(), Some(&home));
    let mut ctrl = AgentController::restore(drafts, 101);
    let opened = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(opened.contains(&AgentEffect::SetComposerText("Home".into())));
    assert_eq!(ctrl.state().draft_project(), None);
    no_replay(&ctrl.handle_intent(AgentIntent::DraftChanged("Home!".into())));
    no_replay(&ctrl.handle_event(connected(false)));
    assert!(ctrl.composer_visible());
    assert_eq!(ctrl.current_draft(), "Home!");
    let listed = archive(&act(&mut ctrl, ThreadAction::List));
    let mut ctrl = AgentController::restore(listed, 102);
    no_replay(&ctrl.handle_event(connected(false)));
    assert!(
        ctrl.handle_intent(AgentIntent::DrawerOpened)
            .contains(&AgentEffect::Focus(FocusTarget::Surface))
    );
    assert!(ctrl.state().list_view());
    assert!(!ctrl.state().needs_first_run_card());
    let opened = act(&mut ctrl, ThreadAction::OpenDraft(second.clone()));
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), "Second");
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    assert_eq!(ctrl.state().active_instance(), Some("work"));
    assert_eq!(ctrl.state().pending_model(), Some("beta/pro"));
    no_replay(&ctrl.handle_intent(AgentIntent::DraftChanged("Second!".into())));
    act(&mut ctrl, ThreadAction::OpenDraft(first.clone()));
    assert_eq!(ctrl.current_draft(), "First\n  Keep spacing ");
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    assert_eq!(ctrl.state().draft_project().unwrap().id, "one");
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
    assert_eq!(ctrl.state().pending_model(), Some("acme/large"));
    assert_eq!(ctrl.state().pending_effort(), Some("high"));
    assert_eq!(ctrl.state().draft_picks().switches, [("fast".to_owned(), true)].into());
    assert_eq!(ctrl.state().pending_mode(), Some("full-access"));
    let after = ctrl.render_snapshot();
    assert_eq!(after.staged_images, before.staged_images);
    assert_eq!(after.staged_documents, before.staged_documents);
    assert_eq!(after.staged_quotes, before.staged_quotes);
    assert_eq!(after.unsent_threads.len(), 3);
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    let opened = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    ctrl.handle_intent(AgentIntent::DraftChanged("First\n  Keep spacing !".into()));
    ctrl.handle_intent(quote(first.clone(), "New note"));
    let drafts = archive(&ctrl.handle_intent(attachment(first.clone(), "More.pdf")));
    assert_eq!(drafts.quotes[&first].len(), 2);
    assert_eq!(drafts.images[&first].len(), 2);
    assert_eq!(drafts.documents[&first].len(), 2);
    assert_eq!(drafts.drafts[0].text, "Home!");
    assert_eq!(drafts.drafts[1].text, "Second!");
    assert_eq!(drafts.drafts[2].text, "First\n  Keep spacing !");
    assert!(drafts.followups.is_empty() && drafts.pending.is_none());
    let mut ctrl = AgentController::restore(drafts, 103);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(active(&ctrl), first);
    let remaining = archive(&act(&mut ctrl, ThreadAction::DiscardDraft(second.clone())));
    assert_eq!(remaining.drafts.len(), 2);
    assert!(remaining.drafts.iter().all(|d| d.id != second));
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("No collisions".into()));
    assert!(![first, second, home].contains(&active(&ctrl)));
}

fn start(ctrl: &mut AgentController, shared: bool) -> DraftArchive {
    act(ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Original".into()));
    let id = active(ctrl);
    ctrl.handle_intent(quote(id.clone(), "Check this"));
    ctrl.handle_intent(attachment(id, "Plan.pdf"));
    if shared {
        act(ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance));
    }
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    no_replay(&effects);
    let record = archive(&effects);
    assert_eq!(record.pending.as_ref().unwrap().text, "Original");
    assert_eq!(record.key().unwrap().len(), 32);
    record
}

#[test]
fn a_first_attachment_keeps_its_project_only_until_lever_reports_the_destination() {
    for summary_first in [false, true] {
        for project in [None, Some("one"), Some("two")] {
            let mut ctrl = restored();
            act(&mut ctrl, ThreadAction::NewInProject("one".into()));
            ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
            let id = active(&ctrl);
            ctrl.handle_intent(attachment(id, "Plan.pdf"));
            let drafts = archive(&ctrl.handle_intent(AgentIntent::Enter));
            ctrl.handle_event(saved_event(&drafts, true));
            assert!(ctrl.state().sending());
            let mut row = listed_thread("first", "Plan", "/work/Books");
            row.project = project.map(str::to_owned);
            let summary = AgentEvent::Threads {
                threads: vec![row],
                finished: false,
            };
            let sent = AgentEvent::Sent {
                thread: "first".into(),
                turn: 1,
            };
            if summary_first {
                ctrl.handle_event(summary);
                ctrl.handle_event(sent);
            } else {
                ctrl.handle_event(sent);
                assert_eq!(ctrl.state().open_thread_project(), Some("one"));
                assert!(ctrl.state().awaiting_thread_summary());
                ctrl.handle_event(summary);
            }
            assert_eq!(ctrl.state().open_thread_project(), project);
            assert!(!ctrl.state().awaiting_thread_summary());
            assert!(ctrl.state().draft_project().is_none());
        }
    }
}

#[test]
fn an_unrelated_error_cannot_settle_a_sending_draft_or_revoke_its_share() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, true);
    for saved in [false, true] {
        if saved {
            let effects = ctrl.handle_event(saved_event(&drafts, true));
            assert!(effects.iter().any(|e| matches!(e, AgentEffect::SendWithShare { .. })));
        }
        let effects = ctrl.handle_event(AgentEvent::Error {
            code: "storage-error".into(),
            message: "Could not save the title".into(),
            request: None,
        });
        assert!(ctrl.state().sending());
        assert!(!effects.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })));
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::ResolveDraft { .. }
        )));
    }
    let done = archive(&ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    }));
    assert!(done.pending.is_none() && done.drafts.is_empty());
}

fn delayed_grant(thread: &str, request: Option<&str>) -> AgentIntent {
    AgentIntent::ShareGrantFailed {
        thread: Some(thread.into()),
        request: request.map(str::to_owned),
        kind: Some(ShareKind::Clipboard),
        target: None,
        message: "Clipboard unavailable".into(),
    }
}

fn submitted_share(ctrl: &mut AgentController, drafts: &DraftArchive) -> String {
    ctrl.handle_event(saved_event(drafts, true))
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendWithShare { grants, .. } => Some(grants[0].thread.clone()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_delayed_grant_failure_leaves_the_new_draft_and_its_pending_share_alone() {
    let mut ctrl = restored();
    ctrl.handle_event(AgentEvent::Sent {
        thread: "earlier".into(),
        turn: 1,
    });
    let granted = act(
        &mut ctrl,
        ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance),
    );
    assert!(granted.iter().any(|effect| matches!(effect,
        AgentEffect::GrantShare(grant) if grant.thread == "earlier")));
    let drafts = start(&mut ctrl, true);
    let pending = submitted_share(&mut ctrl, &drafts);
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![listed_thread("earlier", "Which chapter?", "/work/Books")],
        finished: false,
    });
    for failure in [delayed_grant("earlier", None), delayed_grant("earlier", Some("ask"))] {
        let effects = ctrl.handle_intent(failure);
        assert_eq!(
            ctrl.state().error(),
            Some("Share failed in “Which chapter?” — Clipboard unavailable")
        );
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::ResolveDraft { .. }
        )));
        assert!(ctrl.state().sending());
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, AgentEffect::RevokeShare { thread, .. } if thread == &pending))
        );
    }
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "later".into(),
        turn: 1,
    });
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AgentEffect::BindShare { from, thread }
        if from == &pending && thread == "later"))
    );
    assert!(archive(&effects).pending.is_none());
}

#[test]
fn a_share_failure_after_reconnecting_does_not_blame_a_different_thread() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, true);
    let pending = submitted_share(&mut ctrl, &drafts);
    ctrl.handle_event(AgentEvent::Disconnected);
    let connected = ctrl.handle_event(connected(true));
    assert!(has_command(&connected, |cmd| matches!(cmd,
        AgentCommand::ResolveDraft { key } if Some(key.as_str()) == drafts.key())));
    let effects = ctrl.handle_intent(delayed_grant(&pending, None));
    assert_eq!(
        ctrl.state().error(),
        Some("An earlier Share failed. Clipboard unavailable")
    );
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::ResolveDraft { .. }
    )));
    let done = ctrl.handle_event(AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: None,
    });
    assert!(archive(&done).pending.is_none());
    assert_eq!(ctrl.current_draft(), "Original");
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
}

#[test]
fn a_failed_share_card_answer_can_be_retried_while_a_different_draft_awaits_its_receipt() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_event(AgentEvent::Disconnected);
    let connected = ctrl.handle_event(connected(true));
    assert!(has_command(&connected, |cmd| matches!(cmd,
        AgentCommand::ResolveDraft { key } if Some(key.as_str()) == drafts.key())));
    act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let record = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"t-1","title":"Chapter","working":true,
        "turns":[{"turn":1,"message":"Read the clipboard","state":"working","answer":"",
            "share_requests":[{"request":"ask","kind":"clipboard","state":"waiting"}]}]
    }))
    .unwrap();
    ctrl.handle_event(record);
    let answer = || AgentIntent::AnswerShare {
        request: "ask".into(),
        answer: "once".into(),
    };
    ctrl.handle_intent(answer());
    assert_eq!(
        ctrl.state().turns()[0].share_requests[0].sending.as_deref(),
        Some("once")
    );
    let failed = ctrl.handle_intent(delayed_grant("t-1", Some("ask")));
    let card = &ctrl.state().turns()[0].share_requests[0];
    assert!(card.sending.is_none());
    assert_eq!(card.error.as_deref(), Some("Clipboard unavailable"));
    assert!(!has_command(&failed, |cmd| matches!(
        cmd,
        AgentCommand::ResolveDraft { .. }
    )));
    assert!(ctrl.handle_intent(answer()).iter().any(|effect| matches!(effect,
        AgentEffect::AnswerShareWithGrant { request, .. } if request == "ask")));
    let settled = ctrl.handle_event(AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: None,
    });
    assert!(archive(&settled).pending.is_none());
    assert_eq!(ctrl.state().thread(), Some("t-1"));
}

#[test]
fn a_failed_grant_for_the_submitted_draft_releases_only_its_share_and_checks_its_receipt() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, true);
    let pending = submitted_share(&mut ctrl, &drafts);
    let effects = ctrl.handle_intent(delayed_grant(&pending, None));
    assert!(!ctrl.state().sending());
    assert!(effects.iter().any(|effect| matches!(effect,
        AgentEffect::RevokeShare { thread, .. } if thread == &pending)));
    assert!(has_command(&effects, |cmd| matches!(cmd,
        AgentCommand::ResolveDraft { key } if Some(key.as_str()) == drafts.key())));
    let done = ctrl.handle_event(AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: None,
    });
    assert!(archive(&done).pending.is_none());
    assert_eq!(ctrl.current_draft(), "Original");
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
}

#[test]
fn a_delayed_worker_stop_cannot_cancel_a_newer_first_send() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, true);
    let pending = submitted_share(&mut ctrl, &drafts);
    for draft_key in [None, Some("earlier".into())] {
        let effects = ctrl.handle_intent(AgentIntent::SendNotSent {
            thread: None,
            draft_key,
            message: "Stopped before sending".into(),
        });
        assert!(ctrl.state().sending());
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, AgentEffect::RevokeShare { thread, .. } if thread == &pending))
        );
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::ResolveDraft { .. }
        )));
    }
    let effects = ctrl.handle_intent(AgentIntent::SendNotSent {
        thread: None,
        draft_key: drafts.key().map(str::to_owned),
        message: "Stopped before sending".into(),
    });
    assert!(!ctrl.state().sending());
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, AgentEffect::RevokeShare { thread, .. } if thread == &pending))
    );
    assert!(archive(&effects).pending.is_none());
    assert_eq!(ctrl.current_draft(), "Original");
}

#[test]
fn only_the_refusal_for_the_submitted_draft_checks_its_receipt() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    let key = drafts.key().unwrap();
    let effects = ctrl.handle_event(AgentEvent::Error {
        code: "project-error".into(),
        message: "Check the folder.".into(),
        request: Some(key.into()),
    });
    assert!(!ctrl.state().sending());
    assert!(has_command(&effects, |cmd| matches!(
        cmd, AgentCommand::ResolveDraft { key: id } if id == key
    )));
    let done = archive(&ctrl.handle_event(AgentEvent::DraftResolved {
        key: key.into(),
        thread: None,
    }));
    assert!(done.pending.is_none());
    assert_eq!(ctrl.current_draft(), "Original");
    assert_eq!(ctrl.render_snapshot().staged_documents.len(), 1);
    assert_eq!(ctrl.state().error(), Some("Check the folder."));
}

#[test]
fn a_disconnect_during_a_successful_save_keeps_the_draft_without_reporting_a_storage_failure() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, true);
    let effects = ctrl.handle_event(AgentEvent::Error {
        code: crate::agent::types::DISCONNECTED.into(),
        message: "Lever disconnected".into(),
        request: None,
    });
    no_replay(&effects);
    let saved = ctrl.handle_event(saved_event(&drafts, true));
    no_replay(&saved);
    assert!(archive(&saved).pending.is_none());
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.current_draft(), "Original");
    assert_eq!(
        ctrl.state().error(),
        Some("Lever disconnected before sending. Try again when it reconnects.")
    );
    no_replay(&ctrl.handle_event(AgentEvent::Disconnected));
    let connected = ctrl.handle_event(connected(true));
    no_replay(&connected);
    assert!(!has_command(&connected, |cmd| matches!(
        cmd,
        AgentCommand::ResolveDraft { .. }
    )));
    assert_eq!(ctrl.current_draft(), "Original");
}

#[test]
fn the_first_send_waits_for_a_durable_record_and_stop_or_failure_cannot_release_it() {
    for interruption in ["stop", "disk", "disconnect"] {
        let mut ctrl = restored();
        let drafts = start(&mut ctrl, true);
        let after = match interruption {
            "stop" => ctrl.handle_intent(AgentIntent::StopAllFromMark),
            "disk" => ctrl.handle_event(saved_event(&drafts, false)),
            _ => ctrl.handle_event(AgentEvent::Disconnected),
        };
        if interruption != "stop" {
            no_replay(&after);
        }
        assert!(archive(&after).pending.is_none());
        assert!(!ctrl.state().sending());
        assert_eq!(ctrl.current_draft(), "Original");
        assert_eq!(ctrl.render_snapshot().staged_documents.len(), 1);
        no_replay(&ctrl.handle_event(saved_event(&drafts, true)));
    }
}

#[test]
fn an_unresolved_first_send_keeps_its_destination_until_the_receipt_arrives() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_event(AgentEvent::Disconnected);
    let owner = active(&ctrl);
    assert!(!ctrl.render_snapshot().can_change_destination);
    for project in [Some("two"), None] {
        no_replay(&retarget(&mut ctrl, project));
        assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
        assert!(!ctrl.project_form_open());
    }
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Other project".into()));
    let other = active(&ctrl);
    assert_ne!(other, owner);
    assert!(ctrl.render_snapshot().can_change_destination);
    no_replay(&retarget(&mut ctrl, None));
    assert!(ctrl.state().draft_project().is_none());
    no_replay(&retarget(&mut ctrl, Some("two")));
    ctrl.handle_intent(attachment(other.clone(), "Other.pdf"));
    ctrl.handle_event(connected(true));
    let after = archive(&ctrl.handle_event(AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: Some("t-1".into()),
    }));
    assert_eq!(active(&ctrl), other);
    assert_eq!(after.drafts.len(), 1);
    assert_eq!(after.drafts[0].project.as_ref().unwrap().id, "two");
    assert_eq!(after.drafts[0].text, "Other project");
    assert_eq!(after.documents[&other][0].name, "Other.pdf");
    assert!(after.followups.is_empty());
}

#[test]
fn an_attachment_only_followup_does_not_resave_an_unchanged_pending_send_on_restart() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_intent(attachment(active(&ctrl), "Later.pdf"));
    let sent = archive(&ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    }));
    assert_eq!(sent.followups["t-1"], "");
    assert_eq!(sent.documents["t-1"][0].name, "Later.pdf");
    let next = start(&mut ctrl, false);
    assert_eq!(next.followups["t-1"], "");
    let mut ctrl = AgentController::restore(next.clone(), 17);
    let effects = ctrl.handle_event(saved_event(&next, true));
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::SaveDrafts(_))));
    assert!(ctrl.render_snapshot().draft_threads.contains("t-1"));
}

#[test]
fn a_harness_command_gets_a_receipt_when_sent_from_an_empty_composer() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::DraftChanged("/compact".into()));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending(), "{effects:?}");
    no_replay(&effects);
    let drafts = archive(&effects);
    let owner = active(&ctrl);
    let key = drafts.key().unwrap().to_owned();
    assert_eq!(drafts.drafts[0].text, "/compact");
    assert!(has_command(
        &ctrl.handle_event(saved_event(&drafts, true)),
        |cmd| matches!(
            cmd, AgentCommand::Send { draft_key: Some(id), text, .. } if *id == key && text == "/compact"
        )
    ));
    let mut ctrl = AgentController::restore(drafts, 100);
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    no_replay(&ctrl.handle_event(connected(true)));
    let recovery = ctrl.handle_event(AgentEvent::DraftResolved { key, thread: None });
    no_replay(&recovery);
    assert_eq!(archive(&recovery).drafts[0].text, "/compact");
    act(&mut ctrl, ThreadAction::List);
    act(&mut ctrl, ThreadAction::OpenDraft(owner));
    assert_eq!(ctrl.current_draft(), "/compact");
    ctrl.handle_intent(AgentIntent::DraftChanged("/compact with notes".into()));
    assert_eq!(ctrl.render_snapshot().unsent_threads[0].text, "/compact with notes");
    ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
}

#[test]
fn an_unsubmitted_project_draft_survives_clone_edits_and_restart_without_saving_the_form() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the chapter".into()));
    let owner = active(&ctrl);
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::CloneProject);
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged(
        "https://name:private@example.org/Reading.git".into(),
    ));
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("~/Reading".into()));
    no_replay(&ctrl.handle_event(AgentEvent::Disconnected));
    assert!(ctrl.project().clone_request().is_err());
    let saved = archive(&ctrl.handle_intent(attachment(owner.clone(), "Chapter.pdf")));
    let bytes = serde_json::to_string(&saved).unwrap();
    assert!(!bytes.contains("private") && !bytes.contains("Reading"));
    let mut ctrl = AgentController::restore(saved, 101);
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    let effects = ctrl.handle_event(connected(true));
    no_replay(&effects);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, AgentEffect::CloneRepository(_)))
    );
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::OpenProject { .. }
    )));
    assert!(!ctrl.project_form_open());
    assert_eq!(active(&ctrl), owner);
    assert_eq!(ctrl.current_draft(), "Check the chapter");
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    assert_eq!(ctrl.render_snapshot().staged_documents[0].name, "Chapter.pdf");
}

#[test]
fn a_late_receipt_neither_cancels_a_clone_nor_takes_the_keyboard_from_its_form() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_intent(AgentIntent::DraftChanged("Original\nKeep this".into()));
    ctrl.handle_event(connected(true));
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::CloneProject);
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Reading.git".into()));
    super::clone::review(&mut ctrl);
    let job = act(&mut ctrl, ThreadAction::ConfirmClone)
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::CloneRepository(job) => Some(job),
            _ => None,
        })
        .unwrap();
    let settled = ctrl.handle_event(AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: Some("t-1".into()),
    });
    no_replay(&settled);
    assert!(!job.cancelled());
    assert!(ctrl.project_form_open());
    assert!(!settled.iter().any(|e| matches!(e, AgentEffect::Focus(_))));
    assert_eq!(archive(&settled).followups["t-1"], "Keep this");
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "Keep this");
    act(&mut ctrl, ThreadAction::CancelClone);
    assert!(job.cancelled());
}

#[test]
fn back_from_a_request_follows_the_draft_when_its_first_send_was_saved() {
    for receipt_in_list in [false, true] {
        let mut ctrl = restored();
        let drafts = start(&mut ctrl, false);
        ctrl.handle_event(saved_event(&drafts, true));
        ctrl.handle_event(AgentEvent::Disconnected);
        ctrl.handle_intent(AgentIntent::DraftChanged("Original\nKeep writing".into()));
        ctrl.handle_event(connected(true));
        let link = requests::link("second");
        ctrl.handle_event(requests::threads(std::slice::from_ref(&link)));
        act(&mut ctrl, ThreadAction::List);
        let resolve = |ctrl: &mut AgentController| {
            let settled = ctrl.handle_event(AgentEvent::DraftResolved {
                key: drafts.key().unwrap().into(),
                thread: Some("t-1".into()),
            });
            no_replay(&settled);
            assert!(!settled.iter().any(|e| matches!(e, AgentEffect::Focus(_))));
            assert_eq!(archive(&settled).followups["t-1"], "Keep writing");
        };
        if receipt_in_list {
            resolve(&mut ctrl);
        }
        act(&mut ctrl, ThreadAction::OpenRequest(link.clone()));
        ctrl.handle_event(requests::source(&link));
        assert_eq!(ctrl.pending_question().unwrap().thread, "second");
        if !receipt_in_list {
            resolve(&mut ctrl);
        }
        assert_eq!(ctrl.state().thread(), Some("second"));
        let back = act(&mut ctrl, ThreadAction::BackFromVisit);
        no_replay(&back);
        assert_eq!(ctrl.state().thread(), Some("t-1"));
        assert!(back.contains(&AgentEffect::Focus(FocusTarget::Composer)));
        assert!(ctrl.render_snapshot().unsent_threads.is_empty());
        assert_eq!(ctrl.current_draft(), "Keep writing");
    }
}

#[test]
fn a_lost_acknowledgement_reconciles_exactly_once_without_replaying_or_restoring_grants() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, true);
    let sent = ctrl.handle_event(saved_event(&drafts, true));
    assert!(sent.iter().any(|effect| matches!(effect,
        AgentEffect::SendWithShare { command: AgentCommand::Send { draft_key: Some(key), shares, .. }, .. }
        if Some(key.as_str()) == drafts.key() && !shares.is_empty()
    )));
    no_replay(&ctrl.handle_event(saved_event(&drafts, true)));
    let down = ctrl.handle_event(AgentEvent::Disconnected);
    assert!(down.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    let reconnected = ctrl.handle_event(connected(true));
    no_replay(&reconnected);
    assert!(has_command(&reconnected, |c| matches!(c,
        AgentCommand::ResolveDraft { key } if Some(key.as_str()) == drafts.key()
    )));
    let mut ctrl = AgentController::restore(drafts.clone(), 20);
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    let reconnected = ctrl.handle_event(connected(true));
    no_replay(&reconnected);
    assert!(has_command(&reconnected, |c| matches!(
        c,
        AgentCommand::ResolveDraft { .. }
    )));
    let owner = active(&ctrl);
    no_replay(&act(&mut ctrl, ThreadAction::DiscardDraft(owner.clone())));
    assert_eq!(active(&ctrl), owner);
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    no_replay(&ctrl.handle_event(AgentEvent::DraftResolved {
        key: "0".repeat(32),
        thread: Some("wrong".into()),
    }));
    assert_eq!(active(&ctrl), owner);
    ctrl.handle_intent(AgentIntent::DraftChanged("Original\nMore".into()));
    ctrl.handle_intent(quote(owner.clone(), "Later"));
    let edited = archive(&ctrl.handle_intent(attachment(owner, "Other.pdf")));
    let mut ctrl = AgentController::restore(edited, 21);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(connected(true));
    let result = AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: Some("t-1".into()),
    };
    let reconciled = ctrl.handle_event(result.clone());
    no_replay(&reconciled);
    assert!(has_command(
        &reconciled,
        |c| matches!(c, AgentCommand::Select { thread:Some(t) } if t == "t-1")
    ));
    let recovered = archive(&reconciled);
    assert!(recovered.drafts.is_empty() && recovered.pending.is_none());
    assert_eq!(recovered.followups["t-1"], "More");
    assert_eq!(recovered.quotes["t-1"].len(), 1);
    assert_eq!(recovered.quotes["t-1"][0].comment, "Later");
    assert_eq!(recovered.documents["t-1"].len(), 1);
    assert_eq!(recovered.documents["t-1"][0].name, "Other.pdf");
    assert_eq!(recovered.images["t-1"].len(), 1);
    assert_eq!(ctrl.current_draft(), "More");
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    assert!(ctrl.handle_event(result).is_empty());
}

#[test]
fn check_delivery_only_looks_up_the_unsettled_submission_once_and_never_sends_the_edit() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    let key = drafts.key().unwrap();
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(connected(true));
    ctrl.handle_event(AgentEvent::Error {
        code: "storage-error".into(),
        message: "Disk".into(),
        request: Some(key.to_owned()),
    });
    ctrl.handle_intent(AgentIntent::DraftChanged("Edited".into()));
    let check = |ctrl: &mut AgentController, key: &str, expected: bool| {
        let effects = act(ctrl, ThreadAction::CheckDelivery(key.to_owned()));
        no_replay(&effects);
        assert_eq!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::ResolveDraft { key: id } if id == key)
            ),
            expected
        );
        assert_eq!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)), expected);
        assert_eq!(ctrl.current_draft(), "Edited");
    };
    check(&mut ctrl, "unrelated", false);
    check(&mut ctrl, key, true);
    check(&mut ctrl, key, false);
    no_replay(&ctrl.handle_event(AgentEvent::DraftResolved {
        key: key.to_owned(),
        thread: None,
    }));
    check(&mut ctrl, key, false);
}

#[test]
fn an_uncommitted_send_stays_editable_and_only_an_explicit_retry_gets_a_new_key() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    let old = drafts.key().unwrap();
    let send = ctrl.handle_event(saved_event(&drafts, true));
    assert!(has_command(
        &send,
        |c| matches!(c, AgentCommand::Send { draft_key:Some(key),.. } if key == old)
    ));
    ctrl.handle_event(AgentEvent::Disconnected);
    no_replay(&ctrl.handle_event(connected(true)));
    let refused = ctrl.handle_event(AgentEvent::Error {
        code: "storage-error".into(),
        message: "Disk".into(),
        request: Some(old.to_owned()),
    });
    no_replay(&refused);
    assert!(!ctrl.render_snapshot().checking_receipt);
    assert_eq!(
        ctrl.render_snapshot().send_blocker(),
        Some("Check delivery before sending another message")
    );
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.render_snapshot().checking_receipt);
    no_replay(&retry);
    assert!(has_command(
        &retry,
        |command| matches!(command, AgentCommand::ResolveDraft { key } if key == old)
    ));
    let repeated = ctrl.handle_intent(AgentIntent::Enter);
    no_replay(&repeated);
    assert!(!has_command(&repeated, |command| matches!(
        command,
        AgentCommand::ResolveDraft { .. }
    )));
    let result = ctrl.handle_event(AgentEvent::DraftResolved {
        key: old.to_owned(),
        thread: None,
    });
    no_replay(&result);
    assert!(archive(&result).pending.is_none());
    assert!(!ctrl.render_snapshot().checking_receipt);
    assert!(ctrl.state().error().unwrap().contains("not sent"));
    assert_eq!(ctrl.current_draft(), "Original");
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    let retry = archive(&ctrl.handle_intent(AgentIntent::Enter));
    assert_ne!(retry.key(), Some(old));
    let sent = ctrl.handle_event(saved_event(&retry, true));
    assert!(has_command(
        &sent,
        |c| matches!(c, AgentCommand::Send { draft_key: Some(key),.. } if Some(key.as_str()) == retry.key())
    ));
    let ack = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-2".into(),
        turn: 1,
    });
    let done = archive(&ack);
    assert!(done.pending.is_none() && done.drafts.is_empty() && done.followups.is_empty());
    no_replay(&ctrl.handle_event(AgentEvent::Disconnected));
    let later = ctrl.handle_event(connected(true));
    no_replay(&later);
    assert!(!has_command(&later, |cmd| matches!(
        cmd,
        AgentCommand::ResolveDraft { .. }
    )));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
}

#[test]
fn new_reuses_only_an_empty_draft_for_that_destination_and_late_files_land_on_their_owner() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let first = active(&ctrl);
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "work".into(),
        model: "beta/pro".into(),
    }));
    act(&mut ctrl, ThreadAction::List);
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    let other = active(&ctrl);
    assert_ne!(other, first);
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    assert_eq!(active(&ctrl), first);
    assert_eq!(ctrl.state().pending_model(), Some("beta/pro"));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    let (key, _) = ctrl.attachment_intake_context();
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    assert_eq!(active(&ctrl), other);
    let result = archive(&ctrl.handle_intent(attachment(key, "Notes.pdf")));
    assert_eq!(result.drafts[0].id, first);
    assert_eq!(result.drafts[0].project.as_ref().unwrap().primary, "/work/Books");
    assert_eq!(result.drafts[0].instance.as_deref(), Some("work"));
    assert_eq!(result.drafts[0].model.as_deref(), Some("beta/pro"));
    assert!(ctrl.render_snapshot().staged_documents.is_empty());
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    assert_ne!(active(&ctrl), first);
    assert!(ctrl.current_draft().is_empty());
    assert_eq!(ctrl.render_snapshot().unsent_threads.len(), 1);
}

#[test]
fn a_receipt_for_a_background_draft_never_takes_focus_or_restores_authority() {
    for list in [false, true] {
        let mut ctrl = restored();
        ctrl.handle_intent(AgentIntent::RootState {
            yolo: true,
            until: None,
            allowances: vec!["t-1".into()],
        });
        assert!(ctrl.state().root_sign().is_some());
        let first = start(&mut ctrl, true);
        ctrl.handle_event(saved_event(&first, true));
        ctrl.handle_event(AgentEvent::Disconnected);
        act(&mut ctrl, ThreadAction::New);
        let mut latest = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Working offline".into())));
        let other = active(&ctrl);
        if list {
            latest = archive(&act(&mut ctrl, ThreadAction::List));
        }
        let mut ctrl = AgentController::restore(latest, 100);
        no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
        no_replay(&ctrl.handle_event(connected(true)));
        let settled = ctrl.handle_event(AgentEvent::DraftResolved {
            key: first.key().unwrap().to_owned(),
            thread: Some("t-1".into()),
        });
        no_replay(&settled);
        assert!(!has_command(&settled, |cmd| matches!(cmd, AgentCommand::Select { .. })));
        assert!(
            !settled
                .iter()
                .any(|e| matches!(e, AgentEffect::Focus(_) | AgentEffect::SetComposerText(_)))
        );
        let record = archive(&settled);
        assert!(record.pending.is_none() && record.followups.is_empty());
        assert_eq!(record.drafts.len(), 1);
        assert_eq!(record.drafts[0].id, other);
        assert_eq!(record.drafts[0].text, "Working offline");
        assert_eq!(record.listed, list);
        assert_eq!(ctrl.state().list_view(), list);
        if !list {
            assert_eq!(active(&ctrl), other);
            assert_eq!(ctrl.current_draft(), "Working offline");
        }
        assert!(ctrl.state().root_sign().is_none());
        assert!(ctrl.state().active_allowances().is_empty());
        assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    }
}

#[test]
fn a_saved_home_draft_keeps_a_removed_harness_even_without_any_projects() {
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::InstancesSnapshot;

    let mut ctrl = AgentController::restore(DraftArchive::default(), 1);
    ctrl.handle_event(connected(true));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "other".into(),
        model: "beta/pro".into(),
    }));
    ctrl.handle_intent(AgentIntent::DraftChanged("At home".into()));
    let owner = active(&ctrl);
    let listed = archive(&act(&mut ctrl, ThreadAction::List));
    let mut ctrl = AgentController::restore(listed, 2);
    ctrl.handle_event(connected(true));
    ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![harness_instance("opencode", "opencode", "OpenCode")],
        ..Default::default()
    }));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::OpenDraft(owner));
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert!(ctrl.state().instance_unusable().is_some());
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(!ctrl.state().sending());
    let edit = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("At home!".into())));
    assert_eq!(edit.drafts[0].instance.as_deref(), Some("other"));
    assert!(edit.pending.is_none());
}

#[test]
fn a_saved_model_without_an_instance_never_lends_its_effort_to_the_last_model() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    let mut record = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Home".into())));
    record.drafts[0].instance = None;
    let mut ctrl = AgentController::restore(record, 3);
    let mut event = connected(true);
    let AgentEvent::Connected { status, .. } = &mut event else {
        unreachable!()
    };
    status.last_pick.model = Some("acme/small".into());
    ctrl.handle_event(event);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().last_model(), Some("acme/small"));
    assert_eq!(ctrl.state().pending_model(), Some("acme/large"));
    assert_eq!(ctrl.state().pending_effort(), Some("high"));
    let changed = archive(&ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "opencode".into(),
        model: "acme/small".into(),
    })));
    assert_eq!(changed.drafts[0].model.as_deref(), Some("acme/small"));
    assert_eq!(changed.drafts[0].effort, None);
    assert_eq!(ctrl.current_draft(), "Home");
}

#[test]
fn a_followup_typed_during_acknowledgement_returns_if_the_drawer_opens_before_bootstrap() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_intent(AgentIntent::DraftChanged("Original\nKeep typing".into()));
    let done = archive(&ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    }));
    assert_eq!(done.followups["t-1"], "Keep typing");
    let mut ctrl = AgentController::restore(done, 4);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    let AgentEvent::Resumed(record) = resumed() else {
        unreachable!()
    };
    let opened = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
    no_replay(&opened);
    assert_eq!(ctrl.current_draft(), "Keep typing");
    assert!(opened.contains(&AgentEffect::SetComposerText("Keep typing".into())));
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    let edit = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Keep typing!".into())));
    assert_eq!(edit.followups["t-1"], "Keep typing!");
    assert!(
        archive(&ctrl.handle_intent(AgentIntent::DraftChanged(String::new())))
            .followups
            .is_empty()
    );
    let fresh = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Regular reply".into())));
    assert_eq!(fresh.followups["t-1"], "Regular reply");
}

fn resumed() -> AgentEvent {
    crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"t-1","title":"Chapter","working":false,"turns":[]
    }))
    .unwrap()
}

#[test]
fn a_restored_recheck_can_only_go_to_its_original_assignment() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(completed_assignment("child"));
    ctrl.handle_event(finding("child", "retry"));
    let prepared = archive(&act(&mut ctrl, ThreadAction::DraftRecheck("child".into())));
    let mut orphan = prepared.clone();
    orphan.followups.clear();
    assert!(!orphan.valid());
    let note = "Check the updated tests.";
    let edited = archive(&ctrl.handle_intent(AgentIntent::DraftChanged(note.into())));
    for (record, changed) in [(&prepared, false), (&edited, false), (&edited, true)] {
        let mut reopened = AgentController::restore(record.clone(), 13);
        let AgentEvent::Resumed(mut child) = completed_assignment("child") else {
            unreachable!()
        };
        if changed {
            child.parent.as_mut().unwrap().task = "next".into();
        }
        no_replay(&reopened.handle_event(connected(true)));
        no_replay(&reopened.handle_intent(AgentIntent::DrawerOpened));
        no_replay(&act(&mut reopened, ThreadAction::Open("child".into())));
        let effects = reopened.handle_event(AgentEvent::Resumed(child));
        no_replay(&effects);
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::Recheck { .. }
        )));
        assert_eq!(reopened.current_draft(), record.followups["child"]);
        assert!(reopened.render_snapshot().recheck.is_some());
        let unedited = record == &prepared;
        assert_eq!(reopened.render_snapshot().unedited_recheck, unedited);
        if unedited {
            let cleared = archive(&act(&mut reopened, ThreadAction::ClearRecheck("child".into())));
            assert!(cleared.followups.is_empty() && cleared.rechecks.is_empty());
            assert!(serde_json::to_value(cleared).unwrap().get("rechecks").is_none());
            continue;
        }
        let send = reopened.handle_intent(AgentIntent::Enter);
        if changed {
            no_replay(&send);
            assert!(!has_command(&send, |cmd| matches!(cmd, AgentCommand::Recheck { .. })));
            assert_eq!(
                reopened.state().error(),
                Some("This assignment is no longer available.")
            );
            assert_eq!(reopened.current_draft(), note);
        } else {
            assert!(send.iter().any(|effect| matches!(effect,
                AgentEffect::SendLeverCommand(AgentCommand::Recheck {thread,task,text,..}) |
                AgentEffect::ResumeAndSend{command:AgentCommand::Recheck {thread,task,text,..},..}
                if thread=="child" && task=="retry" && text==note
            )));
        }
    }
}

#[test]
fn ordinary_followups_survive_restart_only_with_their_own_thread() {
    for working in [false, true] {
        let mut ctrl = restored();
        let open = |ctrl: &mut AgentController, id: &str| {
            no_replay(&act(ctrl, ThreadAction::Open(id.into())));
            let record = crate::agent::wire::parse_agent_event(&serde_json::json!({
                "reply":"resumed","thread":id,"working":working,"turns":[
                    {"turn":1,"state":if working {"working"} else {"done"},"message":"Night watch"}
                ]
            }))
            .unwrap();
            no_replay(&ctrl.handle_event(record));
        };
        open(&mut ctrl, "one");
        let draft = "Check the signal\n  twice 灯台";
        let first = archive(&ctrl.handle_intent(AgentIntent::DraftChanged(draft.into())));
        assert_eq!(first.followups["one"], draft);
        open(&mut ctrl, "two");
        assert!(ctrl.current_draft().is_empty());
        let files = archive(&ctrl.handle_intent(attachment("two".into(), "Map.pdf")));
        assert_eq!(files.followups["one"], draft);
        assert_eq!(files.followups["two"], "");
        assert!(!files.documents.contains_key("one"));
        let saved = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Second note".into())));
        assert_eq!(saved.followups.len(), 2);
        assert!(saved.pending.is_none());
        let mut ctrl = AgentController::restore(saved, 42);
        no_replay(&ctrl.handle_event(connected(true)));
        no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
        open(&mut ctrl, "two");
        assert_eq!(ctrl.current_draft(), "Second note");
        assert_eq!(ctrl.render_snapshot().staged_documents[0].name, "Map.pdf");
        open(&mut ctrl, "one");
        assert_eq!(ctrl.current_draft(), draft);
        assert!(ctrl.render_snapshot().staged_documents.is_empty());
        let cleared = archive(&ctrl.handle_intent(AgentIntent::DraftChanged(String::new())));
        assert!(!cleared.followups.contains_key("one"));
        assert_eq!(cleared.followups["two"], "Second note");
        let menu = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
        assert!(!menu.iter().any(|e| matches!(e, AgentEffect::SaveDrafts(_))));
        let deleted = archive(&ctrl.handle_event(AgentEvent::Lifecycle {
            thread: "two".into(),
            deleted: true,
            warning: None,
            announced: true,
        }));
        assert!(deleted.followups.is_empty() && deleted.documents.is_empty() && deleted.images.is_empty());
    }
}

#[test]
fn a_late_receipt_keeps_the_edited_quote_and_any_new_text_in_the_saved_thread() {
    for (typed_ahead, retained) in [
        ("Original", "In the thread"),
        ("Original\nWhile offline", "While offline\nIn the thread"),
    ] {
        let mut ctrl = restored();
        let draft = start(&mut ctrl, false);
        ctrl.handle_event(saved_event(&draft, true));
        ctrl.handle_event(AgentEvent::Disconnected);
        ctrl.handle_intent(AgentIntent::DraftChanged(typed_ahead.into()));
        let quote = ctrl.render_snapshot().staged_quotes[0].id;
        let edited = archive(&ctrl.handle_intent(AgentIntent::UpdateQuote {
            id: quote,
            comment: "Keep this revision".into(),
        }));
        let mut ctrl = AgentController::restore(edited, 21);
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_event(connected(true));
        act(&mut ctrl, ThreadAction::Open("t-1".into()));
        ctrl.handle_event(resumed());
        ctrl.handle_intent(AgentIntent::DraftChanged("In the thread".into()));
        let settled = ctrl.handle_event(AgentEvent::DraftResolved {
            key: draft.key().unwrap().to_string(),
            thread: Some("t-1".into()),
        });
        no_replay(&settled);
        let record = archive(&settled);
        assert_eq!(record.quotes["t-1"][0].comment, "Keep this revision");
        assert_eq!(record.followups["t-1"], retained);
        assert_eq!(ctrl.current_draft(), retained);
        assert!(!settled.iter().any(|e| matches!(e, AgentEffect::Focus(_))));
        assert_eq!(
            settled.contains(&AgentEffect::SetComposerText(retained.into())),
            typed_ahead != "Original"
        );
    }
}

#[test]
fn saved_drafts_follow_project_resets_only_for_choices_the_person_did_not_pick() {
    let mut ctrl = restored();
    ctrl.handle_event(settings_event());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![with_start()], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let inherited = active(&ctrl);
    ctrl.handle_intent(AgentIntent::DraftChanged("Inherit".into()));
    ctrl.handle_intent(quote(inherited.clone(), "Follow this"));
    ctrl.handle_intent(attachment(inherited.clone(), "Plan.pdf"));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let explicit = active(&ctrl);
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "opencode".into(),
        model: "acme/large".into(),
    }));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("ask-first".into())));
    let drafts = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Keep".into())));
    assert_eq!(drafts.drafts.len(), 2);
    assert!(!drafts.drafts[0].inherited_instance);
    assert!(drafts.drafts[1].inherited_instance);
    assert_eq!(drafts.drafts[1].model, None);
    let mut ctrl = AgentController::restore(drafts, 40);
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    no_replay(&ctrl.handle_event(connected(true)));
    no_replay(&ctrl.handle_event(settings_event()));
    let reset = ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None));
    no_replay(&reset);
    assert_eq!(active(&ctrl), explicit);
    assert_eq!(ctrl.current_draft(), "Keep");
    assert_eq!(ctrl.state().draft_picks(), with_start().start);
    let rows = ctrl.render_snapshot().unsent_threads;
    assert_eq!(rows[0].instance.as_deref(), Some("opencode"));
    assert_eq!(rows[0].model.as_deref(), Some("acme/large"));
    assert_eq!(rows[1].instance.as_deref(), Some("other"));
    assert_eq!(rows[1].model.as_deref(), Some("beta/pro"));
    no_replay(&act(&mut ctrl, ThreadAction::OpenDraft(inherited.clone())));
    assert_eq!(ctrl.current_draft(), "Inherit");
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("low"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
    let link = requests::link("second");
    ctrl.handle_event(requests::threads(std::slice::from_ref(&link)));
    act(&mut ctrl, ThreadAction::List);
    act(&mut ctrl, ThreadAction::OpenRequest(link.clone()));
    ctrl.handle_event(requests::source(&link));
    assert_eq!(ctrl.state().thread(), Some("second"));
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![with_start()], None)));
    no_replay(&act(&mut ctrl, ThreadAction::BackFromVisit));
    assert_eq!(active(&ctrl), inherited);
    assert!(ctrl.state().draft_picks().is_empty());
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("high"));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("ask-first"));
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].comment, "Follow this");
    assert_eq!(ctrl.render_snapshot().staged_documents[0].name, "Plan.pdf");
    let mut unavailable = with_start();
    unavailable.start.instance = Some("gone".into());
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![unavailable], None)));
    assert!(ctrl.state().instance_unusable().is_some());
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.current_draft(), "Inherit");
    no_replay(&act(&mut ctrl, ThreadAction::OpenDraft(explicit)));
    assert_eq!(ctrl.state().draft_picks(), with_start().start);
    assert_eq!(ctrl.current_draft(), "Keep");
}

#[test]
fn a_draft_saved_before_project_preferences_keeps_its_original_harness() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "other".into(),
        model: "beta/pro".into(),
    }));
    let record = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Written earlier".into())));
    let mut old = serde_json::to_value(record).unwrap();
    old["drafts"][0].as_object_mut().unwrap().remove("inherited_instance");
    let mut ctrl = AgentController::restore(serde_json::from_value(old).unwrap(), 41);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(connected(true));
    ctrl.handle_event(settings_event());
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![with_start()], None)));
    assert_eq!(ctrl.state().pending_instance(), Some("other"));
    assert_eq!(ctrl.state().pending_model(), Some("beta/pro"));
    assert_eq!(ctrl.current_draft(), "Written earlier");
}

#[test]
fn a_late_quote_and_a_file_for_a_blank_draft_receive_the_current_project_choices() {
    let mut ctrl = restored();
    let target = QuoteTarget::NewInProject(Box::new(saved("one", "/work/Books")));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let blank = active(&ctrl);
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    no_replay(&ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![with_start(), saved("two", "/other/Books")],
        None,
    )));
    no_replay(&ctrl.handle_intent(quote_for(target)));
    let quoted = ctrl.sticky_quote_target().unwrap().to_owned();
    let drafts = archive(&ctrl.handle_intent(attachment(blank.clone(), "Notes.pdf")));
    assert_eq!(drafts.drafts.len(), 2);
    for id in [quoted, blank] {
        no_replay(&act(&mut ctrl, ThreadAction::OpenDraft(id)));
        assert_eq!(ctrl.state().draft_project(), Some(&with_start()));
        assert!(ctrl.state().draft_picks().is_empty());
        assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    }
}

#[test]
fn a_pending_first_message_keeps_its_checked_choices_and_retries_against_the_new_defaults() {
    for saved_to_disk in [false, true] {
        let mut ctrl = restored();
        ctrl.handle_event(settings_event());
        ctrl.handle_event(AgentEvent::Projects(vec![], vec![with_start()], None));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        let scope = ctrl.state().catalog_scope();
        ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
        ctrl.handle_event(catalog(scope, effort("high")));
        ctrl.handle_intent(AgentIntent::DraftChanged("Start".into()));
        let drafts = archive(&ctrl.handle_intent(AgentIntent::Enter));
        let key = drafts.key().unwrap();
        no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None)));
        assert_eq!(ctrl.state().active_instance(), Some("opencode"));
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep this edit".into()));
        let ready = ctrl.handle_event(saved_event(&drafts, saved_to_disk));
        if saved_to_disk {
            assert!(has_command(&ready, |cmd| matches!(cmd,
                AgentCommand::Send { draft_key: Some(k), project: Some(p), text, model: None, effort: None, mode: None, .. }
                if k == key && **p == with_start() && text == "Start"
            )));
            let refused = ctrl.handle_event(AgentEvent::Error {
                code: "project-error".into(),
                message: "Check the new choices and try again.".into(),
                request: Some(key.into()),
            });
            assert!(has_command(&refused, |cmd| matches!(cmd,
                AgentCommand::ResolveDraft { key: k } if k == key
            )));
            no_replay(&ctrl.handle_event(AgentEvent::DraftResolved {
                key: key.into(),
                thread: None,
            }));
        } else {
            no_replay(&ready);
        }
        assert!(ctrl.state().error().is_some());
        assert_eq!(ctrl.current_draft(), "Keep this edit");
        assert_eq!(ctrl.state().active_instance(), Some("other"));
        assert_eq!(ctrl.state().shown_model().as_deref(), Some("beta/pro"));
        no_replay(&ctrl.handle_event(saved_event(&drafts, true)));
        let retry = ctrl.handle_intent(AgentIntent::Enter);
        no_replay(&retry);
        assert!(has_command(&retry, |cmd| matches!(cmd,
            AgentCommand::FetchModes { instance: Some(id), .. } if id == "other"
        )));
    }
}

#[test]
fn replacing_a_project_folder_at_the_same_path_blocks_old_quotes_and_rechecks_a_retargeted_draft() {
    let mut ctrl = restored();
    let project = |identity: &str| {
        let mut row = with_start();
        row.folder_identities.insert(
            row.primary.clone(),
            crowbar_protocol::lever::DirectoryIdentity(identity.to_owned()),
        );
        row
    };
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project("1:2")], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("At this location".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope.clone(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_event(catalog(scope.clone(), effort("high")));
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![project("1:3")], None)));
    let stale = QuoteTarget::NewInProject(Box::new(project("1:2")));
    assert!(ctrl.handle_intent(quote_for(stale)).is_empty());
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(!ctrl.state().sending());
    assert!(
        ctrl.state()
            .error()
            .is_some_and(|message| message.contains("folder changed"))
    );
    let retargeted = retarget(&mut ctrl, Some("one"));
    no_replay(&retargeted);
    assert_ne!(ctrl.state().catalog_scope(), scope);
    assert!(has_command(&retargeted, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { .. }
    )));
    assert_eq!(ctrl.current_draft(), "At this location");
    assert_eq!(ctrl.total_staged_quotes(), 0);
}

#[test]
fn launcher_prompts_never_reuse_the_open_drafts_destination_text_quotes_or_shares() {
    for send in [false, true] {
        let mut ctrl = restored();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_intent(AgentIntent::DraftChanged("Old draft".into()));
        let original = active(&ctrl);
        ctrl.handle_intent(quote(original.clone(), "Comment"));
        act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
        let text = "Explain this app";
        let effects = act(
            &mut ctrl,
            ThreadAction::LauncherPrompt {
                text: text.into(),
                send,
            },
        );
        assert_ne!(active(&ctrl), original);
        assert_eq!(ctrl.draft_for(&original), Some("Old draft"));
        assert_eq!(ctrl.staged_quotes_for_key(&original), 1);
        assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
        assert!(!ctrl.has_staged_quotes());
        assert!(ctrl.state().draft_project().is_none());
        assert_eq!(ctrl.current_draft(), text);
        no_replay(&effects);
        let drafts = archive(&effects);
        assert_eq!(drafts.pending.is_some(), send);
        let next = ctrl.handle_event(saved_event(&drafts, true));
        if send {
            assert!(has_command(&next, |cmd| matches!(cmd,
                AgentCommand::Send {
                    thread: None, project: None, text: message, images, documents, shares, delegate: None, ..
                } if message == text && images.is_empty() && documents.is_empty() && shares.is_empty()
            )));
        } else {
            no_replay(&next);
            assert_eq!(ctrl.current_draft(), text);
        }
    }
}

#[test]
fn launcher_prompts_are_not_sent_when_the_drawer_is_closed() {
    let mut ctrl = AgentController::new(true);
    ctrl.handle_event(connected(true));
    let effects = act(
        &mut ctrl,
        ThreadAction::LauncherPrompt {
            text: "Why is my fan loud?".into(),
            send: true,
        },
    );
    no_replay(&effects);
    assert_eq!(ctrl.current_draft(), "Why is my fan loud?");
    assert!(!ctrl.state().sending());
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
}

#[test]
fn launcher_prompts_keep_the_question_unsent_until_the_agent_is_ready() {
    for online in [false, true] {
        let mut ctrl = AgentController::new(true);
        if online {
            ctrl.handle_event(connected(false));
        }
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        let effects = act(
            &mut ctrl,
            ThreadAction::LauncherPrompt {
                text: "Why is my fan loud?".into(),
                send: true,
            },
        );
        no_replay(&effects);
        assert_eq!(ctrl.current_draft(), "Why is my fan loud?");
        assert_eq!(ctrl.state().needs_first_run_card(), online);
        assert!(!ctrl.state().sending());
        no_replay(&ctrl.handle_event(connected(true)));
    }
}

#[test]
fn launcher_prompts_send_plain_text_with_the_default_choices_and_never_dispatch_a_drawer_command() {
    for query in ["Why is my fan loud?", "/stop"] {
        let mut ctrl = AgentController::new(true);
        let mut settings = status(true, true);
        settings.last_pick.model = Some("acme/small".into());
        ctrl.handle_event(AgentEvent::Connected {
            status: settings,
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        let effects = act(
            &mut ctrl,
            ThreadAction::LauncherPrompt {
                text: query.into(),
                send: true,
            },
        );
        assert!(has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send {
            thread: None, project: None, text, model, shares, ..
        } if text == query && model.as_deref() == Some("acme/small") && shares.is_empty())));
        let next = act(
            &mut ctrl,
            ThreadAction::LauncherPrompt {
                text: "Late".into(),
                send: true,
            },
        );
        no_replay(&next);
        assert_eq!(ctrl.current_draft(), query);
    }
}

#[test]
fn leaving_the_list_after_a_draft_receipt_resumes_the_saved_thread_without_replaying() {
    let mut ctrl = restored();
    let drafts = start(&mut ctrl, false);
    ctrl.handle_event(saved_event(&drafts, true));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_intent(AgentIntent::DraftChanged("Original\nKeep writing".into()));
    ctrl.handle_event(connected(true));
    ctrl.handle_event(requests::threads(&[]));
    act(&mut ctrl, ThreadAction::List);
    let settled = ctrl.handle_event(AgentEvent::DraftResolved {
        key: drafts.key().unwrap().into(),
        thread: Some("t-1".into()),
    });
    no_replay(&settled);
    assert!(ctrl.render_snapshot().back_from_list);
    let back = act(&mut ctrl, ThreadAction::BackFromList);
    no_replay(&back);
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    assert_eq!(ctrl.current_draft(), "Keep writing");
    assert!(!ctrl.render_snapshot().back_from_list);
}

#[test]
fn a_draft_saved_with_a_thread_quote_and_an_app_quote_loads_both_and_takes_another() {
    let saved: DraftArchive = serde_json::from_value(serde_json::json!({
        "active": "draft:1",
        "listed": false,
        "drafts": [{
            "project": { "id": "one", "name": "Books", "primary": "/work/Books" },
            "id": "draft:1",
            "text": "",
            "fallback_title": "Why"
        }],
        "followups": {},
        "quotes": { "draft:1": [
            {
                "id": 1,
                "preview": "fn main() {}",
                "markdown": "```rust\nfn main() {}\n```",
                "is_code": true,
                "code_language": "rust",
                "comment": "Why",
                "source": null,
                "images": []
            },
            {
                "id": 2,
                "preview": "Excerpt",
                "markdown": "Excerpt",
                "is_code": false,
                "code_language": null,
                "comment": "From Notes",
                "source": {
                    "app_id": "editor",
                    "title": "Report",
                    "file_path": "/work/Notes.md",
                    "line_start": 7,
                    "from_clipboard": false
                },
                "images": [{
                    "id": 1,
                    "mime_type": "image/png",
                    "width": 4,
                    "height": 4,
                    "label": "source.png",
                    "data_base64": "iVBORw0KGgo=",
                    "source_path": null
                }]
            }
        ]},
        "images": {},
        "documents": {},
        "pending": null,
        "last_draft": 1,
        "last_quote": 2,
        "last_image": 1,
        "last_document": 0
    }))
    .unwrap();
    assert!(saved.valid());
    let mut ctrl = AgentController::restore(saved, 12);
    ctrl.handle_event(connected(true));
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    act(&mut ctrl, ThreadAction::OpenDraft("draft:1".into()));
    let loaded = ctrl.render_snapshot().staged_quotes;
    assert_eq!(loaded.iter().map(|quote| quote.id).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(loaded[0].code_language.as_deref(), Some("rust"));
    assert_eq!(loaded[0].source, None);
    assert_eq!(
        loaded[1].source.as_ref().unwrap().file_path.as_deref(),
        Some("/work/Notes.md")
    );
    assert_eq!(loaded[1].images[0].label.as_deref(), Some("source.png"));

    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "Another line".into(),
        markdown: "Another line".into(),
        ..Default::default()
    })));
    let staged = ctrl.render_snapshot().staged_quotes;
    assert_eq!(staged[..2], loaded[..]);
    assert_eq!(staged.len(), 3);
    assert_eq!(staged[2].id, 3);
    assert_eq!(staged[2].preview, "Another line");
}

#[test]
fn removing_a_project_waits_for_lever_and_keeps_its_unsent_work() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this".into()));
    let remove = ThreadAction::RemoveProject("one".into());
    let command = AgentEffect::SendLeverCommand(AgentCommand::RemoveProject("one".into()));
    assert!(act(&mut ctrl, remove.clone()).contains(&command));
    assert!(ctrl.project().get("one").is_some());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("two", "/other/Books")], None));
    assert_eq!(ordered(&ctrl), ["two"]);
    assert!(!act(&mut ctrl, remove).contains(&command));
    assert_eq!(ctrl.current_draft(), "Keep this");
    assert!(ctrl.render_snapshot().send_blocker().is_some());
}

#[test]
fn manual_order_survives_a_folder_disappearing_and_returning() {
    let mut ctrl = restored();
    let destinations = || vec![saved("one", "/work/Books"), saved("two", "/other/Books")];
    act(
        &mut ctrl,
        ThreadAction::MoveProject {
            project: "two".into(),
            up: true,
        },
    );
    assert_eq!(ordered(&ctrl), ["two", "one"]);
    let mut visible = destinations();
    let hidden = visible.remove(1);
    ctrl.handle_event(AgentEvent::Projects(vec![hidden], visible, None));
    assert_eq!(ordered(&ctrl), ["one"]);
    ctrl.handle_event(AgentEvent::Projects(vec![], destinations(), None));
    assert_eq!(ordered(&ctrl), ["two", "one"]);
}
