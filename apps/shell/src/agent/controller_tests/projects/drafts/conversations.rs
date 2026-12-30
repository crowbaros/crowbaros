mod routing;

use super::*;

fn names() -> AgentEvent {
    AgentEvent::Projects(
        vec![],
        vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
        None,
    )
}

fn rows(bound: bool) -> AgentEvent {
    let mut ordinary = listed_thread("newer", "Latest", "/work/Books");
    ordinary.project = Some("one".into());
    let mut main = listed_thread("main", "Index", "/work/Books");
    main.project = Some("one".into());
    main.conversation = bound;
    AgentEvent::Threads {
        threads: vec![ordinary, listed_thread("loose", "No project", "/home/person"), main],
        finished: false,
    }
}

fn conversation() -> ThreadAction {
    ThreadAction::ProjectConversation("one".into())
}

fn opened() -> AgentEvent {
    crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"main","title":"Index","cwd":"/work/Books","mode":"ask-first",
        "turns":[{"turn":1,"message":"Check the index","state":"done","answer":"Ready."}]
    }))
    .unwrap()
}

fn moved() -> AgentEvent {
    let mut main = listed_thread("main", "Index", "/other/Books");
    main.project = Some("two".into());
    AgentEvent::ThreadChanges {
        threads: vec![main],
        removed: Vec::new(),
        finished: false,
    }
}

#[test]
fn the_project_name_keeps_its_own_draft_across_summon_restart_and_fresh_threads() {
    let mut ctrl = restored();
    ctrl.handle_event(rows(false));
    no_replay(&act(&mut ctrl, conversation()));
    let first = active(&ctrl);
    assert!(ctrl.state().thread().is_none());
    assert_eq!(ctrl.state().cwd(), Some("/work/Books"));
    assert!(ctrl.render_snapshot().conversation_draft);
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    assert!(matches!(
        ctrl.default_global_quote_target().0,
        QuoteTarget::Conversation { thread: None, .. }
    ));
    no_replay(&act(&mut ctrl, ThreadAction::NewInProject("one".into())));
    assert!(!ctrl.render_snapshot().conversation_draft);
    assert_ne!(first, active(&ctrl));
    ctrl.handle_intent(AgentIntent::DraftChanged("Separate draft".into()));
    let separate = active(&ctrl);
    no_replay(&act(&mut ctrl, conversation()));
    assert_eq!(active(&ctrl), first);
    let stored = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Keep these notes".into())));
    assert!(stored.drafts.iter().any(|d| d.id == first && d.conversation));
    assert!(stored.drafts.iter().any(|d| d.id == separate && !d.conversation));
    let mut ctrl = AgentController::restore(stored, 88);
    no_replay(&ctrl.handle_event(connected(true)));
    no_replay(&ctrl.handle_event(names()));
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    assert_eq!(active(&ctrl), first);
    assert_eq!(ctrl.current_draft(), "Keep these notes");
    no_replay(&act(&mut ctrl, ThreadAction::OpenDraft(separate)));
    assert_eq!(ctrl.current_draft(), "Separate draft");
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerClosed));
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    assert_eq!(ctrl.current_draft(), "Separate draft");
    no_replay(&act(&mut ctrl, conversation()));
    assert_eq!(ctrl.current_draft(), "Keep these notes");
    no_replay(&ctrl.handle_event(rows(true)));
    assert_eq!(active(&ctrl), first);
    no_replay(&act(&mut ctrl, conversation()));
    assert_eq!(ctrl.state().thread(), Some("main"));
    assert_eq!(ctrl.draft_for(&first), Some("Keep these notes"));
    no_replay(&act(&mut ctrl, ThreadAction::Open("newer".into())));
    assert_eq!(ctrl.state().thread(), Some("newer"));
    no_replay(&act(&mut ctrl, ThreadAction::Open("loose".into())));
    assert_eq!(ctrl.state().thread(), Some("loose"));
}

