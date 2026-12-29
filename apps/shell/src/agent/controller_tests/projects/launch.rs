use super::*;
use crate::agent::{
    controller::{DraftArchive, LaunchNotice},
    slash::Run,
    types::LaunchOutcome,
    wire::parse_agent_event,
};
use crowbar_protocol::lever::LaunchThread;
use serde_json::json;

fn drawer() -> AgentController {
    let mut ctrl = AgentController::restore(DraftArchive::default(), 12);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![saved("one", "/work/Books"), saved("two", "/other/Books")],
        None,
    ));
    ctrl
}

#[test]
fn launch_requires_a_destination_before_any_message_leaves_the_drawer() {
    for command in [
        "/launch",
        "/launch Check the ending",
        "/launch Read\n@reader",
        "/launch Use $check",
        "/launch Mention /stop",
    ] {
        let mut ctrl = drawer();
        ctrl.handle_intent(AgentIntent::DraftChanged(command.into()));
        let opened = ctrl.handle_intent(AgentIntent::Enter);
        assert!(ctrl.project().picking_destination(), "{command}: {opened:?}");
        assert!(!has_command(&opened, |cmd| matches!(cmd, AgentCommand::Send { .. })));
        assert!(opened.contains(&AgentEffect::Focus(FocusTarget::ProjectName)));
        act(&mut ctrl, ThreadAction::CancelMakeProject);
        assert_eq!(ctrl.current_draft(), command);
        assert!(!ctrl.state().sending());
    }
}

fn request(effects: Vec<AgentEffect>) -> LaunchThread {
    no_start(&effects);
    let mut launches = effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::Launch(launch)) => Some(*launch),
        _ => None,
    });
    let request = launches.next().unwrap();
    assert!(launches.next().is_none());
    request
}

fn select(ctrl: &mut AgentController, command: &str, project: Option<&str>) -> LaunchThread {
    ctrl.handle_intent(AgentIntent::DraftChanged(command.into()));
    let opened = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.project().picking_destination(), "{command}: {opened:?}");
    let chosen = project.map(|id| Box::new(ctrl.project().get(id).unwrap().clone()));
    let launch = request(act(ctrl, ThreadAction::LaunchIn(chosen)));
    assert!(!ctrl.project_form_open());
    assert!(ctrl.current_draft().is_empty());
    launch
}

fn finish(key: &str, outcome: LaunchOutcome) -> AgentEvent {
    AgentEvent::LaunchFinished {
        key: key.into(),
        outcome,
    }
}

fn started() -> LaunchOutcome {
    LaunchOutcome::Started {
        thread: "t-fresh".into(),
        title: "Index".into(),
    }
}

fn pick_choices(ctrl: &mut AgentController) {
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "opencode".into(),
        model: "acme/large".into(),
    }));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("ask-first".into())));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickSwitch {
        id: "fast".into(),
        on: true,
    }));
}

#[test]
fn a_launch_uses_only_explicit_draft_picks_and_leaves_destination_preferences_to_lever() {
    for explicit in [false, true] {
        let mut ctrl = drawer();
        ctrl.handle_event(settings_event());
        ctrl.handle_event(AgentEvent::Projects(
            vec![],
            vec![with_start(), saved("two", "/other/Books")],
            None,
        ));
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        if explicit {
            pick_choices(&mut ctrl);
        }
        let picks = if explicit {
            with_start().start
        } else {
            Default::default()
        };
        let launch = select(&mut ctrl, "/launch Add\nan index", Some("two"));
        assert_eq!(
            launch,
            LaunchThread {
                project: Some("two".into()),
                message: Some("Add\nan index".into()),
                request_id: Some(format!("{:032x}", 12)),
                instance: picks.instance,
                model: picks.model,
                effort: picks.effort,
                switches: Some(explicit.then(|| ("fast".to_owned(), true)).into_iter().collect()),
                mode: picks.mode,
                ..Default::default()
            }
        );
        assert_eq!(ctrl.state().draft_project().unwrap().id, "one");
    }
}

