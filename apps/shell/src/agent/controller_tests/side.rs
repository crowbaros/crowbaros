use super::*;
use crate::agent::controller::{DraftArchive, ReadingPlace, SideQuote};
use crate::agent::wire::parse_agent_event;
use serde_json::{Value, json};

fn receive(ctrl: &mut AgentController, frame: Value) -> Vec<AgentEffect> {
    ctrl.handle_event(parse_agent_event(&frame).unwrap_or_else(|| panic!("frame {frame}")))
}

fn connect(saved: DraftArchive) -> AgentController {
    let mut ctrl = AgentController::restore(saved, 17);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl
}

fn parent() -> Value {
    json!({"thread":"source","title":"Check dates","instance":"opencode","session_instance":"opencode",
        "model":"example","effort":"high","mode":"unrestricted","cwd":"/work/site","working":true,
        "turns":[{"turn":1,"message":"Which day?","state":"done","answer":"Monday"},
                 {"turn":2,"message":"Check again","state":"working","answer":"Looking"}]})
}

fn resume(ctrl: &mut AgentController, mut record: Value) -> Vec<AgentEffect> {
    record["reply"] = json!("resumed");
    receive(ctrl, record)
}

fn list(ctrl: &mut AgentController, project: Option<&str>, sides: &[&str]) {
    let mut rows = vec![
        json!({"thread":"source","title":"Check dates","project":project,"cwd":"/work/site","working":true,"turns":2,
                                "instance":"opencode","model":"example","effort":"high"}),
    ];
    for id in sides {
        rows.push(
            json!({"thread":id,"title":format!("Aside {id}"),"working":true,"project":project,
            "side":{"thread":"source","turn":2,"independent":false,"context":"handoff"}}),
        );
    }
    receive(ctrl, json!({"event":"threads","threads":rows}));
}

fn aside(id: &str) -> Value {
    json!({"thread":id,"title":"Aside","mode":"read-only+never","instance":"opencode","model":"example","effort":"high","cwd":"/work/site",
        "side":{"thread":"source","turn":2,"independent":false,"context":"handoff"},
        "turns":[{"turn":1,"message":"When?","state":"working","answer":"Monday afternoon."}],"working":true})
}

fn idle_aside(mode: &str) -> Value {
    let mut record = aside("one");
    record["mode"] = json!(mode);
    record["working"] = json!(false);
    record["turns"][0]["state"] = json!("done");
    record
}

fn in_idle_side(mode: &str) -> AgentController {
    let mut ctrl = with_parent(None);
    two_harnesses(&mut ctrl, "claude");
    list(&mut ctrl, None, &["one"]);
    act(&mut ctrl, ThreadAction::Open("one".into()));
    resume(&mut ctrl, idle_aside(mode));
    ctrl
}

fn with_parent(project: Option<&str>) -> AgentController {
    let mut ctrl = connect(DraftArchive::default());
    list(&mut ctrl, project, &[]);
    act(&mut ctrl, ThreadAction::Open("source".into()));
    resume(&mut ctrl, parent());
    ctrl
}

fn quote() -> Box<SideQuote> {
    Box::new(SideQuote {
        preview: "Monday".into(),
        markdown: "**Monday**".into(),
        is_code: false,
        code_language: None,
        place: None,
    })
}

fn start(ctrl: &mut AgentController, quote: Option<Box<SideQuote>>) -> Vec<AgentEffect> {
    act(
        ctrl,
        ThreadAction::Side {
            thread: "source".into(),
            quote,
        },
    )
}

fn saved(effects: &[AgentEffect]) -> DraftArchive {
    let draft = effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SaveDrafts(snapshot) => Some(snapshot.as_ref()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("draft missing: {effects:?}"));
    let decoded: DraftArchive = serde_json::from_slice(&serde_json::to_vec(draft).unwrap()).unwrap();
    assert!(decoded.valid());
    decoded
}

fn no_turn(effects: &[AgentEffect]) {
    assert!(
        !has_command(effects, |cmd| matches!(
            cmd,
            AgentCommand::Send { .. } | AgentCommand::AskSide(_) | AgentCommand::Stop { .. } | AgentCommand::StopAll
        )),
        "{effects:?}"
    );
    assert!(!effects.iter().any(|e| matches!(
        e,
        AgentEffect::Root(_) | AgentEffect::SendWithShare { .. } | AgentEffect::ResumeAndSend { .. }
    )));
}

fn place(composer: bool) -> ReadingPlace {
    ReadingPlace {
        message: None,
        turn: 1,
        offset: 21,
        distance: 20,
        height: 200,
        at_bottom: false,
        composer,
    }
}

