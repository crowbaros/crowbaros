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
    no_replay(&ctrl.handle_event(rows(false)));
    let opened = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"main","title":"Index","cwd":"/work/Books",
        "turns":[{"turn":1,"message":"Check the index","state":"done","answer":"Ready."}]
    }))
    .unwrap();
    no_replay(&ctrl.handle_event(opened));
    ctrl.handle_intent(AgentIntent::DraftChanged("Continue".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |c| matches!(c, AgentCommand::Send {
        thread: Some(thread), conversation: Some(project), ..
    } if thread == "main" && project == "one")));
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