#[test]
fn a_project_message_only_continues_after_a_folder_check_with_access_already_in_view() {
    for selected in [None, Some("read-only")] {
        let mut ctrl = restored();
        let opened = act(&mut ctrl, conversation());
        no_replay(&opened);
        assert!(!has_command(&opened, |c| matches!(c, AgentCommand::FetchModes { .. })));
        assert!(has_command(&opened, |c| matches!(c, AgentCommand::FetchInstances)));
        ctrl.handle_event(AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
            instances: vec![crate::agent::tests::harness_instance("fixture", "codex", "Fixture")],
            ..Default::default()
        }));
        if let Some(mode) = selected {
            ctrl.handle_intent(AgentIntent::Pick(Run::PickMode(mode.into())));
        }
        ctrl.handle_intent(AgentIntent::DraftChanged("Check the map".into()));
        assert_eq!(ctrl.state().shown_mode().as_deref(), selected);
        let check = ctrl.handle_intent(AgentIntent::Enter);
        no_replay(&check);
        assert!(has_command(&check, |c| matches!(c,
            AgentCommand::FetchModes { instance: Some(id), scope, .. }
                if id == "fixture" && scope.cwd.as_deref() == Some("/work/Books")
        )));
        let mut offer = sample_offer();
        offer.instance = Some("fixture".into());
        offer.access_source = Some(crowbar_protocol::lever::AccessSource::Project);
        offer.modes = vec![
            ModeInfo {
                id: "unrestricted".into(),
                name: "Full access".into(),
            },
            ModeInfo {
                id: "read-only".into(),
                name: "Read only".into(),
            },
        ];
        let checked = ctrl.handle_event(AgentEvent::Catalog {
            scope: ctrl.state().catalog_scope(),
            instance: offer.instance.clone(),
            reply: Box::new(AgentEvent::Offer(offer)),
        });
        let pending = if selected.is_some() {
            archive(&checked)
        } else {
            no_replay(&checked);
            assert!(
                !checked
                    .iter()
                    .any(|e| matches!(e, AgentEffect::SaveDrafts(saved) if saved.key().is_some()))
            );
            assert!(!ctrl.state().sending());
            assert_eq!(ctrl.state().shown_mode().as_deref(), Some("unrestricted"));
            assert_eq!(ctrl.current_draft(), "Check the map");
            assert_eq!(ctrl.render_snapshot().send_blocker(), None);
            ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("read-only".into())));
            archive(&ctrl.handle_intent(AgentIntent::Enter))
        };
        let sent = ctrl.handle_event(saved_event(&pending, true));
        assert!(has_command(&sent, |cmd| matches!(cmd,
            AgentCommand::Send { conversation: Some(project), mode: Some(mode), expected_mode: Some(shown), text, .. }
                if project == "one" && mode == "read-only" && shown == mode && text == "Check the map"
        )));
    }
}

#[test]
fn a_conversation_send_waits_for_storage_and_a_lost_reply_only_opens_the_recorded_thread() {
    let mut ctrl = restored();
    no_replay(&act(&mut ctrl, conversation()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the index".into()));
    let before = ctrl.handle_intent(AgentIntent::Enter);
    no_replay(&before);
    let failed = archive(&before);
    no_replay(&ctrl.handle_event(saved_event(&failed, false)));
    assert_eq!(ctrl.current_draft(), "Check the index");
    assert!(!ctrl.state().sending());
    let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    assert_ne!(pending.key(), failed.key());
    let sent = ctrl.handle_event(saved_event(&pending, true));
    assert!(has_command(&sent, |c| matches!(
        c, AgentCommand::Send { conversation: Some(id), project: Some(project), draft_key: Some(key), thread: None, text, .. }
        if id == "one" && project.id == *id && Some(key.as_str()) == pending.key() && text == "Check the index"
    )));
    let reply = AgentEvent::DraftResolved {
        key: pending.key().unwrap().into(),
        thread: Some("main".into()),
    };
    let effects = ctrl.handle_event(reply.clone());
    no_replay(&effects);
    assert!(has_command(
        &effects,
        |c| matches!(c, AgentCommand::SelectConversation {thread, project} if thread == "main" && project == "one")
    ));
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.state().thread(), Some("main"));
    assert!(ctrl.current_draft().is_empty());
    assert!(ctrl.unsent_drafts().is_empty());
    no_replay(&ctrl.handle_event(reply));
    no_replay(&ctrl.handle_event(rows(true)));
    no_replay(&ctrl.handle_event(opened()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Continue".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |c| matches!(c, AgentCommand::Send {
        thread: Some(thread), conversation: Some(project), expected_mode: Some(shown), workspace: Some(place), ..
    } if thread == "main" && project == "one" && shown == "ask-first"
        && matches!(&place.workspace, crowbar_protocol::lever::LaunchWorkspace::Root { folder: Some(folder) } if folder == "/work/Books"))));
}