#[test]
fn ask_in_side_stages_text_keeps_parent_working_and_never_inherits_authority() {
    for project in [None, Some("book")] {
        let mut ctrl = with_parent(project);
        ctrl.handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
            thread: "source".into(),
            kind: "clipboard".into(),
            target: None,
            turn_only: false,
        }]));
        ctrl.handle_intent(AgentIntent::RootState {
            yolo: false,
            until: None,
            allowances: vec!["source".into()],
        });
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
        ctrl.handle_intent(AgentIntent::RememberPlace {
            thread: "source".into(),
            place: place(false),
        });
        assert!(ctrl.state().working() && ctrl.state().thread_has_root_allowance());
        let opened = start(&mut ctrl, Some(quote()));
        no_turn(&opened);
        let snapshot = ctrl.render_snapshot();
        assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
        assert!(has_command(
            &opened,
            |cmd| matches!(cmd,AgentCommand::SideParent{thread} if thread=="source")
        ));
        assert_eq!(snapshot.state.thread(), None);
        assert_eq!(snapshot.state.side_parent(), Some("source"));
        assert_eq!(snapshot.staged_quotes[0].markdown, "**Monday**");
        assert!(snapshot.draft.is_empty());
        assert_eq!(ctrl.draft_for("source"), Some("Keep this draft"));
        assert!(!ctrl.state().can_share() && !ctrl.state().thread_has_root_allowance());
        assert!(!snapshot.can_change_destination && !ctrl.state().thread_options_available());
        assert!(ctrl.state().has_clipboard_allowance("source"));
        let preview = receive(
            &mut ctrl,
            json!({"reply":"task-parent","thread":"source","parent":parent()}),
        );
        no_turn(&preview);
        let preview = ctrl.render_snapshot();
        assert_eq!(preview.parent_place, Some(place(false)));
        assert!(preview.parent_state.unwrap().working());
        receive(
            &mut ctrl,
            json!({"event":"text","thread":"source","turn":2,"text":" now"}),
        );
        assert_eq!(
            ctrl.render_snapshot().parent_state.unwrap().turns()[1].answer,
            "Looking now"
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("Which week?".into()));
        let pending = ctrl.handle_intent(AgentIntent::Enter);
        no_turn(&pending);
        let archive = saved(&pending);
        let key = archive.key().unwrap().to_owned();
        assert_eq!(archive.followups["source"], "Keep this draft");
        let sent = ctrl.handle_event(AgentEvent::DraftStorage {
            key: Some(key.clone()),
            saved: true,
        });
        assert!(
            has_command(&sent, |cmd| matches!(cmd,AgentCommand::AskSide(ask)
             if ask.source.project.as_deref()==project && ask.source.thread=="source" && ask.source.model=="example"
                && ask.source.instance=="opencode" && ask.source.effort=="high" && ask.source.cwd=="/work/site"
                && ask.draft_key==key && ask.text.contains("**Monday**") && ask.text.contains("Which week?")
                && !ask.text.contains("Keep this draft"))),
            "{sent:?}"
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("What about Tuesday?".into()));
        receive(&mut ctrl, json!({"reply":"sent","thread":"child","turn":1}));
        assert_eq!(ctrl.state().side_parent(), Some("source"));
        assert_eq!(ctrl.state().shown_mode(), None);
        receive(
            &mut ctrl,
            json!({"event":"thread-updated","thread":"child","mode":"unrestricted"}),
        );
        assert_eq!(ctrl.state().shown_mode().as_deref(), Some("unrestricted"));
        assert!(ctrl.state().can_share());
        assert!(!ctrl.state().thread_has_root_allowance() && !ctrl.state().has_clipboard_allowance("child"));
        assert_eq!(ctrl.current_draft(), "What about Tuesday?");
        assert!(ctrl.render_snapshot().staged_quotes.is_empty());
        list(&mut ctrl, project, &["child"]);
        assert_eq!(
            ctrl.state()
                .listed(false)
                .map(|r| r.thread.as_str())
                .collect::<Vec<_>>(),
            ["source"]
        );
        assert_eq!(ctrl.state().listed(true).count(), 2);
        let back = act(&mut ctrl, ThreadAction::Open("source".into()));
        no_turn(&back);
        assert!(back.contains(&AgentEffect::Focus(FocusTarget::Surface)));
        resume(&mut ctrl, parent());
        assert_eq!(ctrl.render_snapshot().place, Some(place(false)));
        assert_eq!(ctrl.current_draft(), "Keep this draft");
        assert!(ctrl.state().working() && ctrl.state().thread_has_root_allowance());
        assert!(ctrl.state().has_clipboard_allowance("source"));
        assert_eq!(ctrl.draft_for("child"), Some("What about Tuesday?"));
    }
}

#[test]
fn slash_commands_only_stage_the_question_and_empty_side_leaves_no_draft() {
    for command in ["/side", "/btw", "/side Why?", "/btw Why?"] {
        let mut ctrl = with_parent(None);
        ctrl.handle_intent(AgentIntent::DraftChanged(command.into()));
        let opened = ctrl.handle_intent(AgentIntent::Enter);
        no_turn(&opened);
        assert_eq!(ctrl.state().side_parent(), Some("source"), "{command} {opened:?}");
        assert_eq!(ctrl.current_draft(), if command.contains(' ') { "Why?" } else { "" });
        assert_eq!(ctrl.draft_for("source"), None);
        ctrl.handle_intent(AgentIntent::DraftChanged("A draft".into()));
        let draft = ctrl.render_snapshot().active_unsent.unwrap();
        ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
        let close = act(&mut ctrl, ThreadAction::Open("source".into()));
        no_turn(&close);
        assert!(ctrl.render_snapshot().unsent_threads.is_empty());
        assert!(!ctrl.state().in_side());
        resume(&mut ctrl, parent());
        act(&mut ctrl, ThreadAction::New);
        assert!(!ctrl.state().in_side());
        assert_ne!(ctrl.render_snapshot().active_unsent.as_ref(), Some(&draft));
    }
}

