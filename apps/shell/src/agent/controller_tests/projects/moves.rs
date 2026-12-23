use super::*;
use crate::agent::controller::DraftRecovery;
use crowbar_protocol::lever::{DirectoryIdentity, FolderRecovery, MoveToProject};

fn verified(id: &str, path: &str, identity: &str) -> ProjectSummary {
    let mut project = saved(id, path);
    project
        .folder_identities
        .insert(path.into(), DirectoryIdentity(identity.into()));
    project
}

fn destinations() -> Vec<ProjectSummary> {
    vec![
        verified("one", "/home/person/Code", "1:1"),
        verified("two", "/other/Books", "1:2"),
    ]
}

fn conversation() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    let mut thread = ctrl.state().threads()[0].clone();
    thread.project = Some("one".into());
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![thread],
        finished: false,
    });
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        destinations(),
        Some("/home/person".into()),
    ));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this private".into()));
    ctrl
}

fn compare(ctrl: &mut AgentController, destination: Option<&str>, excerpt: Option<&str>) {
    let opened = act(ctrl, ThreadAction::AskMove(excerpt.map(Into::into)));
    assert!(opened.contains(&AgentEffect::ProjectFormOpened));
    assert!(ctrl.project().picking_destination());
    assert!(!has_command(&opened, |_| true));
    let review = act(ctrl, ThreadAction::SetDestination(destination.map(str::to_owned)));
    assert!(matches!(ctrl.project().panel, ProjectPanel::ReviewMove { .. }));
    assert!(!has_command(&review, |_| true));
    assert_eq!(ctrl.current_draft(), "Keep this private");
}

fn move_command(effects: &[AgentEffect]) -> &MoveToProject {
    effects
        .iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::MoveToProject(request)) => Some(request.as_ref()),
            _ => None,
        })
        .expect("a reviewed move")
}

#[test]
fn moving_keeps_the_thread_and_draft_and_undo_restores_the_exact_subfolder() {
    for destination in [Some("two"), None] {
        let mut ctrl = conversation();
        compare(&mut ctrl, destination, Some("Only this"));
        let sent = act(&mut ctrl, ThreadAction::MoveConversation);
        let request = move_command(&sent);
        assert_eq!(request.thread, "t-1");
        assert_eq!(request.turns, 1);
        assert_eq!(request.from.project.as_deref(), Some("one"));
        assert_eq!(request.from.cwd, "/home/person/Code/site");
        assert_eq!(request.to.project.as_deref(), destination);
        assert_eq!(
            request.to.cwd,
            if destination.is_some() {
                "/other/Books"
            } else {
                "/home/person"
            }
        );
        assert!(ctrl.project().saving);
        assert!(!has_command(&act(&mut ctrl, ThreadAction::MoveConversation), |_| true));
        assert_eq!(ctrl.state().thread(), Some("t-1"));
        ctrl.handle_event(AgentEvent::ProjectSaved(request.to.project.clone()));
        assert!(matches!(ctrl.project().panel, ProjectPanel::Moved(_)));
        let undo = act(&mut ctrl, ThreadAction::UndoMove);
        assert_eq!(move_command(&undo).from, request.to);
        assert_eq!(move_command(&undo).to, request.from);
        ctrl.handle_event(AgentEvent::ProjectSaved(request.from.project.clone()));
        assert!(!ctrl.project_form_open());
        assert_eq!(ctrl.current_draft(), "Keep this private");
        assert!(!has_command(&undo, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    }
}

#[test]
fn fresh_stages_only_the_explicit_excerpt_in_an_independent_unsent_draft() {
    for destination in [Some("two"), None] {
        let mut ctrl = conversation();
        ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
            preview: "Source quote".into(),
            markdown: "Source quote".into(),
            is_code: false,
            code_language: None,
            comment: String::new(),
            ..Default::default()
        })));
        compare(&mut ctrl, destination, None);
        assert!(!has_command(&act(&mut ctrl, ThreadAction::StartFresh), |_| true));
        assert_eq!(ctrl.state().thread(), Some("t-1"));
        act(&mut ctrl, ThreadAction::SetMoveExcerpt("Only this".into()));
        let opened = act(&mut ctrl, ThreadAction::StartFresh);
        no_start(&opened);
        assert!(!has_command(&opened, |cmd| matches!(
            cmd,
            AgentCommand::MoveToProject(_)
        )));
        assert_eq!(ctrl.state().thread(), None);
        assert!(!ctrl.project_form_open());
        assert_eq!(ctrl.draft_for("t-1"), Some("Keep this private"));
        assert_eq!(ctrl.staged_quotes_for_key("t-1"), 1);
        assert_eq!(ctrl.current_draft(), "");
        let snapshot = ctrl.render_snapshot();
        assert_eq!(snapshot.staged_quotes.len(), 1);
        assert_eq!(snapshot.staged_quotes[0].markdown, "Only this");
        assert!(snapshot.staged_quotes[0].source.is_none());
        assert_eq!(ctrl.state().draft_project().map(|p| p.id.as_str()), destination);
        let scope = ctrl.state().catalog_scope();
        ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            has_command(
                &sent,
                |cmd| matches!(cmd,AgentCommand::Send{thread:None,text,project,..}
                    if text.contains("Only this") && !text.contains("private") && !text.contains("Source quote") && project.as_ref().map(|p|p.id.as_str()) == destination
                )
            ),
            "{sent:?}"
        );
    }
}