#[test]
fn a_lost_reply_only_retries_the_original_launch_and_never_selects_the_result() {
    let mut ctrl = drawer();
    let original = select(&mut ctrl, "/launch", None);
    let key = original.request_id.as_deref().unwrap();
    assert_eq!(
        original,
        LaunchThread {
            plain_talk: true,
            request_id: Some(key.into()),
            switches: Some(Default::default()),
            ..Default::default()
        }
    );
    assert_eq!(ctrl.render_snapshot().launch, Some(LaunchNotice::Starting));
    ctrl.handle_event(finish("old", started()));
    assert_eq!(ctrl.render_snapshot().launch, Some(LaunchNotice::Starting));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(finish(key, LaunchOutcome::Unconfirmed));
    let retry = ThreadAction::RetryLaunch(key.into());
    assert!(!has_command(&act(&mut ctrl, retry.clone()), |cmd| matches!(
        cmd,
        AgentCommand::Launch(_)
    )));
    let connected = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    assert!(!has_command(&connected, |cmd| matches!(cmd, AgentCommand::Launch(_))));
    assert_eq!(
        ctrl.render_snapshot().launch,
        Some(LaunchNotice::Unconfirmed {
            key: key.into(),
            reason: None
        })
    );
    act(&mut ctrl, ThreadAction::NewInProject("two".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("/launch More".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    assert!(!ctrl.project_form_open());
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this".into()));
    assert!(!has_command(
        &act(&mut ctrl, ThreadAction::RetryLaunch("old".into())),
        |cmd| matches!(cmd, AgentCommand::Launch(_))
    ));
    assert_eq!(request(act(&mut ctrl, retry.clone())), original);
    assert!(!has_command(&act(&mut ctrl, retry), |cmd| matches!(
        cmd,
        AgentCommand::Launch(_)
    )));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    let receipt = ctrl.handle_event(finish(key, started()));
    assert!(!receipt.iter().any(|effect| matches!(
        effect,
        AgentEffect::Focus(_) | AgentEffect::SetComposerText(_) | AgentEffect::AgentKeyboard(_)
    )));
    assert!(!has_command(&receipt, |cmd| matches!(
        cmd,
        AgentCommand::Select { .. } | AgentCommand::MarkUnread { .. }
    )));
    assert_eq!(
        ctrl.render_snapshot().launch,
        Some(LaunchNotice::Started {
            thread: "t-fresh".into(),
            title: "Index".into()
        })
    );
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.current_draft(), "Keep this");
    assert_eq!(ctrl.state().draft_project().unwrap().id, "two");
    let stale = act(&mut ctrl, ThreadAction::DismissLaunch("old".into()));
    assert!(!stale.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(ctrl.render_snapshot().launch.is_some());
    let dismiss = act(&mut ctrl, ThreadAction::DismissLaunch("t-fresh".into()));
    assert!(dismiss.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(ctrl.render_snapshot().launch.is_none());
}

#[test]
fn a_refused_retry_keeps_the_entire_unconfirmed_launch_until_its_link_arrives() {
    let mut ctrl = drawer();
    ctrl.handle_event(settings_event());
    pick_choices(&mut ctrl);
    let original = select(&mut ctrl, "/launch Check\nthe dates", Some("two"));
    let key = original.request_id.as_deref().unwrap();
    ctrl.handle_event(finish(key, LaunchOutcome::Unconfirmed));
    let retry = ThreadAction::RetryLaunch(key.into());
    for reason in [
        Some("Other launches are still being checked. Try again shortly."),
        None,
        Some("Launch stopped."),
    ] {
        assert_eq!(request(act(&mut ctrl, retry.clone())), original);
        let outcome = reason.map_or(LaunchOutcome::Unconfirmed, |why| LaunchOutcome::Refused(why.into()));
        let effects = ctrl.handle_event(finish(key, outcome));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, AgentEffect::Focus(_) | AgentEffect::SetComposerText(_)))
        );
        assert!(ctrl.current_draft().is_empty());
        assert!(ctrl.unsent_drafts().iter().all(|draft| draft.text.is_empty()));
        assert_eq!(
            ctrl.render_snapshot().launch,
            Some(LaunchNotice::Unconfirmed {
                key: key.into(),
                reason: reason.map(str::to_owned),
            })
        );
    }
    assert_eq!(request(act(&mut ctrl, retry)), original);
    let receipt = ctrl.handle_event(finish(key, started()));
    assert!(
        !receipt
            .iter()
            .any(|e| matches!(e, AgentEffect::Focus(_) | AgentEffect::SetComposerText(_)))
    );
    assert!(!has_command(&receipt, |_| true));
    assert!(matches!(ctrl.render_snapshot().launch, Some(LaunchNotice::Started {thread, ..}) if thread == "t-fresh"));
    assert!(!has_command(
        &act(&mut ctrl, ThreadAction::RetryLaunch(key.into())),
        |_| true
    ));
}

#[test]
fn dismissing_an_unconfirmed_launch_keeps_the_message_without_replacing_new_typing() {
    for edited in [false, true] {
        let mut ctrl = drawer();
        ctrl.handle_event(settings_event());
        pick_choices(&mut ctrl);
        let command = "/launch Write the index";
        let launch = select(&mut ctrl, command, Some("two"));
        let key = launch.request_id.as_deref().unwrap();
        ctrl.handle_event(finish(key, LaunchOutcome::Unconfirmed));
        if edited {
            ctrl.handle_intent(AgentIntent::DraftChanged("New typing".into()));
        }
        ctrl.handle_event(AgentEvent::Disconnected);
        let dismiss = ThreadAction::DismissLaunch(key.into());
        let effects = act(&mut ctrl, dismiss.clone());
        assert!(!has_command(&effects, |_| true));
        assert!(ctrl.render_snapshot().launch.is_none());
        assert_eq!(ctrl.current_draft(), if edited { "New typing" } else { command });
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, AgentEffect::SaveDrafts(archive)
            if archive.valid() && archive.drafts.iter().any(|draft| draft.text == command)))
        );
        assert!(
            ctrl.state()
                .error()
                .unwrap()
                .contains("Check Threads before launching again.")
        );
        act(&mut ctrl, dismiss);
        let mut drafts = ctrl.unsent_drafts().iter().filter(|draft| draft.text == command);
        let saved = drafts.next().unwrap();
        assert!(drafts.next().is_none());
        if edited {
            assert_ne!(saved.id, ctrl.current_draft_key());
            assert_eq!(saved.project.as_ref().unwrap().id, "two");
            assert_eq!(saved.instance, launch.instance);
            assert_eq!(saved.model, launch.model);
            assert_eq!(saved.effort, launch.effort);
            assert_eq!(saved.mode, launch.mode);
        }
    }
}