#[test]
fn a_side_rechecks_its_own_harness_after_reconnect_without_opening_a_picker() {
    let mut ctrl = connect(DraftArchive::default());
    let mut frame = aside("child");
    frame["reply"] = json!("resumed");
    frame["instance"] = json!("work");
    frame["working"] = json!(false);
    frame["turns"][0]["state"] = json!("done");
    let Some(AgentEvent::Resumed(record)) = parse_agent_event(&frame) else {
        unreachable!()
    };
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(AgentEvent::Resumed(record.clone()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep my question".into()));
    ctrl.handle_event(AgentEvent::Disconnected);
    let effects = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
    let fetch = AgentEffect::SendLeverCommand(AgentCommand::FetchInstances);
    assert!(effects.contains(&fetch));
    assert!(
        !ctrl
            .handle_intent(AgentIntent::DraftChanged("Keep my question?".into()))
            .contains(&fetch)
    );
    let available = json!({"instances":[
        {"id":"opencode","name":"OpenCode","kind":"opencode","program":"opencode","enabled":true,"state":"signed-in"}
    ]});
    ctrl.handle_event(AgentEvent::Instances(serde_json::from_value(available).unwrap()));
    assert_eq!(
        ctrl.render_snapshot().send_blocker(),
        Some("This harness was removed. Start a new thread")
    );
    no_turn(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(ctrl.current_draft(), "Keep my question?");
    assert_eq!(ctrl.state().thread(), Some("child"));
}

#[test]
fn reconnect_never_retargets_an_open_side_to_the_resumed_parent() {
    for quoted in [false, true] {
        let mut ctrl = with_parent(None);
        ctrl.handle_intent(AgentIntent::DraftChanged("Parent notes".into()));
        start(&mut ctrl, quoted.then(quote));
        let id = ctrl.render_snapshot().active_unsent.unwrap();
        ctrl.handle_event(AgentEvent::Disconnected);
        let mut frame = parent();
        frame["reply"] = json!("resumed");
        let Some(AgentEvent::Resumed(record)) = parse_agent_event(&frame) else {
            unreachable!()
        };
        let connected = ctrl.handle_event(AgentEvent::Connected {
            status: status(true, true),
            resumed: Some(Box::new(record)),
            preserved_thread: None,
            resume_error: None,
        });
        no_turn(&connected);
        assert!(has_command(&connected, |cmd| matches!(
            cmd, AgentCommand::SideParent { thread } if thread == "source"
        )));
        assert_eq!(ctrl.render_snapshot().active_unsent.as_deref(), Some(id.as_str()));
        assert_eq!(ctrl.render_snapshot().staged_quotes.len(), usize::from(quoted));
        assert_eq!(ctrl.state().thread(), None);
        assert!(!ctrl.state().can_share());
        assert_eq!(ctrl.draft_for("source"), Some("Parent notes"));
        ctrl.handle_intent(AgentIntent::DraftChanged("What time?".into()));
        let archive = saved(&ctrl.handle_intent(AgentIntent::Enter));
        let sent = ctrl.handle_event(AgentEvent::DraftStorage {
            key: archive.key().map(str::to_owned),
            saved: true,
        });
        assert!(has_command(&sent, |cmd| matches!(
            cmd, AgentCommand::AskSide(ask) if ask.source.thread == "source" && ask.text.contains("What time?")
                && ask.text.contains("**Monday**") == quoted && !ask.text.contains("Parent notes")
        )));
        assert!(!has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    }
}

#[test]
fn side_drafts_and_quotes_survive_restart_without_sending_or_retargeting() {
    let mut ctrl = with_parent(Some("book"));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep me".into()));
    let draft = saved(&start(&mut ctrl, Some(quote())));
    let mut ctrl = connect(draft);
    list(&mut ctrl, Some("book"), &["one", "two"]);
    assert_eq!(ctrl.state().side_parent(), Some("source"));
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    let original = ctrl.render_snapshot().active_unsent.unwrap();
    for thread in ["one", "two"] {
        let effects = act(&mut ctrl, ThreadAction::Open(thread.into()));
        no_turn(&effects);
        let effects = resume(&mut ctrl, aside(thread));
        assert!(has_command(
            &effects,
            |cmd| matches!(cmd,AgentCommand::SideParent{thread} if thread=="source")
        ));
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::TaskEvidence { .. }
        )));
        ctrl.handle_intent(AgentIntent::RememberPlace {
            thread: thread.into(),
            place: place(thread == "two"),
        });
        ctrl.handle_intent(AgentIntent::DraftChanged(format!("Question {thread}")));
    }
    let stored = saved(&act(&mut ctrl, ThreadAction::OpenDraft(original.clone())));
    assert_eq!(stored.active.as_ref(), Some(&original));
    let mut ctrl = connect(stored);
    list(&mut ctrl, Some("book"), &["one", "two"]);
    assert_eq!(ctrl.draft_for("source"), Some("Keep me"));
    for thread in ["two", "one"] {
        act(&mut ctrl, ThreadAction::Open(thread.into()));
        resume(&mut ctrl, aside(thread));
        assert_eq!(ctrl.current_draft(), format!("Question {thread}"));
    }
    let staged = act(
        &mut ctrl,
        ThreadAction::AddToConversation {
            thread: "one".into(),
            quote: quote(),
        },
    );
    no_turn(&staged);
    assert_eq!(ctrl.current_draft(), "Keep me");
    assert_eq!(ctrl.state().thread(), Some("source"));
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].preview, "Monday");
    assert_eq!(ctrl.draft_for("one"), Some("Question one"));
    assert!(staged.contains(&AgentEffect::Focus(FocusTarget::Composer)));
}