#[test]
fn stale_reviews_and_interrupted_moves_never_start_another_thread_or_replay() {
    let mut ctrl = conversation();
    compare(&mut ctrl, Some("two"), Some("Chosen"));
    let mut projects = destinations();
    projects[1] = verified("two", "/other/Books", "1:3");
    ctrl.handle_event(AgentEvent::Projects(vec![], projects, None));
    for action in [ThreadAction::StartFresh, ThreadAction::MoveConversation] {
        assert!(!has_command(&act(&mut ctrl, action), |_| true));
        assert!(ctrl.project().error.is_some());
    }
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    compare(&mut ctrl, Some("two"), None);
    move_command(&act(&mut ctrl, ThreadAction::MoveConversation));
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(!ctrl.project().saving);
    assert!(!has_command(
        &ctrl.handle_event(AgentEvent::ProjectSaved(Some("two".into()))),
        |_| true
    ));
    assert!(!matches!(ctrl.project().panel, ProjectPanel::Moved(_)));
    assert_eq!(ctrl.draft_for("t-1"), Some("Keep this private"));
}

fn become_side(ctrl: &mut AgentController) {
    let mut thread = ctrl.state().threads()[0].clone();
    thread.side = Some(Box::new(crowbar_protocol::lever::SideOrigin {
        thread: "t-2".into(),
        turn: 1,
        independent: false,
        context: crowbar_protocol::lever::SideContext::Handoff,
        read_only: false,
    }));
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![thread],
        finished: false,
    });
}

#[test]
fn a_side_offers_no_move_and_a_review_opened_before_it_never_sends_one() {
    let mut ctrl = conversation();
    compare(&mut ctrl, Some("two"), None);
    become_side(&mut ctrl);
    assert!(!has_command(&act(&mut ctrl, ThreadAction::MoveConversation), |_| true));
    assert_eq!(
        ctrl.project().error.as_deref(),
        Some("The thread or folder changed. Review the destination again.")
    );
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    let opened = act(&mut ctrl, ThreadAction::AskMove(None));
    assert!(!opened.contains(&AgentEffect::ProjectFormOpened));
    assert!(!ctrl.project().picking_destination());
}

#[test]
fn a_lost_move_reply_drops_one_time_shares_before_the_next_send() {
    use crate::agent::controller::ClipboardShareMode;
    let mut ctrl = conversation();
    act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
    compare(&mut ctrl, Some("two"), None);
    move_command(&act(&mut ctrl, ThreadAction::MoveConversation));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Once);
    ctrl.handle_event(AgentEvent::Disconnected);
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    assert!(
        ctrl.project()
            .error
            .as_deref()
            .is_some_and(|text| text.contains("destination"))
    );
    assert_eq!(ctrl.draft_for("t-1"), Some("Keep this private"));
}