#[test]
fn retrying_a_project_turn_checks_the_folder_shown_in_the_drawer() {
    let mut ctrl = restored();
    ctrl.handle_event(rows(true));
    no_replay(&act(&mut ctrl, conversation()));
    let failed = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"main","title":"Index","cwd":"/work/Books","mode":"ask-first",
        "turns":[{"turn":1,"message":"Check the index","state":"failed","error":"Unreachable",
            "failure":{"cause":"unreachable","harness":"Codex"},"retry":{}}]
    }))
    .unwrap();
    no_replay(&ctrl.handle_event(failed));
    let retry = act(&mut ctrl, ThreadAction::RetryTurn { turn: 1, repeat: false });
    assert!(has_command(&retry, |cmd| matches!(cmd,
        AgentCommand::Retry { conversation: Some(id), workspace: Some(place), .. }
        if id == "one" && matches!(&place.workspace,
            crowbar_protocol::lever::LaunchWorkspace::Root { folder: Some(folder) }
            if folder == "/work/Books")
    )));
}

#[test]
fn a_project_message_names_the_copy_visible_in_the_drawer() {
    let mut ctrl = restored();
    let mut main = listed_thread("main", "Index", "/copy");
    main.project = Some("one".into());
    main.conversation = true;
    main.copy = Some(Box::new(crowbar_protocol::lever::ThreadCopy {
        copy_id: "c-one".into(),
        copy_path: "/copy".into(),
        copy_recovery: None,
        copy_source: "/work/Books".into(),
        copy_branch: None,
        copy_removed: false,
    }));
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![main],
        finished: false,
    });
    no_replay(&act(&mut ctrl, conversation()));
    let opened = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"main","title":"Index","cwd":"/copy","mode":"ask-first",
        "copy_id":"c-one","copy_source":"/work/Books","copy_path":"/copy",
        "turns":[{"turn":1,"message":"Check the index","state":"done","answer":"Ready."}]
    }))
    .unwrap();
    no_replay(&ctrl.handle_event(opened));
    ctrl.handle_intent(AgentIntent::DraftChanged("Continue".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |c| matches!(c,
        AgentCommand::Send { conversation: Some(project), workspace: Some(place), .. }
        if project == "one" && matches!(&place.workspace,
            crowbar_protocol::lever::LaunchWorkspace::ExistingCopy { id: Some(id), path: Some(path) }
            if id == "c-one" && path == "/copy")
    )));
}

#[test]
fn asking_from_an_app_stages_in_the_project_conversation_and_never_sends_or_adopts_a_thread() {
    let mut ctrl = restored();
    ctrl.handle_event(rows(false));
    no_replay(&act(&mut ctrl, ThreadAction::NewInProject("two".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unpublished".into()));
    let target = |ctrl: &AgentController| {
        ctrl.quote_target_options()
            .into_iter()
            .find(|choice| choice.detail == "/work/Books" && choice.title == "Project conversation in Books")
            .unwrap()
            .target
    };
    let empty = target(&ctrl);
    no_replay(&ctrl.handle_intent(quote_for(empty.clone())));
    let draft = ctrl.sticky_quote_target().unwrap().to_owned();
    assert_eq!(ctrl.current_draft(), "Unpublished");
    no_replay(&act(&mut ctrl, conversation()));
    assert_eq!(active(&ctrl), draft);
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    assert_eq!(ctrl.staged_quotes_for_key("newer"), 0);
    no_replay(&ctrl.handle_event(rows(true)));
    assert!(ctrl.handle_intent(quote_for(empty)).is_empty());
    let bound = target(&ctrl);
    no_replay(&ctrl.handle_intent(quote_for(bound.clone())));
    no_replay(&ctrl.handle_event(rows(false)));
    assert!(ctrl.handle_intent(quote_for(bound)).is_empty());
    assert_eq!(ctrl.staged_quotes_for_key("main"), 1);
    assert_eq!(ctrl.staged_quotes_for_key("newer"), 0);
    assert_eq!(ctrl.staged_quotes_for_key(&draft), 1);
}

#[test]
fn the_guard_survives_the_list_a_visit_and_a_restart_but_a_direct_link_keeps_its_target() {
    let mut ctrl = restored();
    ctrl.handle_event(rows(true));
    let opened_project = act(&mut ctrl, conversation());
    let saved = archive(&opened_project);
    assert_eq!(
        saved.history.selected.as_ref().and_then(|row| row.conversation()),
        Some("one")
    );
    let mut ctrl = AgentController::restore(saved, 42);
    let AgentEvent::Resumed(resumed) = opened() else {
        unreachable!()
    };
    let mut connection = connected(true);
    if let AgentEvent::Connected { resumed: source, .. } = &mut connection {
        *source = Some(Box::new(resumed));
    }
    no_replay(&ctrl.handle_event(connection));
    no_replay(&ctrl.handle_event(names()));
    no_replay(&ctrl.handle_event(rows(true)));
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    assert_eq!(ctrl.state().thread(), Some("main"));
    assert!(
        matches!(ctrl.default_global_quote_target().0, QuoteTarget::Conversation { thread: Some(t), .. } if t == "main")
    );
    no_replay(&act(&mut ctrl, ThreadAction::List));
    let back = act(&mut ctrl, ThreadAction::BackFromList);
    assert!(has_command(
        &back,
        |c| matches!(c, AgentCommand::SelectConversation {thread, project}
        if thread == "main" && project == "one")
    ));
    no_replay(&ctrl.handle_event(opened()));
    no_replay(&act(&mut ctrl, ThreadAction::VisitActivity("loose".into())));
    let source = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"loose","cwd":"/home/person","turns":[]
    }))
    .unwrap();
    no_replay(&ctrl.handle_event(source));
    let back = act(&mut ctrl, ThreadAction::BackFromVisit);
    assert!(has_command(
        &back,
        |c| matches!(c, AgentCommand::SelectConversation {thread, project}
        if thread == "main" && project == "one")
    ));
    no_replay(&ctrl.handle_event(opened()));
    let direct = act(&mut ctrl, ThreadAction::Open("main".into()));
    assert!(
        archive(&direct)
            .history
            .selected
            .as_ref()
            .is_some_and(|row| row.conversation().is_none())
    );
    assert!(has_command(
        &direct,
        |c| matches!(c, AgentCommand::Select {thread: Some(id)} if id == "main")
    ));
    no_replay(&ctrl.handle_event(opened()));
    no_replay(&ctrl.handle_event(moved()));
    assert_eq!(ctrl.state().thread(), Some("main"));
}