#[test]
fn attached_sides_make_parent_stop_available_and_promotion_needs_an_explicit_confirmation() {
    let mut ctrl = with_parent(None);
    list(&mut ctrl, None, &["one"]);
    assert!(ctrl.state().attached_work());
    let stop = ctrl.handle_intent(AgentIntent::StopTurn);
    assert!(has_command(
        &stop,
        |cmd| matches!(cmd,AgentCommand::Stop{thread,turn:None} if thread=="source")
    ));
    act(&mut ctrl, ThreadAction::Open("one".into()));
    resume(&mut ctrl, aside("one"));
    receive(
        &mut ctrl,
        json!({"reply":"task-parent","thread":"source","parent":parent()}),
    );
    let stop = ctrl.handle_intent(AgentIntent::StopParent {
        child: "one".into(),
        parent: "source".into(),
    });
    assert!(has_command(
        &stop,
        |cmd| matches!(cmd,AgentCommand::Stop{thread,turn:None} if thread=="source")
    ));
    let ask = act(&mut ctrl, ThreadAction::AskPromotion("one".into()));
    no_turn(&ask);
    assert!(!has_command(&ask, |cmd| matches!(
        cmd,
        AgentCommand::PromoteSide { .. }
    )));
    assert!(ctrl.confirm_promotion());
    let promote = act(&mut ctrl, ThreadAction::ConfirmPromotion("one".into()));
    assert!(has_command(
        &promote,
        |cmd| matches!(cmd,AgentCommand::PromoteSide{thread,parent} if thread=="one"&&parent=="source")
    ));
    receive(
        &mut ctrl,
        json!({"event":"threads","threads":[{"thread":"source"},{"thread":"one","working":true,
        "side":{"thread":"source","turn":2,"independent":true,"context":"handoff"}}]}),
    );
    assert_eq!(ctrl.state().listed(false).count(), 2);
    assert!(ctrl.state().side().unwrap().independent);
    assert!(ctrl.render_snapshot().parent_state.is_none());
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("read-only+never"));
}

#[test]
fn a_side_takes_a_mode_files_and_its_own_harness_but_no_delegate_launch_or_project() {
    let mut ctrl = in_idle_side("ask-first");
    let pick = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickMode("plan".into())));
    assert!(
        has_command(
            &pick,
            |cmd| matches!(cmd, AgentCommand::SetMode { thread, mode } if thread == "one" && mode == "plan")
        ),
        "{pick:?}"
    );
    assert_eq!(ctrl.pictures_refused_in_view(), None);
    let harnesses: Vec<_> = ctrl
        .state()
        .picker_instances()
        .iter()
        .map(|instance| instance.config.id.as_str())
        .collect();
    assert_eq!(harnesses, ["opencode"]);
    assert!(!ctrl.state().can_make_project());
    for (command, reason) in [
        ("/launch", "Start independent work from a main thread."),
        ("/project", "Side stays in its parent’s folder."),
    ] {
        ctrl.handle_intent(AgentIntent::DraftChanged(command.into()));
        no_turn(&ctrl.handle_intent(AgentIntent::Enter));
        assert_eq!(ctrl.state().error(), Some(reason), "{command}");
    }
    ctrl.handle_intent(AgentIntent::DraftChanged("Tell the parent to wait".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        sent.iter().any(|e| matches!(e,
            AgentEffect::SendLeverCommand(AgentCommand::Send { thread: Some(thread), text, .. })
            | AgentEffect::ResumeAndSend { command: AgentCommand::Send { thread: Some(thread), text, .. }, .. }
            if thread == "one" && text == "Tell the parent to wait"
        )),
        "{sent:?}"
    );
}