#[test]
fn a_failed_project_send_points_to_folder_recovery_without_resending_or_losing_the_draft() {
    for registered in [true, false] {
        let mut ctrl = conversation();
        if !registered {
            let mut projects = destinations();
            projects[0].folder_identities.clear();
            ctrl.handle_event(AgentEvent::Projects(vec![], projects, None));
        }
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { thread: Some(id), .. } if id == "t-1")
        ));
        let effects = ctrl.handle_event(AgentEvent::Error {
            code: "project-error".into(),
            message: "The working folder changed.".into(),
            request: None,
        });
        let error = ctrl.state().error().unwrap();
        assert!(error.starts_with("The working folder changed."));
        assert_eq!(error.contains("Ctrl+Shift+P"), registered, "{error}");
        assert_eq!(error.contains("Recover folder"), registered, "{error}");
        assert_eq!(ctrl.current_draft(), "Keep this private");
        assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    }
}

#[test]
fn a_draft_rechecks_the_recovered_folder_only_when_the_person_sends_again() {
    let mut ctrl = project_controller();
    ctrl.handle_event(AgentEvent::Projects(vec![], destinations(), None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this text".into()));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    let scope = ctrl.state().catalog_scope();
    no_start(&ctrl.handle_event(catalog(
        scope.clone(),
        AgentEvent::Error {
            code: "project-error".into(),
            message: "The folder is offline.".into(),
            request: None,
        },
    )));
    let DraftRecovery::Folder(request) = ctrl.render_snapshot().draft_recovery.unwrap() else {
        panic!("expected a folder check");
    };
    let action = ThreadAction::RecoverDraft(DraftRecovery::Folder(request.clone()));
    let mut other = destinations();
    other.push(verified("shared", "/home/person/Code", "1:1"));
    ctrl.handle_event(AgentEvent::Projects(vec![], other, None));
    let stale = act(&mut ctrl, action.clone());
    assert!(!ctrl.project_form_open());
    assert!(!has_command(&stale, |_| true));
    ctrl.handle_event(AgentEvent::Projects(vec![], destinations(), None));
    act(&mut ctrl, action.clone());
    let mut changed = destinations();
    changed[0].primary = "/other/Folder".into();
    changed[0].folders.push("/home/person/Code".into());
    ctrl.handle_event(AgentEvent::Projects(vec![], changed, None));
    assert!(!has_command(&act(&mut ctrl, ThreadAction::ConfirmRecovery), |_| true));
    assert!(!ctrl.project().saving);
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    let choose = ctrl.render_snapshot().draft_recovery.unwrap();
    assert_eq!(choose, DraftRecovery::ChooseDestination("one".into()));
    ctrl.handle_event(AgentEvent::Projects(vec![], destinations(), None));
    assert!(!has_command(
        &act(&mut ctrl, ThreadAction::RecoverDraft(choose)),
        |_| true
    ));
    assert!(!ctrl.project_form_open());
    assert!(!has_command(&act(&mut ctrl, action), |_| true));
    let retry = act(&mut ctrl, ThreadAction::ConfirmRecovery);
    assert!(has_command(
        &retry,
        |cmd| matches!(cmd, AgentCommand::RecoverProjectFolder(r) if *r == request)
    ));
    no_start(&retry);
    let done = ctrl.handle_event(AgentEvent::ProjectSaved(Some("one".into())));
    assert!(!has_command(&done, |_| true));
    assert!(done.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(!ctrl.project_form_open());
    assert!(ctrl.state().error().is_none());
    assert!(ctrl.state().modes_error().is_none());
    assert_eq!(ctrl.current_draft(), "Keep this text");
    assert_eq!(ctrl.state().cwd(), Some("/home/person/Code"));
    let fresh = ctrl.state().catalog_scope();
    assert_ne!(scope, fresh);
    let check = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&check);
    assert!(has_command(
        &check,
        |cmd| matches!(cmd, AgentCommand::FetchModes { scope, .. } if *scope == fresh)
    ));
}

#[test]
fn retry_uses_the_saved_identity_and_changing_requires_review_of_the_browsed_folder() {
    let mut ctrl = conversation();
    act(&mut ctrl, ThreadAction::InspectProject("one".into()));
    act(&mut ctrl, ThreadAction::RecoverFolder("/home/person/Code".into()));
    let retry = act(&mut ctrl, ThreadAction::ConfirmRecovery);
    assert!(has_command(
        &retry,
        |cmd| matches!(cmd,AgentCommand::RecoverProjectFolder(r)
        if r.path == "/home/person/Code" && r.action == FolderRecovery::TryAgain && r.identity.0 == "1:1")
    ));
    ctrl.handle_event(AgentEvent::Error {
        code: "project-error".into(),
        message: "Missing".into(),
        request: None,
    });
    assert!(!ctrl.project().saving);
    let browse = act(&mut ctrl, ThreadAction::BrowseRecovery { locate: false });
    assert!(has_command(&browse, |cmd| matches!(cmd, AgentCommand::ListDirs { .. })));
    let AgentEvent::Dirs(mut dir) = listing("/work/New", None) else {
        unreachable!()
    };
    dir.identity = Some(DirectoryIdentity("1:9".into()));
    ctrl.handle_event(AgentEvent::Dirs(dir));
    let review = act(&mut ctrl, ThreadAction::UseProjectFolder("/work/New".into()));
    assert!(!has_command(&review, |_| true));
    assert!(!ctrl.project().browse_open);
    let change = act(&mut ctrl, ThreadAction::ConfirmRecovery);
    assert!(has_command(
        &change,
        |cmd| matches!(cmd,AgentCommand::RecoverProjectFolder(r)
        if matches!(&r.action,FolderRecovery::Change{path,identity} if path=="/work/New" && identity.0=="1:9"))
    ));
    assert_eq!(ctrl.current_draft(), "Keep this private");
}

#[test]
fn the_same_path_with_a_different_identity_needs_a_new_draft_choice() {
    let mut ctrl = conversation();
    compare(&mut ctrl, Some("two"), Some("A chosen passage"));
    act(&mut ctrl, ThreadAction::StartFresh);
    ctrl.handle_intent(AgentIntent::DraftChanged("A new question".into()));
    let mut projects = destinations();
    projects[1] = verified("two", "/other/Books", "1:3");
    ctrl.handle_event(AgentEvent::Projects(vec![], projects, None));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_some_and(|e| e.contains("changed")));
    assert_eq!(ctrl.current_draft(), "A new question");
    assert!(ctrl.has_staged_quotes());
    retarget(&mut ctrl, Some("two"));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
    assert!(has_command(
        &ctrl.handle_intent(AgentIntent::Enter),
        |cmd| matches!(cmd,
            AgentCommand::Send{project:Some(p),thread:None,text,..} if p.folder_identities[&p.primary].0=="1:3" && text.contains("A chosen passage") && text.contains("A new question")
        )
    ));
}

#[test]
fn relocation_at_the_same_path_invalidates_the_old_offer_and_one_time_clipboard_grant() {
    use crate::agent::controller::ClipboardShareMode;
    let mut ctrl = conversation();
    let old = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(old.clone(), AgentEvent::Offer(sample_offer())));
    act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Once);
    let event = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "event":"thread-updated","thread":"t-1","cwd":"/home/person/Code/site"
    }))
    .unwrap();
    let effects = ctrl.handle_event(event);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e,AgentEffect::RevokeShare{thread,..} if thread=="t-1"))
    );
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    assert_ne!(ctrl.state().catalog_scope(), old);
    ctrl.handle_event(catalog(old, AgentEvent::Offer(sample_offer())));
    assert!(!ctrl.state().offer_known());
    assert_eq!(ctrl.current_draft(), "Keep this private");
}