#[test]
fn a_running_source_keeps_its_turn_quotes_and_allowances_when_a_link_arrives() {
    let mut ctrl = drawer();
    let receive = |ctrl: &mut AgentController, message| ctrl.handle_event(parse_agent_event(&message).unwrap());
    receive(
        &mut ctrl,
        json!({"event":"threads","threads":[
            {"thread":"t-source","title":"Book","turns":1,"working":true,"cwd":"/work/Books","project":"one"}
        ]}),
    );
    act(&mut ctrl, ThreadAction::Open("t-source".into()));
    receive(
        &mut ctrl,
        json!({"reply":"resumed","thread":"t-source","working":true,"cwd":"/work/Books",
        "instance":"opencode","model":"acme/large","mode":"full-access","effort":"high",
        "turns":[{"turn":1,"message":"Keep working","state":"working"}]}),
    );
    ctrl.handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
        thread: "t-source".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: None,
        allowances: vec!["t-source".into()],
    });
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "Private".into(),
        markdown: "Private".into(),
        ..Default::default()
    })));
    assert!(ctrl.state().working());
    let launch = select(&mut ctrl, "/launch Index", Some("two"));
    let key = launch.request_id.as_deref().unwrap();
    assert_eq!(
        launch,
        LaunchThread {
            project: Some("two".into()),
            message: Some("Index".into()),
            switches: Some(Default::default()),
            request_id: Some(key.into()),
            ..Default::default()
        }
    );
    ctrl.handle_intent(AgentIntent::DraftChanged("Next question".into()));
    let effects = ctrl.handle_event(finish(key, started()));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, AgentEffect::Focus(_) | AgentEffect::SetComposerText(_)))
    );
    assert_eq!(ctrl.state().thread(), Some("t-source"));
    assert!(ctrl.state().working() && ctrl.state().thread_has_root_allowance());
    assert!(ctrl.state().has_clipboard_allowance("t-source"));
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].preview, "Private");
    assert_eq!(ctrl.current_draft(), "Next question");
    let visit = act(&mut ctrl, ThreadAction::VisitActivity("t-fresh".into()));
    assert!(has_command(
        &visit,
        |cmd| matches!(cmd, AgentCommand::Select {thread:Some(id)} if id=="t-fresh")
    ));
    receive(
        &mut ctrl,
        json!({"reply":"resumed","thread":"t-fresh","cwd":"/other/Books","turns":[]}),
    );
    assert!(ctrl.render_snapshot().launch.is_none());
    assert!(ctrl.render_snapshot().staged_quotes.is_empty());
    assert!(!ctrl.state().thread_has_root_allowance());
    assert!(!ctrl.state().has_clipboard_allowance("t-fresh"));
    assert!(ctrl.state().has_clipboard_allowance("t-source"));
    act(&mut ctrl, ThreadAction::BackFromVisit);
    assert_eq!(ctrl.state().thread(), Some("t-source"));
    assert_eq!(ctrl.current_draft(), "Next question");
    assert!(ctrl.state().thread_has_root_allowance());
}