#[test]
fn refusing_side_keeps_the_reason_and_both_drafts_after_the_receipt_check() {
    let mut ctrl = with_parent(None);
    ctrl.handle_intent(AgentIntent::DraftChanged("Parent draft".into()));
    start(&mut ctrl, Some(quote()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Question".into()));
    let pending = saved(&ctrl.handle_intent(AgentIntent::Enter));
    let key = pending.key().unwrap().to_owned();
    ctrl.handle_event(AgentEvent::DraftStorage {
        key: Some(key.clone()),
        saved: true,
    });
    let reason = "This harness cannot verify read-only access for Side. Nothing was sent.";
    let refused = receive(
        &mut ctrl,
        json!({"reply":"error","code":"refused","request":key,"message":reason}),
    );
    assert!(has_command(
        &refused,
        |cmd| matches!(cmd, AgentCommand::ResolveDraft { key: wanted } if wanted == &key)
    ));
    let resolved = ctrl.handle_event(AgentEvent::DraftResolved { key, thread: None });
    no_turn(&resolved);
    assert_eq!(ctrl.state().error(), Some(reason));
    assert_eq!(ctrl.current_draft(), "Question");
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    assert_eq!(ctrl.draft_for("source"), Some("Parent draft"));
    assert!(!ctrl.state().sending());
    assert!(saved(&resolved).pending.is_none());
    assert!(!ctrl.state().is_busy());
    let first = ctrl.render_snapshot().active_unsent.unwrap();
    no_turn(&act(&mut ctrl, ThreadAction::BackFromSide));
    resume(&mut ctrl, parent());
    assert_eq!(ctrl.current_draft(), "Parent draft");
    assert!(!ctrl.state().in_side());
    assert_eq!(ctrl.render_snapshot().unsent_threads.len(), 1);
    assert!(ctrl.state().threads().iter().all(|thread| thread.side.is_none()));
    no_turn(&act(&mut ctrl, ThreadAction::OpenDraft(first)));
    assert_eq!(ctrl.current_draft(), "Question");
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    assert!(!ctrl.state().is_busy());
}

fn in_copy(removed: bool) -> AgentController {
    let copy = json!({"copy_id":"copy-a","copy_removed":removed,"copy_path":"/work/site","copy_source":"/work/book"});
    let mut ctrl = connect(DraftArchive::default());
    let mut row = json!({"thread":"source","title":"Check dates","project":"book","cwd":"/work/site","turns":2,
        "instance":"opencode","model":"example","effort":"high"});
    let mut record = parent();
    for view in [&mut row, &mut record] {
        view.as_object_mut().unwrap().extend(copy.as_object().unwrap().clone());
    }
    receive(&mut ctrl, json!({"event":"threads","threads":[row]}));
    act(&mut ctrl, ThreadAction::Open("source".into()));
    resume(&mut ctrl, record);
    ctrl
}

#[test]
fn a_side_in_a_managed_copy_stages_the_quote_or_slash_text_in_the_parents_folder() {
    for (command, draft) in [("/side Which day?", "Which day?"), ("/btw", "")] {
        let mut ctrl = in_copy(false);
        ctrl.handle_intent(AgentIntent::DraftChanged(command.into()));
        let opened = ctrl.handle_intent(AgentIntent::Enter);
        no_turn(&opened);
        assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
        assert_eq!(ctrl.current_draft(), draft);
        let source = ctrl.state().side_draft().unwrap();
        assert_eq!(source.cwd, "/work/site");
        assert_eq!(source.project.as_deref(), Some("book"));
        assert_eq!(source.thread, "source");
    }
    let mut ctrl = in_copy(false);
    ctrl.handle_intent(AgentIntent::DraftChanged("Parent draft".into()));
    no_turn(&start(&mut ctrl, Some(quote())));
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].markdown, "**Monday**");
    ctrl.handle_intent(AgentIntent::DraftChanged("Which week?".into()));
    let pending = saved(&ctrl.handle_intent(AgentIntent::Enter));
    let sent = ctrl.handle_event(AgentEvent::DraftStorage {
        key: Some(pending.key().unwrap().to_owned()),
        saved: true,
    });
    assert!(has_command(&sent, |cmd| matches!(cmd, AgentCommand::AskSide(ask)
        if ask.source.cwd == "/work/site" && ask.source.project.as_deref() == Some("book")
            && ask.text.contains("**Monday**") && !ask.text.contains("Parent draft"))));
    assert_eq!(ctrl.draft_for("source"), Some("Parent draft"));
}

#[test]
fn removing_a_copy_while_a_side_is_unsent_keeps_the_draft_and_quote() {
    let mut ctrl = in_copy(false);
    ctrl.handle_intent(AgentIntent::DraftChanged("Parent draft".into()));
    no_turn(&start(&mut ctrl, Some(quote())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Which week?".into()));
    receive(
        &mut ctrl,
        json!({"event":"threads","threads":[
            {"thread":"source","title":"Check dates","project":"book","cwd":"/work/site","turns":2,
             "instance":"opencode","model":"example","effort":"high","copy_id":"copy-a","copy_removed":true,
             "copy_path":"/work/site","copy_source":"/work/book"}
        ]}),
    );
    assert_eq!(
        ctrl.render_snapshot().send_blocker(),
        Some(crowbar_protocol::lever::COPY_REMOVED)
    );
    no_turn(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(ctrl.state().error(), Some(crowbar_protocol::lever::COPY_REMOVED));
    assert_eq!(ctrl.current_draft(), "Which week?");
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].markdown, "**Monday**");
    assert_eq!(ctrl.draft_for("source"), Some("Parent draft"));
}

#[test]
fn a_removed_copy_keeps_history_and_refuses_side_without_disturbing_the_parent() {
    let mut ctrl = in_copy(true);
    assert!(ctrl.state().side_source().is_none());
    ctrl.handle_intent(AgentIntent::DraftChanged("Parent draft".into()));
    no_turn(&start(&mut ctrl, Some(quote())));
    assert_eq!(ctrl.state().error(), Some(crowbar_protocol::lever::COPY_REMOVED));
    assert_eq!(ctrl.current_draft(), "Parent draft");
    assert!(!ctrl.state().in_side());
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
}

#[test]
fn only_the_open_side_draft_can_stop_its_visible_parent() {
    let mut ctrl = with_parent(None);
    start(&mut ctrl, None);
    let first = ctrl.render_snapshot().active_unsent.unwrap();
    receive(
        &mut ctrl,
        json!({"reply":"task-parent","thread":"source","parent":parent()}),
    );
    let stop = AgentIntent::StopParent {
        child: first,
        parent: "source".into(),
    };
    assert!(has_command(
        &ctrl.handle_intent(stop.clone()),
        |cmd| matches!(cmd, AgentCommand::Stop { thread, turn: None } if thread == "source")
    ));
    act(&mut ctrl, ThreadAction::BackFromSide);
    resume(&mut ctrl, parent());
    start(&mut ctrl, None);
    receive(
        &mut ctrl,
        json!({"reply":"task-parent","thread":"source","parent":parent()}),
    );
    no_turn(&ctrl.handle_intent(stop));
}

fn two_harnesses(ctrl: &mut AgentController, default: &str) {
    use crate::agent::tests::harness_instance;
    ctrl.handle_event(AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![
            harness_instance("opencode", "opencode", "OpenCode"),
            harness_instance("claude", "claude-code", "Claude Code"),
        ],
        new_thread: crowbar_protocol::lever::NewThreadStart {
            instance: Some(default.into()),
            ..Default::default()
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
}

#[test]
fn side_keeps_the_parents_harness_over_a_different_default_or_new_thread_pick() {
    for explicit in [false, true] {
        let mut ctrl = connect(DraftArchive::default());
        two_harnesses(&mut ctrl, "claude");
        if explicit {
            act(&mut ctrl, ThreadAction::New);
            ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
                instance: "claude".into(),
                model: "beta/pro".into(),
            }));
            assert_eq!(ctrl.state().active_instance(), Some("claude"));
        }
        list(&mut ctrl, None, &[]);
        act(&mut ctrl, ThreadAction::Open("source".into()));
        resume(&mut ctrl, parent());
        start(&mut ctrl, None);
        assert_eq!(
            ctrl.state().active_instance(),
            Some("opencode"),
            "explicit pick: {explicit}"
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("Which harness?".into()));
        let archive = saved(&ctrl.handle_intent(AgentIntent::Enter));
        let sent = ctrl.handle_event(AgentEvent::DraftStorage {
            key: archive.key().map(str::to_owned),
            saved: true,
        });
        assert!(
            has_command(&sent, |cmd| matches!(
                cmd, AgentCommand::AskSide(ask) if ask.source.instance == "opencode"
            )),
            "explicit pick: {explicit} {sent:?}"
        );
    }
}