#[test]
fn a_background_move_or_replacement_clears_unsent_shares_when_only_the_lists_arrive() {
    use crate::agent::controller::ClipboardShareMode;
    for (replacement, delta) in [(false, false), (false, true), (true, false)] {
        let mut ctrl = conversation();
        let mut projects = destinations();
        let path = "/home/person/Code/site";
        projects[0].folders.push(path.into());
        projects[0]
            .folder_identities
            .insert(path.into(), DirectoryIdentity("1:5".into()));
        ctrl.handle_event(AgentEvent::Projects(vec![], projects.clone(), None));
        act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
        assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Once);
        ctrl.handle_event(AgentEvent::Projects(vec![], projects.clone(), None));
        assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Once);
        let event = if replacement {
            projects[0]
                .folder_identities
                .insert(path.into(), DirectoryIdentity("1:6".into()));
            AgentEvent::Projects(vec![], projects, None)
        } else {
            let mut thread = ctrl.state().threads()[0].clone();
            thread.project = Some("two".into());
            thread.cwd = "/other/Books".into();
            if delta {
                AgentEvent::ThreadChanges {
                    threads: vec![thread],
                    removed: vec![],
                    finished: false,
                }
            } else {
                AgentEvent::Threads {
                    threads: vec![thread],
                    finished: false,
                }
            }
        };
        ctrl.handle_event(event);
        assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
        assert_eq!(ctrl.current_draft(), "Keep this private");
    }
}

