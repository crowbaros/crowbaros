use super::*;

fn close(agent: &mut AgentController) {
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    assert!(agent.project().goals().is_none());
}

fn failure(request: &str, code: &str) -> AgentEvent {
    parse_agent_event(&json!({"reply":"error","code":code,"request":request,"message":"Check the goal."})).unwrap()
}

fn retry_after_lost_reply(stowed: bool, code: &str) {
    let mut agent = loaded();
    act(&mut agent, GoalAction::Add(2));
    let words = GoalWords {
        text: "Check the grid".into(),
        done_when: "Every square".into(),
        stop_when: "Before printing".into(),
    };
    let original = save(act(&mut agent, GoalAction::Save(words.clone())));
    let goal = json!({"goal":"g-grid","turn":2,"source":ORIGINAL,"text":words.text,
        "done_when":words.done_when,"stop_when":words.stop_when,"revision":1,
        "actor":"drawer","change":"add","state":"open","changed":3});
    let confirm = |agent: &mut AgentController, query: &ProjectGoals| {
        let mut result = page(query, 1);
        result["goals"] = json!([goal]);
        agent.handle_event(parse_agent_event(&result).unwrap());
    };
    close(&mut agent);
    let first = read(act(&mut agent, GoalAction::Open));
    confirm(&mut agent, &first);
    assert_eq!(save(act(&mut agent, GoalAction::Retry)), original);
    if stowed {
        close(&mut agent);
    }
    let effects = agent.handle_event(failure(&original.key, code));
    let lookup = if stowed {
        assert!(effects.is_empty());
        read(act(&mut agent, GoalAction::Open))
    } else {
        read(effects)
    };
    assert_eq!(lookup.source_turn, Some(2));
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    agent.handle_event(failure(lookup.request.as_ref().unwrap(), code));
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    assert!(act(&mut agent, GoalAction::Save(words.clone())).is_empty());
    let fresh = read(act(&mut agent, GoalAction::Reload));
    confirm(&mut agent, &first);
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    confirm(&mut agent, &fresh);
    let panel = agent.project().goals().unwrap();
    assert!(panel.retry && !panel.editing());
    assert!(act(&mut agent, GoalAction::Save(words)).is_empty());
    assert_eq!(save(act(&mut agent, GoalAction::Retry)), original);
    let receipt = json!({"reply":"goal-changed","version":1,"key":original.key,"project":"one",
        "thread":"t-1","replayed":true,"goal":goal});
    let after = read(agent.handle_event(parse_agent_event(&receipt).unwrap()));
    confirm(&mut agent, &after);
    let panel = agent.project().goals().unwrap();
    assert!(!panel.retry && !panel.editing() && !panel.saving());
    assert_eq!(panel.rows.len(), 1);
    assert_eq!(panel.current().unwrap().goal, "g-grid");
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
}

#[test]
fn an_open_retry_keeps_the_original_request_through_an_unreadable_receipt() {
    retry_after_lost_reply(false, "storage-error");
}

#[test]
fn a_stowed_retry_keeps_the_original_request_through_an_unreadable_receipt() {
    retry_after_lost_reply(true, "storage-error");
}

#[test]
fn an_open_retry_keeps_the_same_key_when_the_conversation_is_archived_then_restored() {
    retry_after_lost_reply(false, "project-changed");
}

#[test]
fn a_stowed_retry_keeps_the_same_key_when_the_conversation_is_archived_then_restored() {
    retry_after_lost_reply(true, "project-changed");
}