#[test]
fn a_stale_picker_cannot_launch_and_refusal_never_overwrites_new_typing() {
    for edited in [true, false] {
        let mut ctrl = drawer();
        ctrl.handle_intent(AgentIntent::DraftChanged("/launch Write".into()));
        ctrl.handle_intent(AgentIntent::Enter);
        let stale = ThreadAction::LaunchIn(Some(Box::new(saved("one", "/former/Books"))));
        assert!(!has_command(&act(&mut ctrl, stale), |cmd| matches!(
            cmd,
            AgentCommand::Launch(_)
        )));
        assert!(ctrl.project().error.is_some());
        let launch = request(act(&mut ctrl, ThreadAction::LaunchIn(None)));
        if edited {
            ctrl.handle_intent(AgentIntent::DraftChanged("New typing".into()));
        }
        let effects = ctrl.handle_event(finish(
            launch.request_id.as_deref().unwrap(),
            LaunchOutcome::Refused("Choose a Model.".into()),
        ));
        assert!(!effects.iter().any(|e| matches!(e, AgentEffect::Focus(_))));
        assert_eq!(
            ctrl.current_draft(),
            if edited { "New typing" } else { "/launch Write" }
        );
        let saved = ctrl.unsent_drafts().iter().find(|d| d.text == "/launch Write").unwrap();
        if edited {
            assert_ne!(saved.id, ctrl.current_draft_key());
        }
        assert!(ctrl.state().error().unwrap().contains("Choose a Model."));
        assert!(ctrl.render_snapshot().launch.is_none());
    }
}

#[test]
fn a_refused_launch_while_away_preserves_the_message_and_choices_as_a_draft() {
    let mut ctrl = drawer();
    ctrl.handle_event(settings_event());
    ctrl.handle_intent(AgentIntent::Pick(Run::PickInstanceModel {
        instance: "opencode".into(),
        model: "acme/large".into(),
    }));
    let request = select(&mut ctrl, "/launch Write the index", Some("two"));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    let effects = ctrl.handle_event(finish(
        request.request_id.as_deref().unwrap(),
        LaunchOutcome::Refused("Choose a Model.".into()),
    ));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, AgentEffect::Focus(_) | AgentEffect::SetComposerText(_)))
    );
    let draft = &ctrl.unsent_drafts()[0];
    assert_eq!(draft.text, "/launch Write the index");
    assert_eq!(draft.project.as_ref().unwrap().id, "two");
    assert_eq!(draft.instance, request.instance);
    assert_eq!(draft.model, request.model);
    let id = draft.id.clone();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::OpenDraft(id));
    assert_eq!(ctrl.current_draft(), "/launch Write the index");
    ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.project().picking_destination());
}