#[test]
fn side_drafts_in_search_show_the_parents_harness_model_effort_folder_and_project() {
    for (project, slash) in [(None, true), (Some("book"), false)] {
        let mut ctrl = connect(DraftArchive::default());
        two_harnesses(&mut ctrl, "claude");
        ctrl.handle_event(AgentEvent::Projects(
            vec![],
            vec![crowbar_protocol::lever::ProjectSummary {
                archive: None,
                id: "book".into(),
                name: "Books".into(),
                primary: "/work".into(),
                folder_identities: Default::default(),
                start: Default::default(),
                folders: vec![],
                pinned: false,
                icon: Default::default(),
            }],
            None,
        ));
        list(&mut ctrl, project, &[]);
        act(&mut ctrl, ThreadAction::Open("source".into()));
        resume(&mut ctrl, parent());
        let query = if slash {
            ctrl.handle_intent(AgentIntent::DraftChanged("/side Why Monday?".into()));
            ctrl.handle_intent(AgentIntent::Enter);
            "why monday"
        } else {
            start(&mut ctrl, Some(quote()));
            "monday"
        };
        assert!(ctrl.state().in_side(), "{project:?}");
        let snapshot = ctrl.render_snapshot();
        let groups = crate::drawer::rows::groups(&snapshot, query);
        let mut drafts = groups.iter().flat_map(|g| g.drafts.iter().map(move |d| (g, *d)));
        let (group, draft) = drafts.next().unwrap_or_else(|| panic!("no draft for {query}"));
        assert!(drafts.next().is_none());
        assert_eq!(group.id, project);
        let model = draft
            .model
            .as_deref()
            .and_then(|m| snapshot.state.offered_model_label(draft.instance.as_deref(), m));
        let row = crate::drawer::rows::draft_row(draft, snapshot.state.instances(), &snapshot.project.saved, model);
        assert_eq!(row.harness.name, "OpenCode", "{project:?}");
        assert_eq!(row.model.as_deref(), Some("example"), "{project:?}");
        assert_eq!(row.has_project, project.is_some());
        assert_eq!(row.project, if project.is_some() { "Books" } else { "No project" });
        assert_eq!(row.notes.as_deref(), Some("Side"));
        assert_eq!(draft.effort.as_deref(), Some("high"));
        assert_eq!(draft.folder(), Some("/work/site"));
        assert_eq!(
            crate::drawer::rows::groups(&snapshot, "/work/site")
                .iter()
                .map(|g| g.drafts.len())
                .sum::<usize>(),
            1
        );
    }
}