#[test]
fn a_moved_conversation_leaves_the_list_in_view_and_does_not_take_a_followup_to_a_new_destination() {
    for event in [
        moved(),
        rows(false),
        AgentEvent::Error {
            code: crate::agent::types::ErrorCode::NoThread,
            request: Some("main".into()),
            message: "Open the project again.".into(),
        },
    ] {
        let mut ctrl = restored();
        ctrl.handle_event(rows(true));
        no_replay(&act(&mut ctrl, conversation()));
        no_replay(&ctrl.handle_event(opened()));
        ctrl.handle_intent(AgentIntent::DraftChanged("Unsent follow-up".into()));
        let left = ctrl.handle_event(event);
        no_replay(&left);
        let saved = archive(&left);
        assert!(saved.listed && saved.history.selected.is_none());
        assert!(has_command(&left, |c| matches!(
            c,
            AgentCommand::Select { thread: None }
        )));
        assert!(ctrl.state().list_view());
        assert_eq!(ctrl.state().thread(), None);
        assert!(ctrl.state().error().is_some_and(|e| e.contains("conversation changed")));
        assert!(ctrl.current_draft().is_empty());
        assert_eq!(ctrl.draft_for("main"), Some("Unsent follow-up"));
        no_replay(&ctrl.handle_event(opened()));
        assert_eq!(ctrl.state().thread(), None);
        no_replay(&ctrl.handle_event(moved()));
        no_replay(&act(&mut ctrl, conversation()));
        assert!(ctrl.render_snapshot().conversation_draft);
        assert!(ctrl.current_draft().is_empty());
        assert_eq!(ctrl.state().thread(), None);
        no_replay(&act(&mut ctrl, ThreadAction::Open("main".into())));
        assert_eq!(ctrl.state().thread(), Some("main"));
        assert_eq!(ctrl.current_draft(), "Unsent follow-up");
    }
}

#[test]
fn a_staged_project_selection_stays_guarded_when_its_thread_moves_before_review() {
    let mut ctrl = restored();
    ctrl.handle_event(rows(true));
    let choice = ctrl
        .quote_target_options()
        .into_iter()
        .find(|choice| matches!(&choice.target, QuoteTarget::Conversation { thread: Some(id), .. } if id == "main"))
        .unwrap();
    no_replay(&ctrl.handle_intent(quote_for(choice.target)));
    assert_eq!(ctrl.staged_conversation("main"), Some("one"));
    no_replay(&ctrl.handle_event(moved()));
    let effect = act(
        &mut ctrl,
        ThreadAction::OpenConversation {
            project: "one".into(),
            thread: "main".into(),
        },
    );
    no_replay(&effect);
    assert_eq!(ctrl.state().thread(), None);
    no_replay(&act(&mut ctrl, ThreadAction::Open("main".into())));
    no_replay(&ctrl.handle_event(opened()));
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().is_some_and(|e| e.contains("staged selection")));
    assert_eq!(ctrl.staged_quotes_for_key("main"), 1);
}