#[gpui::test]
fn a_retry_shows_the_confirmed_draft_and_clears_the_old_alert_when_sent(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n");
    d.type_draft();
    d.keys("ctrl-enter");
    let original = d
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ChangeGoal(request) => Some(request),
            _ => None,
        })
        .unwrap();
    deliver_event(&d.view, d.win, failure(&original.key, "storage-error"));
    assert!(!has(d.win, Role::Label, "Goal  Compare maps"));
    d.receive(1);
    assert!(has(d.win, Role::Alert, "Check the goal."));
    assert!(has(d.win, Role::Label, "Goal  Compare maps"));
    assert!(has(d.win, Role::Label, "Done when  Every label"));
    assert!(has(d.win, Role::Label, "Stop when  Before printing"));
    assert!(has(d.win, Role::Label, "PgUp/Dn read · Enter retry · Esc close"));
    assert!(!has(d.win, Role::MultilineTextInput, "Goal"));
    d.keys("enter");
    assert!(has(d.win, Role::Status, "Saving goal…"));
    assert!(!has(d.win, Role::Alert, "Check the goal."));
    assert_eq!(d.change(), original.change);
}

#[gpui::test]
fn a_retry_identifies_the_original_transition_after_a_lost_reply(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let request = |d: &Drawer<'_>| {
        d.commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::ChangeGoal(request) => Some(request),
                _ => None,
            })
            .unwrap()
    };
    let refresh = |d: &mut Drawer<'_>, revision: u64, state: &str, change: &str| {
        let query = d
            .commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::ProjectGoals(query) => Some(query),
                _ => None,
            })
            .unwrap();
        let mut result = page(&query, revision);
        result["goals"][1]["state"] = json!(state);
        result["goals"][1]["change"] = json!(change);
        deliver(&d.view, d.win, result);
    };
    d.keys("down");
    for (key, revision, expected, state, change) in [
        ("f", 1, "Finish · g-key · Revision 1", "finished", "finish"),
        ("r", 2, "Reopen · g-key · Revision 2", "open", "reopen"),
        ("s", 3, "Stop · g-key · Revision 3", "stopped", "stop"),
        ("r", 4, "Resume · g-key · Revision 4", "open", "resume"),
    ] {
        d.keys(key);
        let original = request(&d);
        d.click("project-close");
        deliver_event(&d.view, d.win, failure(&original.key, "project-changed"));
        d.keys("ctrl-shift-g");
        assert!(!has(d.win, Role::Label, expected));
        refresh(&mut d, revision + 1, state, change);
        d.keys("up");
        assert!(has(d.win, Role::Label, expected));
        assert!(has(d.win, Role::Label, "Current wording  Use the south key"));
        assert!(has(
            d.win,
            Role::Alert,
            "The conversation was unavailable when Lever checked this save."
        ));
        d.keys("enter");
        assert_eq!(request(&d), original);
        let after = json!({"reply":"goal-changed","version":1,"key":original.key,"project":"one",
            "thread":"t-1","replayed":true,"goal":{"goal":"g-key","revision":revision + 1,
            "state":state,"turn":2,"source":ORIGINAL,
            "text":"Use the south key","actor":"drawer","change":change,
            "changed":3}});
        deliver(&d.view, d.win, after);
        refresh(&mut d, revision + 1, state, change);
    }
}

#[gpui::test]
fn goals_identify_the_thread_stop_separately_from_the_selected_goal(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    deliver(
        &d.view,
        d.win,
        json!({"event":"message","thread":"t-1","turn":3,"text":"Check the map"}),
    );
    d.receive(1);
    assert!(has(d.win, Role::Button, "Stop goal"));
    assert!(has(d.win, Role::Button, "Stop thread"));
    for id in ["stop", "goal-stop"] {
        let bounds = control_bounds(&d.view, d.win, id).unwrap();
        assert!(bounds.left() >= px(0.) && bounds.right() <= px(360.) && bounds.bottom() <= px(720.));
    }
    d.click("stop");
    let sent: Vec<_> = d.commands.try_iter().collect();
    assert!(matches!(sent.as_slice(), [AgentCommand::Stop { thread, turn: Some(3) }] if thread == "t-1"));
}