#[test]
fn generated_image_launch_feedback_stays_with_the_parent_beside_a_side_draft() {
    use crate::agent::types::ImageLaunch;
    use crowbar_protocol::lever::{GeneratedImageLaunchStatus, GeneratedImageTarget, OpenGeneratedImage};

    let mut ctrl = with_parent(None);
    start(&mut ctrl, None);
    let mut record = parent();
    record["turns"][0]["acts"] = json!([{
        "act":"act-image","kind":"generate_image","title":"Generate image","state":"done",
        "generated_image":{"id":"image-sky","mime_type":"image/png","width":20,"height":10,
            "source":{"provider":"Studio"},"model":"artist","thumbnail_base64":"cG5n"}
    }]);
    receive(
        &mut ctrl,
        json!({"reply":"task-parent","thread":"source","parent":record}),
    );
    let open = |name: &str| {
        ThreadAction::OpenGeneratedImage(OpenGeneratedImage {
            thread: name.into(),
            id: "image-sky".into(),
            target: GeneratedImageTarget::Viewer,
        })
    };
    let other = act(&mut ctrl, open("other"));
    assert!(!has_command(&other, |cmd| matches!(
        cmd,
        AgentCommand::OpenGeneratedImage { .. }
    )));
    let effects = act(&mut ctrl, open("source"));
    let started = effects
        .iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::OpenGeneratedImage { request, started })
                if request.thread == "source" =>
            {
                Some(*started)
            }
            _ => None,
        })
        .unwrap();
    ctrl.handle_event(AgentEvent::GeneratedImageLaunch {
        thread: "source".into(),
        id: "image-sky".into(),
        started,
        status: GeneratedImageLaunchStatus::Missing,
    });
    let snapshot = ctrl.render_snapshot();
    assert_eq!(snapshot.state.thread(), None);
    assert!(snapshot.state.error().is_none());
    let parent = snapshot.parent_state.unwrap();
    let card = parent.turns()[0].acts[0].generated_image.as_ref().unwrap();
    assert_eq!(card.launch, ImageLaunch::Missing);
}

#[test]
fn a_picture_quoted_after_discarding_the_side_draft_in_view_is_refused_without_a_new_draft() {
    use crate::agent::controller::{QuoteInput, StagedImage};
    let mut ctrl = with_parent(None);
    start(&mut ctrl, None);
    let draft = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::DiscardDraft(draft));
    assert!(ctrl.state().in_side());
    assert_eq!(ctrl.state().thread(), None);
    assert_eq!(ctrl.render_snapshot().active_unsent, None);
    let effects = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
        preview: "Monday".into(),
        markdown: "Monday".into(),
        images: vec![StagedImage {
            id: 1,
            mime_type: "image/png".into(),
            width: 4,
            height: 3,
            label: None,
            data_base64: "iVBORw0KGgo=".into(),
            source_path: None,
        }],
        ..QuoteInput::default()
    })));
    assert_eq!(effects, []);
    assert_eq!(ctrl.render_snapshot().active_unsent, None);
    assert_eq!(ctrl.total_staged_quotes(), 0);
}

#[test]
fn only_a_message_box_that_takes_text_alone_refuses_pictures() {
    const TEXT_ONLY: Option<&str> = Some("The message box here takes text only.");
    let mut ctrl = connect(DraftArchive::default());
    assert_eq!(ctrl.pictures_refused_in_view(), None, "a new draft takes them");
    list(&mut ctrl, None, &["aside"]);
    act(&mut ctrl, ThreadAction::Open("source".into()));
    assert_eq!(ctrl.pictures_refused_in_view(), Some("Wait for the thread to load."));
    resume(&mut ctrl, parent());
    assert_eq!(ctrl.pictures_refused_in_view(), None);

    start(&mut ctrl, None);
    assert_eq!(ctrl.pictures_refused_in_view(), TEXT_ONLY);
    let draft = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::DiscardDraft(draft));
    assert_eq!(ctrl.pictures_refused_in_view(), TEXT_ONLY);

    act(&mut ctrl, ThreadAction::Open("aside".into()));
    resume(&mut ctrl, aside("aside"));
    assert_eq!(ctrl.pictures_refused_in_view(), None);
}

fn placed_quote(thread: &str) -> Box<SideQuote> {
    let text = "Which day? Monday, unless the room is taken.";
    let start = text.find("Monday").unwrap();
    let place = crate::agent::quote_place::QuotePlace::record(
        text,
        start..start + "Monday".len(),
        thread,
        Some(crowbar_protocol::lever::ForkPoint {
            turn: 1,
            message: crowbar_protocol::lever::ForkMessage::Reply,
        }),
        "Check dates",
    )
    .unwrap();
    Box::new(SideQuote {
        place: Some(place),
        ..*quote()
    })
}

#[test]
fn a_quote_carried_into_side_or_back_to_the_conversation_names_its_thread_and_message() {
    let mut ctrl = with_parent(None);
    let started = start(&mut ctrl, Some(placed_quote("t-5ce")));
    let staged = &ctrl.render_snapshot().staged_quotes;
    assert_eq!(staged.len(), 1);
    let header = "From thread \"Check dates\" (message: crowbar-thread://t-5ce#turn-1-reply, \
                  text before: \"Which day? \", text after: \", unless the room is taken.\"):";
    assert_eq!(
        crate::agent::controller::compose_message_with_quotes(staged, ""),
        format!("{header}\n> **Monday**")
    );
    let kept = saved(&started);
    let kept_place = kept
        .quotes
        .values()
        .flatten()
        .find_map(|quote| quote.source.as_ref()?.thread.as_ref());
    assert_eq!(kept_place.map(|place| place.thread.as_str()), Some("t-5ce"));

    let mut ctrl = with_parent(None);
    list(&mut ctrl, None, &["one"]);
    act(&mut ctrl, ThreadAction::Open("one".into()));
    resume(&mut ctrl, aside("one"));
    act(
        &mut ctrl,
        ThreadAction::AddToConversation {
            thread: "one".into(),
            quote: placed_quote("t-0e"),
        },
    );
    assert_eq!(ctrl.state().thread(), Some("source"));
    let staged = &ctrl.render_snapshot().staged_quotes;
    assert!(
        crate::agent::controller::compose_message_with_quotes(staged, "")
            .starts_with("From thread \"Check dates\" (message: crowbar-thread://t-0e#turn-1-reply, ")
    );
}