#[test]
fn a_link_keeps_every_possible_folder_in_the_review_until_it_changes() {
    use crate::agent::controller::ClipboardShareMode;
    use crowbar_protocol::lever::WorkingFolderIdentity;
    let mut ctrl = conversation();
    let mut row = ctrl.state().threads()[0].clone();
    row.cwd = "/home/person/Current".into();
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![row],
        finished: false,
    });
    let mut projects = destinations();
    projects[0].folders.push("/work/Images".into());
    projects[0]
        .folder_identities
        .insert("/work/Images".into(), DirectoryIdentity("1:5".into()));
    ctrl.handle_event(AgentEvent::Projects(vec![], projects.clone(), None));
    act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
    compare(&mut ctrl, Some("two"), None);
    let ProjectPanel::ReviewMove { request, .. } = &ctrl.project().panel else {
        unreachable!()
    };
    assert_eq!(
        request.from.folder_identity,
        Some(WorkingFolderIdentity::Alias(projects[0].folder_identities.clone()))
    );
    projects[0]
        .folder_identities
        .insert("/work/Images".into(), DirectoryIdentity("1:6".into()));
    ctrl.handle_event(AgentEvent::Projects(vec![], projects, None));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
    assert!(!has_command(&act(&mut ctrl, ThreadAction::MoveConversation), |_| true));
    assert!(ctrl.project().error.is_some());
}

#[test]
fn a_working_thread_can_start_a_fresh_draft_without_a_move_or_a_stop() {
    let mut ctrl = conversation();
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(ctrl.state().can_stop());
    let opened = act(&mut ctrl, ThreadAction::AskMove(Some("Chosen".into())));
    assert!(opened.contains(&AgentEffect::ProjectFormOpened));
    act(&mut ctrl, ThreadAction::SetDestination(Some("two".into())));
    assert!(!has_command(&act(&mut ctrl, ThreadAction::MoveConversation), |_| true));
    assert!(ctrl.project().error.as_deref().unwrap().contains("current work"));
    let fresh = act(&mut ctrl, ThreadAction::StartFresh);
    no_start(&fresh);
    assert!(!has_command(&fresh, |cmd| matches!(
        cmd,
        AgentCommand::Stop { .. } | AgentCommand::MoveToProject(_)
    )));
    assert_eq!(ctrl.state().thread(), None);
    assert_eq!(ctrl.state().draft_project().unwrap().id, "two");
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].markdown, "Chosen");
}

#[test]
fn a_working_thread_stays_put_and_stop_remains_available_during_review() {
    let mut ctrl = conversation();
    compare(&mut ctrl, Some("two"), Some("Chosen"));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(ctrl.state().can_stop());
    assert!(!has_command(&act(&mut ctrl, ThreadAction::MoveConversation), |_| true));
    assert!(ctrl.project().error.is_some());
    assert!(has_command(
        &ctrl.handle_intent(AgentIntent::StopTurn),
        |cmd| matches!(cmd,AgentCommand::Stop{thread,..} if thread=="t-1")
    ));
}