#[gpui::test]
fn goal_review_drawer_names_the_session_jobs_that_keep_running(cx: &mut TestAppContext) {
    let d = Drawer::open(cx);
    let warning = "Scheduled jobs continue. Stop thread ends them.";
    assert!(!has(d.win, Role::Status, warning));
    for active in [true, false, true] {
        deliver(
            &d.view,
            d.win,
            json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
        );
        let query = d
            .commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::ProjectGoals(query) => Some(query),
                _ => None,
            })
            .unwrap();
        let mut result = page(&query, 1);
        if active {
            result["session_jobs"] = json!(true);
        }
        deliver(&d.view, d.win, result);
        assert_eq!(has(d.win, Role::Status, warning), active);
        assert_eq!(has(d.win, Role::Button, "Stop thread"), active);
        assert!(has(d.win, Role::Button, "Stop goal"));
        d.no_save();
    }
    deliver_event(&d.view, d.win, AgentEvent::Disconnected);
    assert!(!has(d.win, Role::Status, warning));
    assert!(!has(d.win, Role::Button, "Stop thread"));
}

#[gpui::test]
fn goal_review_drawer_can_stop_unmatched_helpers_alongside_a_live_turn(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let notice = "1 helper has no confirmed goal. Stop thread includes it.";
    assert!(!has(d.win, Role::Status, notice));
    deliver(
        &d.view,
        d.win,
        json!({"event":"message","thread":"t-1","turn":3,"text":"Check names"}),
    );
    let query = d
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    let mut result = page(&query, 1);
    result["idle"] = json!(false);
    result["unmatched_helpers"] = json!(1);
    deliver(&d.view, d.win, result);
    assert!(has(d.win, Role::Status, notice));
    assert!(has(d.win, Role::Button, "Stop goal"));
    assert!(has(d.win, Role::Button, "Stop thread"));
    crate::drawer::render::tests::focus_button(d.win, "Stop thread");
    d.keys("enter");
    let sent: Vec<_> = d.commands.try_iter().collect();
    assert!(
        matches!(sent.as_slice(),[AgentCommand::Stop{thread,turn:None}] if thread=="t-1"),
        "{sent:?}"
    );
    deliver_event(&d.view, d.win, AgentEvent::Disconnected);
    assert!(!has(d.win, Role::Status, notice));
}

#[gpui::test]
fn goal_review_drawer_can_stop_the_thread_when_only_scheduled_jobs_remain(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let warning = "Scheduled jobs continue. Stop thread ends them.";
    let wait = json!({"wait":"w-session","thread":"t-1","on":"session","what":"Check the map"});
    for keyboard in [false, true] {
        assert!(!has(d.win, Role::Button, "Stop thread"));
        deliver(&d.view, d.win, json!({"event":"wait","state":"waiting","wait":wait}));
        let query = d
            .commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::ProjectGoals(query) => Some(query),
                _ => None,
            })
            .unwrap();
        let mut result = page(&query, 1);
        result["idle"] = json!(false);
        result["session_jobs"] = json!(true);
        deliver(&d.view, d.win, result);
        assert!(has(d.win, Role::Status, warning));
        assert!(has(d.win, Role::Button, "Stop goal"));
        assert!(has(d.win, Role::Button, "Stop thread"));
        let bounds = control_bounds(&d.view, d.win, "stop").unwrap();
        assert!(bounds.left() >= px(0.) && bounds.right() <= px(360.) && bounds.bottom() <= px(720.));
        if keyboard {
            crate::drawer::render::tests::focus_button(d.win, "Stop thread");
            d.keys("enter");
        } else {
            d.click("stop");
        }
        let sent: Vec<_> = d.commands.try_iter().collect();
        assert!(
            matches!(sent.as_slice(), [AgentCommand::Stop { thread, turn: None }] if thread == "t-1"),
            "{sent:?}"
        );
        deliver(
            &d.view,
            d.win,
            json!({"event":"wait","state":"ended","why":"ended","wait":wait}),
        );
        d.receive(1);
        assert!(!has(d.win, Role::Status, warning));
        assert!(!has(d.win, Role::Button, "Stop thread"));
        assert!(has(d.win, Role::Button, "Stop goal"));
    }
    d.keys("s");
    assert!(matches!(d.change(), GoalChange::Stop {goal, expected_revision: 1} if goal == "g-map"));
}