#[test]
fn quotes_in_a_draft_saved_before_thread_places_load_and_send() {
    let mut archive = serde_json::to_value(DraftArchive::default()).unwrap();
    archive["quotes"] = json!({"source": [
        {"id": 3, "preview": "Monday", "markdown": "**Monday**", "is_code": false, "code_language": null,
         "comment": "Why?", "source": null, "images": []},
        {"id": 4, "preview": "cargo test", "markdown": "cargo test", "is_code": false, "code_language": null,
         "comment": "", "images": [],
         "source": {"app_id": "foot", "title": "Terminal", "workspace": 1, "url": null, "file_path": null,
                    "line_start": null, "line_end": null, "page": null, "from_clipboard": false}}
    ]});
    archive["last_quote"] = json!(4);
    let archive: DraftArchive = serde_json::from_value(archive).unwrap();
    let mut ctrl = connect(archive);
    list(&mut ctrl, None, &[]);
    act(&mut ctrl, ThreadAction::Open("source".into()));
    let mut record = parent();
    record["working"] = json!(false);
    record["turns"][1]["state"] = json!("done");
    resume(&mut ctrl, record);
    let staged = ctrl.render_snapshot().staged_quotes;
    assert_eq!(staged.len(), 2);
    assert!(
        staged
            .iter()
            .all(|quote| quote.source.as_ref().is_none_or(|s| s.thread.is_none()))
    );
    let expected = "> **Monday**\n\nWhy?\n\nFrom Terminal (app_id: foot, workspace: 1):\n> cargo test";
    assert_eq!(
        crate::agent::controller::compose_message_with_quotes(&staged, ""),
        expected
    );
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        sent.iter().any(|e| matches!(e,
            AgentEffect::SendLeverCommand(AgentCommand::Send { text, .. })
            | AgentEffect::ResumeAndSend { command: AgentCommand::Send { text, .. }, .. }
            if text == expected
        )),
        "{sent:?}"
    );
}

#[test]
fn inline_commands_open_an_empty_side_and_keep_the_parent_message() {
    let mut ctrl = with_parent(None);
    ctrl.handle_intent(AgentIntent::DraftAt {
        text: "Keep /sid this".into(),
        caret: Some("Keep /sid".len()),
    });
    let opened = ctrl.handle_intent(AgentIntent::TakeMenuRow);
    no_turn(&opened);
    assert_eq!(ctrl.state().side_parent(), Some("source"));
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("source"), Some("Keep  this"));
}

#[test]
fn inline_commands_inside_a_side_question_stay_in_the_question() {
    let mut ctrl = with_parent(None);
    ctrl.handle_intent(AgentIntent::DraftChanged("/side What does /stop".into()));
    assert!(ctrl.menu().unwrap().enter_sends);
    let opened = ctrl.handle_intent(AgentIntent::Enter);
    no_turn(&opened);
    assert_eq!(ctrl.state().side_parent(), Some("source"));
    assert_eq!(ctrl.current_draft(), "What does /stop");
}

#[test]
fn private_draft_stopping_a_parent_clears_its_working_side_before_confirmation() {
    use crate::agent::controller::DraftIntake;
    use crowbar_protocol::lever::SecretValue;
    let mut ctrl = with_parent(None);
    list(&mut ctrl, None, &["one"]);
    act(&mut ctrl, ThreadAction::Open("one".into()));
    let mut child = aside("one");
    child["mode"] = json!("ask-first");
    resume(&mut ctrl, child);
    receive(
        &mut ctrl,
        json!({"reply":"task-parent","thread":"source","parent":parent()}),
    );
    let stage = |ctrl: &mut AgentController, value: &str| {
        ctrl.handle_intent(AgentIntent::StageSecrets(
            [("Service".into(), SecretValue::new(value))].into(),
        ));
        assert_eq!(ctrl.staged_secrets().len(), 1);
        assert!(!ctrl.staged_secrets()[0].missing);
    };
    stage(&mut ctrl, "first-example");
    let stale = [
        DraftIntake::PasteText,
        DraftIntake::SecretForm,
        DraftIntake::PrivatePaste,
    ]
    .map(|kind| ctrl.track_intake("one", kind));
    assert!(stale.iter().all(|pending| ctrl.accepts_input(pending)));
    let stop = ctrl.handle_intent(AgentIntent::StopParent {
        child: "one".into(),
        parent: "source".into(),
    });
    assert!(has_command(&stop, |cmd| matches!(cmd,
        AgentCommand::Stop { thread, turn: None } if thread == "source"
    )));
    assert!(ctrl.staged_secrets()[0].missing);
    assert!(stale.iter().all(|pending| !ctrl.accepts_input(pending)));
    stage(&mut ctrl, "fresh-example");
    let fresh = ctrl.track_intake("one", DraftIntake::SecretForm);
    ctrl.handle_event(AgentEvent::Stopped {
        thread: "one".into(),
        turn: 1,
    });
    assert!(!ctrl.staged_secrets()[0].missing);
    assert!(ctrl.accepts_input(&fresh));
}