#[test]
fn a_launch_link_goes_away_when_its_thread_opens_or_leaves_the_list() {
    for event in [
        AgentEvent::Lifecycle {
            thread: "t-fresh".into(),
            deleted: true,
            warning: None,
            announced: true,
        },
        AgentEvent::ThreadChanges {
            threads: vec![],
            removed: vec!["t-fresh".into()],
            finished: false,
        },
        parse_agent_event(&json!({"event":"threads","threads":[{"thread":"t-fresh","archived":true,"turns":0}]}))
            .unwrap(),
        parse_agent_event(&json!({"reply":"resumed","thread":"t-fresh","turns":[]})).unwrap(),
    ] {
        let mut ctrl = drawer();
        let request = select(&mut ctrl, "/launch", None);
        ctrl.handle_event(finish(request.request_id.as_deref().unwrap(), started()));
        ctrl.handle_event(AgentEvent::ThreadChanges {
            threads: vec![],
            removed: vec!["other".into()],
            finished: false,
        });
        assert!(ctrl.render_snapshot().launch.is_some());
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"threads","threads":[
                {"thread":"t-fresh","title":"Chapter index","turns":0}
            ]}))
            .unwrap(),
        );
        assert!(
            matches!(ctrl.render_snapshot().launch, Some(LaunchNotice::Started {title, ..}) if title == "Chapter index")
        );
        if matches!(event, AgentEvent::Resumed(_)) {
            ctrl.handle_event(event.clone());
            assert!(ctrl.render_snapshot().launch.is_some());
            act(&mut ctrl, ThreadAction::Open("t-fresh".into()));
        }
        ctrl.handle_event(event);
        assert!(ctrl.render_snapshot().launch.is_none());
    }
}

#[test]
fn inline_commands_launch_only_after_choosing_a_destination_and_keep_the_parent_message() {
    let mut ctrl = drawer();
    ctrl.handle_intent(AgentIntent::DraftAt {
        text: "Keep /lau this".into(),
        caret: Some("Keep /lau".len()),
    });
    let opened = ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert!(ctrl.project().picking_destination());
    assert!(!has_command(&opened, |cmd| matches!(
        cmd,
        AgentCommand::Send { .. } | AgentCommand::Launch(_)
    )));
    ctrl.handle_intent(AgentIntent::Dismiss);
    assert_eq!(ctrl.current_draft(), "Keep /lau this");
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    let launch = request(act(&mut ctrl, ThreadAction::LaunchIn(None)));
    assert_eq!(launch.message, None);
    assert_eq!(ctrl.current_draft(), "Keep  this");
}

#[test]
fn private_draft_refused_launch_restores_its_own_message_after_another_thread_stages_a_value() {
    let mut ctrl = drawer();
    let open = |ctrl: &mut AgentController, thread: &str| {
        act(ctrl, ThreadAction::Open(thread.into()));
        ctrl.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":thread,"turns":[]
            }))
            .unwrap(),
        );
        assert_eq!(ctrl.state().thread(), Some(thread));
    };
    open(&mut ctrl, "t-source");
    let command = "/launch Compare staging with production";
    let launch = select(&mut ctrl, command, None);
    open(&mut ctrl, "t-other");
    ctrl.handle_intent(AgentIntent::StageSecrets(
        [("Service".into(), crowbar_protocol::lever::SecretValue::new("staging"))].into(),
    ));
    assert_eq!(ctrl.staged_secrets().len(), 1);
    open(&mut ctrl, "t-source");
    let effects = ctrl.handle_event(finish(
        launch.request_id.as_deref().unwrap(),
        LaunchOutcome::Refused("Choose a Model.".into()),
    ));
    no_start(&effects);
    assert_eq!(ctrl.current_draft(), command);
    assert_eq!(ctrl.draft_for("t-source"), Some(command));
    assert!(ctrl.staged_secrets().is_empty());
    assert!(effects.iter().any(|effect| matches!(effect,
        AgentEffect::SaveDrafts(saved) if saved.followups["t-source"] == command
    )));
}