#[gpui::test]
fn stop_and_resume_show_the_selected_work_while_busy_and_reject_stale_controls(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("down");
    deliver(
        &d.view,
        d.win,
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
    );
    let query = d
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    let mut result = page(&query, 2);
    result["idle"] = json!(false);
    result["goals"][0]["scope"] =
        json!({"queued":3,"groups":0,"working":0,"starting":0,"waits":0,"reports":0,"background":0});
    result["goals"][1]["scope"] =
        json!({"turn":4,"queued":1,"groups":2,"working":3,"starting":1,"waits":2,"reports":1,"background":1});
    deliver(&d.view, d.win, result);
    assert!(has(
        d.win,
        Role::Status,
        "Stop scope · Turn 4 · 1 queued message · 2 task groups · 3 attached tasks · 1 waiting to start · 2 waits · 1 background job · 1 pending report\nOther work continues. Actions may already have taken effect."
    ));
    assert!(has(d.win, Role::Button, "Stop goal"));
    for (id, revision) in [("g-map", 1), ("g-key", 1)] {
        d.intent(AgentIntent::Action(ThreadAction::Goal(GoalAction::Stop(GoalTarget {
            id: id.into(),
            revision,
        }))));
        d.no_save();
    }
    d.keys("f r");
    d.no_save();
    d.click("goal-stop");
    let stopped = d
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ChangeGoal(change) => Some(change),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        stopped.change,
        GoalChange::Stop {
            goal: "g-key".into(),
            expected_revision: 2
        }
    );
    d.keys("s r");
    d.no_save();
    let goal = json!({"goal":"g-key","revision":3,"state":"stopped","turn":2,"source":ORIGINAL,
        "text":"Use the south key","actor":"drawer","change":"stop","changed":3});
    deliver(
        &d.view,
        d.win,
        json!({"reply":"goal-changed","version":1,"key":stopped.key,"project":"one",
        "thread":"t-1","replayed":false,"goal":goal}),
    );
    let query = d
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    let mut result = page(&query, 3);
    result["idle"] = json!(false);
    result["goals"][1] = goal;
    result["goals"][1]["pending_stops"] = json!(["t-reader", "t-index"]);
    deliver(&d.view, d.win, result);
    for thread in ["t-reader", "t-index"] {
        assert!(has(
            d.win,
            Role::Status,
            &format!(
                "Stop is pending on another machine. Run crowbar-agent tasks {thread}. Keep handoffs open for the Agent’s tasks. Otherwise use fleet sync for each task marked “Stop requested”."
            )
        ));
    }
    assert!(has(d.win, Role::Button, "Resume goal"));
    assert!(has(
        d.win,
        Role::Status,
        "Resume allows new work. Nothing restarts. Earlier waits and reports stay held. Check what already took effect."
    ));
    d.keys("s f enter");
    d.no_save();
    d.keys("r");
    assert_eq!(
        d.change(),
        GoalChange::Resume {
            goal: "g-key".into(),
            expected_revision: 3
        }
    );
    d.keys("escape");
    d.win
        .update(|w, cx| assert!(d.view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert_eq!(
        d.view
            .read_with(d.win, |v, cx| v.model.read(cx).agent.current_draft().to_owned()),
        "Conversation draft"
    );
}

#[test]
fn a_list_from_before_a_stowed_failure_cannot_confirm_a_retry() {
    let mut agent = loaded();
    act(&mut agent, GoalAction::Add(2));
    let original = save(act(
        &mut agent,
        GoalAction::Save(GoalWords {
            text: "Check the grid".into(),
            ..Default::default()
        }),
    ));
    close(&mut agent);
    let other = read(act(
        &mut agent,
        GoalAction::Record {
            thread: "t-1".into(),
            turn: 1,
        },
    ));
    agent.handle_event(parse_agent_event(&page(&other, 1)).unwrap());
    let list = read(act(&mut agent, GoalAction::Back));
    agent.handle_event(parse_agent_event(&page(&list, 1)).unwrap());
    agent.handle_event(failure(&original.key, "storage-error"));
    let pending = read(act(&mut agent, GoalAction::Add(2)));
    assert_eq!(pending.source_turn, Some(2));
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    let mut gone = page(&pending, 1);
    gone.as_object_mut().unwrap().remove("source");
    agent.handle_event(parse_agent_event(&gone).unwrap());
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    assert!(agent.project().goals().unwrap().edit.is_none());
}

#[test]
fn a_definitive_refusal_releases_the_editor_after_reconfirmation() {
    for (stowed, code) in [
        (false, "invalid-request"),
        (true, "invalid-request"),
        (false, "refused"),
        (true, "refused"),
    ] {
        let mut agent = loaded();
        act(&mut agent, GoalAction::Add(2));
        let mut words = GoalWords {
            text: "Check the grid".into(),
            ..Default::default()
        };
        let original = save(act(&mut agent, GoalAction::Save(words.clone())));
        if stowed {
            close(&mut agent);
        }
        let effects = agent.handle_event(failure(&original.key, code));
        let query = if stowed {
            read(act(&mut agent, GoalAction::Open))
        } else {
            read(effects)
        };
        assert!(!agent.project().goals().unwrap().editing());
        agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
        let panel = agent.project().goals().unwrap();
        assert!(panel.editing() && !panel.retry);
        assert_eq!(panel.edit.as_ref().unwrap().words, words);
        words.text = "Check the index".into();
        let corrected = save(act(&mut agent, GoalAction::Save(words)));
        assert_ne!(corrected.key, original.key);
    }
}

fn reconnect(d: &mut Drawer<'_>) {
    deliver_event(&d.view, d.win, AgentEvent::Disconnected);
    assert_eq!(d.words(), GoalWords::default());
    let mut connected = connected_before_first_model();
    let AgentEvent::Connected { preserved_thread, .. } = &mut connected else {
        unreachable!()
    };
    *preserved_thread = Some("t-1".into());
    deliver_event(&d.view, d.win, connected);
    assert!(!has(d.win, Role::MultilineTextInput, "Goal"));
    d.receive(1);
}

#[gpui::test]
fn reconnecting_during_a_paste_requires_a_correction_in_that_field(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n");
    let words = d.type_draft();
    d.keys("ctrl-a");
    d.paste(2, Some("A delayed replacement".into()));
    reconnect(&mut d);
    d.complete();
    assert_eq!(d.words(), words);
    d.keys("ctrl-enter");
    d.no_save();
    assert!(has(
        d.win,
        Role::Alert,
        "Paste failed in “Stop when”. Try again or edit that field."
    ));
    d.keys("ctrl-a");
    d.win.simulate_input("Another goal");
    d.keys("tab tab ctrl-enter");
    d.no_save();
    d.keys("ctrl-a");
    d.win.simulate_input("Before binding");
    d.keys("ctrl-enter");
    assert!(matches!(d.change(), GoalChange::Add { text, stop_when: Some(stop), .. }
        if text == "Another goal" && stop == "Before binding"));
}

#[gpui::test]
fn an_oversized_paste_stays_blocked_after_escape_resume_and_reconnect(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("enter");
    let words = d.type_draft();
    d.keys("ctrl-a");
    d.paste(2, Some("é".repeat(MAX_GOAL_BYTES / 2 + 1)));
    d.complete();
    d.keys("escape");
    d.receive(1);
    d.keys("d");
    d.receive(1);
    assert_eq!(d.words(), words);
    d.click("goal-save");
    d.no_save();
    reconnect(&mut d);
    assert_eq!(d.words(), words);
    d.keys("ctrl-enter");
    d.no_save();
    assert!(has(
        d.win,
        Role::Alert,
        "“Stop when” would exceed 4 KB. Paste less or edit that field."
    ));
    d.keys("tab tab ctrl-a");
    d.paste(2, Some("Before binding".into()));
    d.complete();
    d.click("goal-save");
    assert!(matches!(d.change(), GoalChange::Edit { stop_when: Some(stop), .. } if stop == "Before binding"));
}

#[gpui::test]
fn escape_keeps_an_interrupted_paste_even_if_no_words_changed_yet(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("enter ctrl-a");
    d.paste(0, Some("A delayed replacement".into()));
    d.keys("escape");
    d.receive(1);
    assert!(has(d.win, Role::Button, "Resume draft"));
    d.keys("d");
    d.receive(1);
    d.complete();
    assert_eq!(d.words().text, "Check the map");
    d.click("goal-save");
    d.no_save();
    assert!(has(
        d.win,
        Role::Alert,
        "Paste failed in “Goal”. Try again or edit that field."
    ));
    d.keys("alt-c");
    d.receive(1);
    assert!(!has(d.win, Role::Button, "Resume draft"));
    d.keys("enter ctrl-enter");
    assert!(matches!(d.change(), GoalChange::Edit { text, .. } if text == "Check the map"));
}

#[gpui::test]
fn an_unavailable_clipboard_reports_the_field_and_blocks_both_save_paths(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n tab");
    assert!(d.win.read_from_clipboard().is_none());
    d.keys("ctrl-v ctrl-enter");
    d.no_save();
    d.click("goal-save");
    d.no_save();
    assert!(has(
        d.win,
        Role::Alert,
        "Paste failed in “Done when”. Try again or edit that field."
    ));
    d.paste(1, Some("Every square".into()));
    d.complete();
    d.click("goal-save");
    assert!(matches!(d.change(), GoalChange::Add { done_when: Some(done), .. } if done == "Every square"));
}

#[gpui::test]
fn each_unresolved_field_survives_panel_close_until_its_own_successful_edit(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("n");
    d.paste(1, None);
    d.paste(2, None);
    d.complete();
    d.click("project-close");
    d.keys("ctrl-shift-g");
    d.receive(1);
    assert!(has(
        d.win,
        Role::Alert,
        "Paste failed in “Done when”. Try again or edit that field."
    ));
    d.paste(1, Some("Every square".into()));
    d.complete();
    assert!(has(
        d.win,
        Role::Alert,
        "Paste failed in “Stop when”. Try again or edit that field."
    ));
    d.intent(AgentIntent::Action(ThreadAction::Goal(GoalAction::Save(d.words()))));
    d.no_save();
    d.keys("tab tab");
    d.win.simulate_input("Before printing");
    d.keys("ctrl-enter");
    assert!(
        matches!(d.change(), GoalChange::Add { done_when: Some(done), stop_when: Some(stop), .. }
        if done == "Every square" && stop == "Before printing")
    );
}

#[gpui::test]
fn goal_ordering_drawer_stop_thread_targets_the_continuing_message_after_a_report(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    for event in [
        json!({"event":"message","thread":"t-1","turn":3,"text":"Check the map"}),
        json!({"event":"message","thread":"t-1","turn":4,"text":"","origin":"harness"}),
        json!({"event":"done","thread":"t-1","turn":4}),
        json!({"event":"text","thread":"t-1","turn":3,"text":"Comparing."}),
    ] {
        deliver(&d.view, d.win, event);
    }
    d.receive(1);
    assert!(has(d.win, Role::Button, "Stop thread"));
    d.click("stop");
    let sent: Vec<_> = d.commands.try_iter().collect();
    assert!(
        matches!(sent.as_slice(),[AgentCommand::Stop{thread,turn:Some(3)}] if thread=="t-1"),
        "{sent:?}"
    );
}

#[gpui::test]
fn goal_ordering_drawer_names_both_turns_under_one_stop(cx: &mut TestAppContext) {
    let d = Drawer::open(cx);
    deliver(
        &d.view,
        d.win,
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
    );
    let query = d
        .commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    let mut result = page(&query, 1);
    result["idle"] = json!(false);
    result["goals"][0]["scope"] = json!({"turn":4,"waiting_turn":3,"queued":0,"groups":0,
        "working":0,"starting":0,"waits":0,"reports":0,"background":0});
    deliver(&d.view, d.win, result);
    assert!(has(
        d.win,
        Role::Status,
        "Stop scope · Turn 4 · Turn 3 waiting\nOther work continues. Actions may already have taken effect."
    ));
    assert!(has(d.win, Role::Button, "Stop goal"));
}