#[test]
fn a_receipt_after_a_move_or_deletion_clears_the_accepted_message_and_keeps_only_later_edits() {
    let mut ctrl = restored();
    no_replay(&act(&mut ctrl, conversation()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Review the index".into()));
    let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    let owner = active(&ctrl);
    let mut ctrl = AgentController::restore(pending.clone(), 40);
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    let reconnect = ctrl.handle_event(connected(true));
    assert!(has_command(
        &reconnect,
        |cmd| matches!(cmd, AgentCommand::ResolveDraft { key } if Some(key.as_str()) == pending.key())
    ));
    ctrl.handle_event(names());
    ctrl.handle_intent(AgentIntent::DraftChanged("Review the index\nKeep this thought".into()));
    ctrl.handle_intent(quote_for(QuoteTarget::Draft(owner.clone())));
    let reply = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"draft-resolved","key":pending.key(),"thread":null,"retired":true
    }))
    .unwrap();
    let settled = ctrl.handle_event(reply.clone());
    no_replay(&settled);
    assert!(!has_command(&settled, |cmd| matches!(
        cmd,
        AgentCommand::SelectConversation { .. } | AgentCommand::Select { thread: Some(_) }
    )));
    let saved = archive(&settled);
    assert!(saved.pending.is_none());
    assert_eq!(
        saved.drafts.iter().find(|d| d.id == owner).unwrap().text,
        "Keep this thought"
    );
    assert_eq!(saved.quotes[&owner].len(), 1);
    assert!(saved.followups.is_empty());
    assert_eq!(ctrl.current_draft(), "Keep this thought");
    assert!(ctrl.state().error().is_some_and(|s| s.contains("accepted")));
    no_replay(&ctrl.handle_event(reply));
    assert_eq!(ctrl.current_draft(), "Keep this thought");
}

#[test]
fn reading_a_project_conversation_does_not_probe_another_harness_until_the_picker_opens() {
    let mut ctrl = restored();
    let mut running = status(true, true);
    running.harness_ids.push("other".into());
    running.harnesses.push("Other".into());
    ctrl.handle_event(AgentEvent::Status(running));
    ctrl.handle_event(rows(true));
    let mut opened = opened();
    let AgentEvent::Resumed(record) = &mut opened else {
        unreachable!()
    };
    record.instance = Some("other".into());
    let mut effects = act(&mut ctrl, conversation());
    effects.extend(ctrl.handle_event(opened));
    effects.extend(ctrl.handle_intent(AgentIntent::DrawerClosed));
    effects.extend(ctrl.handle_intent(AgentIntent::DrawerOpened));
    assert_eq!(ctrl.state().active_instance(), Some("other"));
    assert_eq!(ctrl.state().thread(), Some("main"));
    no_replay(&effects);
    assert!(!has_command(&effects, |c| matches!(
        c,
        AgentCommand::FetchModes { .. } | AgentCommand::FetchEfforts { .. }
    )));
    let picker = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(has_command(&picker, |c| matches!(c,
        AgentCommand::FetchModes { instance: Some(id), scope, .. }
            if id == "other" && scope.cwd.as_deref() == Some("/work/Books")
    )));
}

#[test]
fn returning_to_a_project_conversation_from_focus_or_a_settled_draft_keeps_its_guard() {
    for receipt in [false, true] {
        let mut ctrl = restored();
        if receipt {
            act(&mut ctrl, conversation());
            ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
            ctrl.handle_intent(AgentIntent::DraftChanged("Check the index".into()));
            let drafts = archive(&ctrl.handle_intent(AgentIntent::Enter));
            ctrl.handle_event(saved_event(&drafts, true));
            ctrl.handle_event(AgentEvent::Disconnected);
            ctrl.handle_event(connected(true));
            ctrl.handle_event(rows(true));
            act(&mut ctrl, ThreadAction::List);
            no_replay(&ctrl.handle_event(AgentEvent::DraftResolved {
                key: drafts.key().unwrap().into(),
                thread: Some("main".into()),
            }));
        } else {
            ctrl.handle_event(rows(true));
            act(&mut ctrl, conversation());
            ctrl.handle_event(opened());
            act(&mut ctrl, ThreadAction::FocusProject(Some("one".into())));
        }
        let back = act(&mut ctrl, ThreadAction::BackFromList);
        no_replay(&back);
        assert!(
            has_command(&back, |cmd| matches!(cmd,
                AgentCommand::SelectConversation { thread, project } if thread == "main" && project == "one"
            )),
            "receipt {receipt}: {back:?}"
        );
        ctrl.handle_event(opened());
        no_replay(&ctrl.handle_event(moved()));
        assert!(ctrl.state().list_view());
        assert!(ctrl.state().thread().is_none());
    }
}