#[test]
fn a_hidden_project_can_be_the_source_of_a_move_but_not_a_new_destination() {
    let mut ctrl = conversation();
    let mut visible = destinations();
    let hidden = visible.remove(0);
    ctrl.handle_event(AgentEvent::Projects(vec![hidden.clone()], visible, None));
    compare(&mut ctrl, Some("two"), None);
    let sent = act(&mut ctrl, ThreadAction::MoveConversation);
    let request = move_command(&sent);
    assert_eq!(request.from.project.as_deref(), Some("one"));
    assert_eq!(request.from.folder_identity, hidden.folder_identity(&request.from.cwd));
    assert_eq!(request.to.project.as_deref(), Some("two"));
    let mut ctrl = conversation();
    compare(&mut ctrl, Some("two"), None);
    let mut visible = destinations();
    let hidden = visible.remove(1);
    ctrl.handle_event(AgentEvent::Projects(vec![hidden], visible, None));
    assert!(!has_command(&act(&mut ctrl, ThreadAction::MoveConversation), |_| true));
}

#[test]
fn recovery_includes_hidden_owners_of_a_shared_folder() {
    let mut ctrl = conversation();
    let mut visible = destinations();
    let hidden = visible.remove(0);
    visible[0].folders.push(hidden.primary.clone());
    visible[0].folder_identities.extend(hidden.folder_identities.clone());
    ctrl.handle_event(AgentEvent::Projects(vec![hidden.clone()], visible, None));
    act(&mut ctrl, ThreadAction::InspectProject("two".into()));
    act(&mut ctrl, ThreadAction::RecoverFolder(hidden.primary.clone()));
    let review = act(&mut ctrl, ThreadAction::ConfirmRecovery);
    assert!(has_command(
        &review,
        |cmd| matches!(cmd,AgentCommand::RecoverProjectFolder(r)
        if r.project=="two" && r.shared==["one"] && r.path==hidden.primary)
    ));
}

#[test]
fn hiding_a_project_preserves_a_staged_share_until_the_folder_changes() {
    use crate::agent::controller::ClipboardShareMode;
    let mut ctrl = conversation();
    act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
    let mut visible = destinations();
    let hidden = visible.remove(0);
    ctrl.handle_event(AgentEvent::Projects(vec![hidden], visible.clone(), None));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Once);
    ctrl.handle_event(AgentEvent::Projects(
        vec![verified("one", "/home/person/Code", "1:9")],
        visible,
        None,
    ));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);
}

#[test]
fn a_drives_new_device_number_leaves_drafts_reviews_and_grants_alone_but_a_replacement_does_not() {
    use crate::agent::controller::ClipboardShareMode;
    for (current, same) in [
        ("fs-00000000000000a1:257:1797534084000000001", true),
        ("fs-00000000000000a1:257:1797534084000000002", false),
    ] {
        let listed = |identity: &str| {
            let mut projects = destinations();
            projects[0] = verified("one", "/home/person/Code", identity);
            projects[1] = verified("two", "/other/Books", identity);
            AgentEvent::Projects(vec![], projects, None)
        };
        let mut ctrl = conversation();
        ctrl.handle_event(listed("41:257:1797534084000000001"));
        act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
        compare(&mut ctrl, Some("two"), None);
        ctrl.handle_event(listed(current));
        assert_eq!(
            ctrl.current_clipboard_share() == ClipboardShareMode::Once,
            same,
            "{current}"
        );
        let moved = act(&mut ctrl, ThreadAction::MoveConversation);
        assert_eq!(
            has_command(&moved, |cmd| matches!(cmd, AgentCommand::MoveToProject(_))),
            same,
            "{current}"
        );

        let mut ctrl = conversation();
        ctrl.handle_event(listed("41:257:1797534084000000001"));
        compare(&mut ctrl, Some("two"), Some("A chosen passage"));
        act(&mut ctrl, ThreadAction::StartFresh);
        ctrl.handle_intent(AgentIntent::DraftChanged("A new question".into()));
        let scope = ctrl.state().catalog_scope();
        ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
        ctrl.handle_event(listed(current));
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert_eq!(
            has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send { .. })),
            same,
            "{current}"
        );
    }
}
