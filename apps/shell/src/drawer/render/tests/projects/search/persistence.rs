use super::*;

#[gpui::test]
fn activity_moves_the_selected_title_across_pages_without_removing_it(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    let mut rows: Vec<_> = (1..=11)
        .map(|n| json!({"thread":format!("copy-{n}"), "title":"Draft text","project":"one","cwd":"/studio/Books","started":n,"turns":1}))
        .collect();
    let list = |rows: &[Value]| json!({"event":"threads","threads":rows});
    deliver(&view, win, list(&rows));
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("Draft text");
    deliver(&view, win, results(query(&commands).request, &[]));
    for _ in 0..9 {
        win.simulate_keystrokes("down");
    }
    win.run_until_parked();
    let title = selected(win);
    assert!(title.contains("#10"), "{title}");
    rows[10]["updated"] = json!(1234);
    rows.rotate_right(1);
    deliver(&view, win, list(&rows));
    assert!(!has(win, Role::Status, "That result is no longer available."));
    assert_eq!(selected(win), title);
    assert_eq!(focused(win), "Find work or a command");
    let row = control_bounds(&view, win, "search-thread:copy-10").unwrap();
    assert!(row.top() > px(100.) && row.bottom() < px(760.), "{row:?}");
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1.thread, "copy-10");
    rows.pop();
    deliver(&view, win, list(&rows));
    assert!(has(win, Role::Status, "That result is no longer available."));
    win.simulate_keystrokes("enter");
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
}

#[gpui::test]
fn reconnect_repeats_the_scoped_query_and_cursor_without_a_keystroke(cx: &mut TestAppContext) {
    check_reconnect(cx, false);
}

fn reconnect_before_render(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let mut connected = connected_before_first_model();
            if let AgentEvent::Connected { preserved_thread, .. } = &mut connected {
                *preserved_thread = v.model.read(cx).agent.state().thread().map(str::to_owned);
            }
            for event in [AgentEvent::Disconnected, connected] {
                let effects = v.model.update(cx, |m, _| m.agent.handle_event(event));
                v.apply_effects(effects, Some(w), cx);
            }
            cx.notify();
        });
    });
    win.run_until_parked();
}

#[gpui::test]
fn reconnect_before_the_next_frame_discards_the_pending_scan(cx: &mut TestAppContext) {
    check_reconnect(cx, true);
}

fn check_reconnect(cx: &mut TestAppContext, same_frame: bool) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k tab");
    win.simulate_input("heron");
    let first = query(&commands);
    let mut page = results(first.request, &[old()]);
    page["page"]["next"] = json!({"record":8,"part":1});
    deliver(&view, win, page);
    win.simulate_keystrokes("down enter");
    let pending = query(&commands);
    assert!(pending.cursor.is_some());
    if same_frame {
        reconnect_before_render(&view, win);
    } else {
        deliver_event(&view, win, AgentEvent::Disconnected);
        assert!(has(
            win,
            Role::Status,
            "Saved messages are unavailable on this machine."
        ));
        deliver_event(&view, win, connected_before_first_model());
    }
    deliver(&view, win, threads());
    let repeated = query(&commands);
    assert_ne!(repeated.request, pending.request);
    assert_eq!(repeated.project.as_deref(), Some("one"));
    assert_eq!(repeated.cursor, pending.cursor);
    assert_eq!(repeated.text, "heron");
    deliver(&view, win, results(pending.request, &[]));
    assert!(has(win, Role::Status, "Searching saved messages…"));
    deliver(&view, win, results(repeated.request, &[old()]));
    assert_eq!(focused(win), "Find work or a command");
    assert!(selected(win).contains(EXCERPT));
    assert!(!has(
        win,
        Role::Status,
        "Saved messages are unavailable on this machine."
    ));
    win.simulate_keystrokes("escape");
    view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
}

#[gpui::test]
fn a_failed_refresh_keeps_the_selected_passage_until_a_read_confirms_it(cx: &mut TestAppContext) {
    for (reconnect, returned) in [(true, true), (true, false), (false, true), (false, false)] {
        let model = model(cx);
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_keystrokes("end shift-left ctrl-k");
        win.simulate_input("blue heron");
        let first = query(&commands);
        deliver(&view, win, results(first.request, &[other(), old()]));
        win.simulate_keystrokes("down");
        win.run_until_parked();
        let saved = selected(win);
        assert!(saved.starts_with(EXCERPT));
        reconnect_before_render(&view, win);
        deliver(&view, win, threads());
        let failed = query(&commands);
        deliver(
            &view,
            win,
            json!({"reply":"history-results","request":failed.request,"page":null}),
        );
        assert!(control_bounds(&view, win, OLD_ROW).is_none());
        assert!(has(
            win,
            Role::Status,
            "Saved messages are unavailable. Press Enter to try again."
        ));
        if reconnect {
            reconnect_before_render(&view, win);
            deliver(&view, win, threads());
        } else {
            win.simulate_keystrokes("enter enter");
            win.run_until_parked();
        }
        let retry = query(&commands);
        assert_eq!(retry.text, first.text);
        assert_ne!(retry.request, failed.request);
        assert!(has(win, Role::Status, "Searching saved messages…"));
        assert!(control_bounds(&view, win, OLD_ROW).is_none());
        let hits = if returned { vec![other(), old()] } else { vec![other()] };
        deliver(&view, win, results(retry.request, &hits));
        assert_eq!(focused(win), "Find work or a command");
        assert_eq!(has(win, Role::Status, "That result is no longer available."), !returned);
        if returned {
            assert_eq!(selected(win), saved);
            win.simulate_keystrokes("enter");
            assert_eq!(serde_json::to_value(open(&commands).1).unwrap(), old()["link"]);
        } else {
            win.simulate_keystrokes("enter");
            assert!(
                !commands
                    .try_iter()
                    .any(|c| matches!(c, AgentCommand::OpenHistory { .. }))
            );
        }
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert_eq!(v.input.read(cx).text(), DRAFT);
            assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
        });
    }
}

#[gpui::test]
fn back_after_reconnect_follows_the_selected_passage_across_new_pages(cx: &mut TestAppContext) {
    for added in [1, 33] {
        let model = model(cx);
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_keystrokes("end shift-left ctrl-k tab");
        win.simulate_input("blue heron");
        let first = query(&commands);
        let page = |request, last: u64| {
            let hits: Vec<_> = (2.max(last.saturating_sub(31))..=last)
                .rev()
                .map(|n| {
                    if n == 2 {
                        old()
                    } else {
                        hit("old", "one", n, &format!("The blue heron {n}"), "blue heron")
                    }
                })
                .collect();
            let mut result = results(request, &hits);
            if last > 33 {
                result["page"]["next"] = json!({"record":last-32,"part":1});
            }
            result
        };
        deliver(&view, win, page(first.request, 33));
        for _ in 0..31 {
            win.simulate_keystrokes("down");
        }
        win.run_until_parked();
        let saved = selected(win);
        assert!(saved.contains(EXCERPT));
        win.simulate_keystrokes("enter");
        let (request, link) = open(&commands);
        deliver(&view, win, old_reply(request));
        reconnect_before_render(&view, win);
        deliver(&view, win, threads());
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        let mut last = 33 + added;
        let mut next = query(&commands);
        assert_eq!(next.cursor, first.cursor);
        while last > 33 {
            deliver(&view, win, page(next.request, last));
            assert!(!has(win, Role::Status, "That result is no longer available."));
            assert!(has(win, Role::Status, "Searching saved messages…"));
            last -= 32;
            next = query(&commands);
            assert_eq!(next.text, first.text);
            assert_eq!(next.project, first.project);
            assert_eq!(
                serde_json::to_value(next.cursor).unwrap(),
                json!({"record":last,"part":1})
            );
        }
        deliver(&view, win, page(next.request, last));
        assert_eq!(focused(win), "Find work or a command");
        assert_eq!(selected(win), saved);
        assert!(control_bounds(&view, win, "search-newer").is_some());
        win.simulate_keystrokes("enter");
        assert_eq!(open(&commands).1, link);
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert_eq!(v.input.read(cx).text(), DRAFT);
            assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
        });
    }
}

#[gpui::test]
fn a_failed_page_retries_the_same_scope_and_cursor_without_switching_to_previous_messages(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k tab");
    win.simulate_input("blue heron");
    let mut page = results(
        query(&commands).request,
        &[hit("old", "one", 9, "blue heron", "blue heron")],
    );
    page["page"]["next"] = json!({"record":8,"part":1});
    deliver(&view, win, page);
    win.simulate_keystrokes("down enter");
    let failed = query(&commands);
    assert!(failed.cursor.is_some());
    deliver(
        &view,
        win,
        json!({"reply":"history-results","request":failed.request,"page":null}),
    );
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let retry = query(&commands);
    assert_eq!(retry.cursor, failed.cursor);
    assert_eq!(retry.project, failed.project);
    assert_eq!(retry.text, failed.text);
    assert_ne!(retry.request, failed.request);
    deliver(&view, win, results(failed.request, &[]));
    assert!(has(win, Role::Status, "Searching saved messages…"));
    deliver(&view, win, results(retry.request, &[old()]));
    assert!(selected(win).starts_with(EXCERPT));
    win.simulate_keystrokes("up enter");
    assert!(query(&commands).cursor.is_none());
}

#[gpui::test]
fn a_busy_drawer_keeps_the_result_until_it_can_be_opened(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("heron");
    deliver(&view, win, results(query(&commands).request, &[old()]));
    win.update(|_, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
            m.agent.handle_event(
                parse_agent_event(&json!({"reply":"resumed","thread":"parent","turns":turns(1,1)})).unwrap(),
            );
            assert!(m.agent.can_open_from_launcher());
            m.agent.handle_intent(AgentIntent::Action(ThreadAction::Archive));
            assert!(!m.agent.can_open_from_launcher());
        });
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(!has(
        win,
        Role::Status,
        "Saved messages are unavailable on this machine."
    ));
    assert!(has(win, Role::Status, "The drawer is busy. Try again in a moment."));
    assert!(selected(win).contains(EXCERPT));
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
    deliver(&view, win, json!({"reply":"kept","thread":"parent"}));
    assert!(!has(win, Role::Status, "The drawer is busy. Try again in a moment."));
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1.thread, "old");
}

#[gpui::test]
fn dismissing_another_palette_inside_a_visit_keeps_back_to_the_original_results(cx: &mut TestAppContext) {
    check_nested_search(cx, false, false);
}

#[gpui::test]
fn back_restarts_a_message_scan_superseded_by_a_nested_search(cx: &mut TestAppContext) {
    check_nested_search(cx, true, false);
}

#[gpui::test]
fn reconnect_refreshes_the_second_search_and_the_suspended_results_on_back(cx: &mut TestAppContext) {
    for pending in [false, true] {
        check_nested_search(cx, pending, true);
    }
}

fn check_nested_search(cx: &mut TestAppContext, pending: bool, reconnect: bool) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("end shift-left ctrl-k tab");
    win.simulate_input(if pending { "Manuscript" } else { "blue heron" });
    let first = query(&commands);
    if !pending {
        deliver(&view, win, results(first.request, &[old()]));
    }
    let title = selected(win);
    win.simulate_keystrokes("enter");
    let (request, link) = open(&commands);
    assert_eq!(link.thread, "old");
    assert_eq!(link.point.is_none(), pending);
    let mut reply = old_reply(request);
    if pending {
        reply["passage"] = Value::Null;
    }
    deliver(&view, win, reply);
    assert!(has(win, Role::Button, "Back to results"));
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("other");
    let nested = query(&commands);
    if reconnect {
        reconnect_before_render(&view, win);
        deliver(&view, win, threads());
        let retry = query(&commands);
        assert_eq!(retry.text, nested.text);
        assert_ne!(retry.request, nested.request);
    }
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(has(win, Role::Button, "Back to results"));
    deliver(&view, win, results(nested.request, &[other()]));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    if pending || reconnect {
        let resumed = query(&commands);
        assert_ne!(resumed.request, first.request);
        assert_eq!(resumed.text, first.text);
        assert_eq!(resumed.project, first.project);
        assert_eq!(resumed.cursor, first.cursor);
        deliver(&view, win, results(first.request, &[]));
        assert!(has(win, Role::Status, "Searching saved messages…"));
        let hit = if pending {
            hit("old", "one", 2, "Read the manuscript.", "manuscript")
        } else {
            old()
        };
        deliver(&view, win, results(resumed.request, &[hit]));
        assert!(!has(win, Role::Status, "Searching saved messages…"));
        assert!(control_bounds(&view, win, OLD_ROW).is_some());
    }
    assert_eq!(focused(win), "Find work or a command");
    assert_eq!(selected(win), title);
    assert!(has(win, Role::Button, "Books · This machine"));
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1, link);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
    });
}

#[gpui::test]
fn a_page_of_invisible_matches_is_skipped_before_and_after_delivery(cx: &mut TestAppContext) {
    for before_delivery in [true, false] {
        for older in [false, true] {
            let model = model(cx);
            let (view, win, commands) = setup(cx, model, 360.);
            win.simulate_keystrokes("ctrl-k");
            win.simulate_input("heron");
            let hits: Vec<_> = (9..=40)
                .rev()
                .map(|n| hit("old", "one", n, &format!("heron {n}"), "heron"))
                .collect();
            let mut page = results(query(&commands).request, &hits);
            let cursor = json!({"record":8,"part":1});
            page["page"]["next"] = cursor.clone();
            let mut rows = threads();
            rows["threads"][1]["archived"] = json!(true);
            if before_delivery {
                deliver(&view, win, rows);
                deliver(&view, win, page);
            } else {
                deliver(&view, win, page);
                assert!(selected(win).contains("heron 40"));
                deliver(&view, win, rows);
            }
            assert!(control_bounds(&view, win, "search-older").is_none());
            let next = query(&commands);
            assert_eq!(serde_json::to_value(next.cursor).unwrap(), cursor);
            let remaining = if older { vec![other()] } else { Vec::new() };
            deliver(&view, win, results(next.request, &remaining));
            assert_eq!(focused(win), "Find work or a command");
            assert!(control_bounds(&view, win, "search-newer").is_none());
            if before_delivery {
                if older {
                    assert!(selected(win).contains("Another blue heron."));
                } else {
                    assert!(has(win, Role::Status, "No matches on this machine"));
                }
            } else {
                assert!(has(win, Role::Status, "That result is no longer available."));
                win.simulate_keystrokes("enter");
                assert!(
                    !commands
                        .try_iter()
                        .any(|c| matches!(c, AgentCommand::OpenHistory { .. }))
                );
                if older {
                    win.simulate_keystrokes("down enter");
                    assert_eq!(open(&commands).1.thread, "route");
                }
            }
        }
    }
}

fn from_thread(cx: &mut TestAppContext, thread: &str) -> Entity<crate::model::Model> {
    let model = model(cx);
    model.update(cx, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open(thread.into())));
        let turns = if thread == "old" { turns(97, 160) } else { turns(1, 1) };
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":thread,
            "cwd":"/studio/Books","turns":turns,"more":thread=="old"}))
            .unwrap(),
        );
        m.agent.handle_intent(AgentIntent::DraftChanged(DRAFT.into()));
    });
    model
}

fn with_waiting_request(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    let mut rows = waiting_threads(false, true);
    rows["threads"]
        .as_array_mut()
        .unwrap()
        .push(threads()["threads"][1].clone());
    deliver(view, win, rows);
}

fn visit_old_reply(view: &Entity<AgentSurface>, win: &mut VisualTestContext, commands: &Receiver<AgentCommand>) {
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("blue heron");
    deliver(view, win, results(query(commands).request, &[old()]));
    win.simulate_keystrokes("enter");
    let (request, link) = open(commands);
    assert_eq!(link.thread, "old");
    deliver(view, win, old_reply(request));
    assert!(has(win, Role::Button, "Back to results"));
}

fn visit_title(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    commands: &Receiver<AgentCommand>,
) -> (HistoryLink, Value) {
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("Manuscript");
    deliver(view, win, results(query(commands).request, &[]));
    win.simulate_keystrokes("enter");
    let (request, link) = open(commands);
    let mut source = json!({"thread":"old","cwd":"/studio/Books","turns":turns(1, 2),"needs_history":true});
    deliver(
        view,
        win,
        json!({"reply":"history-source","request":request,"source":source}),
    );
    no_harness(&commands.try_iter().collect::<Vec<_>>());
    source["reply"] = json!("resumed");
    (link, source)
}

fn load_title(view: &Entity<AgentSurface>, win: &mut VisualTestContext, commands: &Receiver<AgentCommand>) {
    click_drawer_control(view, win, "load-history");
    assert!(
        commands
            .try_iter()
            .any(|cmd| cmd == AgentCommand::LoadHistory("old".into()))
    );
}

#[gpui::test]
fn a_title_visit_explains_a_failed_refresh_and_rechecks_the_result_before_retry(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    let (link, source) = visit_title(&view, win, &commands);
    load_title(&view, win, &commands);
    deliver(&view, win, source);
    assert!(has(
        win,
        Role::Alert,
        "The latest messages are unavailable. Try loading history again."
    ));
    assert!(has(win, Role::Button, "Load history"));
    old_visible(&view, win);
    let mut moved = threads();
    moved["threads"][1]["project"] = json!("two");
    deliver(&view, win, moved);
    assert!(!has(win, Role::Button, "Load history"));
    win.update(|w, cx| {
        view.update(cx, |v, cx| v.action(ThreadAction::LoadHistory(link), w, cx));
    });
    no_harness(&commands.try_iter().collect::<Vec<_>>());
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(focused(win), "Find work or a command");
    assert!(has(win, Role::Status, "That result is no longer available."));
}

fn back_disabled(win: &mut VisualTestContext) -> bool {
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .into_iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Back to results"))
        .unwrap()
        .1
        .is_disabled()
}

#[gpui::test]
fn back_waits_for_a_project_save_after_the_form_closes(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 360.);
    visit_old_reply(&view, win, &commands);
    assert!(!back_disabled(win));
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.action(ThreadAction::AddProject, w, cx);
            v.action(ThreadAction::PickProjectPlace("/studio".into()), w, cx);
            v.dispatch_intent(AgentIntent::ProjectNameChanged("Poems".into()), w, cx);
            v.action(ThreadAction::ConfirmMakeProject, w, cx);
            v.action(ThreadAction::CancelMakeProject, w, cx);
        });
    });
    win.run_until_parked();
    assert!(
        commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenProject { path, .. } if path == "/studio/Poems"))
    );
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.project().saving));
    assert!(back_disabled(win));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
    deliver_event(&view, win, AgentEvent::ProjectSaved(Some("three".into())));
    assert!(!back_disabled(win));
    win.simulate_keystrokes("alt-left");
    assert_eq!(open(&commands).1.thread, "parent");
}

#[gpui::test]
fn back_during_a_title_import_does_not_queue_a_late_return(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 360.);
    let (_, mut source) = visit_title(&view, win, &commands);
    load_title(&view, win, &commands);
    assert!(back_disabled(win));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert!(has(win, Role::Status, "Loading history…"));
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
    source["needs_history"] = json!(false);
    deliver(&view, win, source);
    old_visible(&view, win);
    assert!(!back_disabled(win));
    win.simulate_keystrokes("alt-left");
    assert_eq!(open(&commands).1.thread, "parent");
}

#[gpui::test]
fn a_title_import_supersedes_a_pending_return(cx: &mut TestAppContext) {
    for early in [true, false] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        let (_, mut source) = visit_title(&view, win, &commands);
        win.simulate_keystrokes("alt-left");
        let (request, link) = open(&commands);
        assert_eq!(link.thread, "parent");
        let response = json!({"reply":"history-source","request":request,"source":{
            "thread":"parent","cwd":"/studio/Books","turns":turns(1,1)
        }});
        load_title(&view, win, &commands);
        if early {
            deliver(&view, win, response.clone());
            assert!(has(win, Role::Status, "Loading history…"));
        }
        source["needs_history"] = json!(false);
        deliver(&view, win, source);
        if !early {
            deliver(&view, win, response);
        }
        assert!(has(win, Role::Button, "Back to results"));
        old_visible(&view, win);
        win.simulate_keystrokes("alt-left");
        let (new, destination) = open(&commands);
        assert_ne!(new, request);
        assert_eq!(link, destination);
    }
}

#[gpui::test]
fn a_request_error_on_a_visit_does_not_replace_the_open_passage_with_the_list(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    visit_old_reply(&view, win, &commands);
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"no-thread","request":"gone","message":"This request is unavailable."}),
    );
    view.read_with(win, |v, cx| {
        let state = v.model.read(cx).agent.state();
        assert_eq!(state.thread(), Some("old"));
        assert!(!state.list_view());
    });
    assert!(has(win, Role::Button, "Back to results"));
    old_visible(&view, win);
}

#[gpui::test]
fn a_missing_title_during_import_keeps_the_way_back_to_search(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("end shift-left");
    visit_title(&view, win, &commands);
    load_title(&view, win, &commands);
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"no-thread","message":"This thread no longer exists.","request":"old"}),
    );
    assert!(has(win, Role::Button, "Back to results"));
    let mut rows = threads();
    rows["threads"].as_array_mut().unwrap().remove(1);
    deliver(&view, win, rows);
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(focused(win), "Find work or a command");
    assert!(has(win, Role::Status, "That result is no longer available."));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.input.focus_handle(cx).is_focused(w));
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
    });
    no_harness(&commands.try_iter().collect::<Vec<_>>());
}

#[gpui::test]
fn a_passage_with_a_pending_import_stays_local_after_reconnecting(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("blue heron");
    deliver(&view, win, results(query(&commands).request, &[old()]));
    win.simulate_keystrokes("enter");
    let (request, _) = open(&commands);
    let mut reply = old_reply(request);
    reply["source"]["needs_history"] = json!(true);
    deliver(&view, win, reply.clone());
    assert!(!has(win, Role::Button, "Load history"));
    old_visible(&view, win);
    deliver_event(&view, win, AgentEvent::Disconnected);
    let mut connected = connected_before_first_model();
    let AgentEvent::Connected { resumed, .. } = &mut connected else {
        unreachable!()
    };
    let mut source = reply["source"].take();
    source["reply"] = json!("resumed");
    let AgentEvent::Resumed(thread) = parse_agent_event(&source).unwrap() else {
        unreachable!()
    };
    *resumed = Some(Box::new(thread));
    deliver_event(&view, win, connected);
    deliver(&view, win, threads());
    assert!(!has(win, Role::Button, "Load history"));
    old_visible(&view, win);
    assert!(has(win, Role::Button, "Back to results"));
    no_harness(&commands.try_iter().collect::<Vec<_>>());
}

#[gpui::test]
fn a_title_visit_offers_to_load_missing_or_newer_messages_and_keeps_back(cx: &mut TestAppContext) {
    for saved in [false, true] {
        let model = model(cx);
        let (view, win, commands) = setup(cx, model, 360.);
        let mut rows = threads();
        rows["threads"][1]["turns"] = json!(u64::from(saved));
        deliver(&view, win, rows);
        win.simulate_keystrokes("end shift-left ctrl-k");
        win.simulate_input("Manuscript");
        deliver(&view, win, results(query(&commands).request, &[]));
        let title = selected(win);
        win.simulate_keystrokes("enter");
        let (request, link) = open(&commands);
        assert_eq!(link.thread, "old");
        assert!(link.point.is_none());
        let mut source = json!({"thread":"old","cwd":"/studio/Books","turns":turns(1, u64::from(saved)),
            "needs_history":true, "harness_name":"Example"});
        if saved {
            source["instance"] = json!("next");
            source["session_instance"] = json!("first");
            source["pending_move"] = json!({"from_instance":"first","from_harness_name":"Original",
                "to_instance":"next","to_harness_name":"Example"});
        }
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":request,"source":source}),
        );
        assert!(has(win, Role::Button, "Back to results"));
        assert!(has(win, Role::Button, "Load history"));
        assert!(view.read_with(win, |v, _| {
            crate::drawer::controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|control| control.id == "load-history")
        }));
        assert!(win.debug_bounds("thread-introduction").is_none());
        let status = if saved {
            "Newer messages may be available in Original."
        } else {
            "Messages are still in Example."
        };
        assert!(has(win, Role::Status, status));
        no_harness(&commands.try_iter().collect::<Vec<_>>());
        if saved {
            click_drawer_control(&view, win, "load-history");
        } else {
            for _ in 0..30 {
                if focused(win) == "Load history" {
                    break;
                }
                win.simulate_keystrokes("tab");
                win.run_until_parked();
            }
            assert_eq!(focused(win), "Load history");
            win.simulate_keystrokes("enter");
        }
        win.run_until_parked();
        assert!(has(win, Role::Status, "Loading history…"));
        let sent: Vec<_> = commands.try_iter().collect();
        assert_eq!(
            sent.iter()
                .filter(|c| **c == AgentCommand::LoadHistory("old".into()))
                .count(),
            1
        );
        assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.state().loading()));
        source["turns"] = json!(turns(1, 2));
        source["reply"] = json!("resumed");
        source["needs_history"] = json!(false);
        deliver(&view, win, source);
        assert!(!has(win, Role::Button, "Load history"));
        assert!(!has(win, Role::Status, "Loading history…"));
        assert!(has(win, Role::Button, "Back to results"));
        old_visible(&view, win);
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert_eq!(focused(win), "Find work or a command");
        assert_eq!(selected(win), title);
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(v.input.read(cx).text(), DRAFT);
            assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
        });
    }
}

fn fresh_composer(cx: &mut TestAppContext) -> Entity<crate::model::Model> {
    let model = drawer_test_model(cx);
    model.update(cx, |m, _| {
        m.agent = crate::agent::AgentController::restore(Default::default(), 1);
        let mut connected = connected_before_first_model();
        let AgentEvent::Connected { status, .. } = &mut connected else {
            unreachable!()
        };
        status.harnesses = vec!["Codex".into()];
        status.harness_ids = vec!["work".into()];
        status.models_chosen = true;
        m.agent.handle_event(connected);
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        for message in [search_projects(), threads()] {
            m.agent.handle_event(parse_agent_event(&message).unwrap());
        }
    });
    model
}

#[gpui::test]
fn back_restores_a_new_composers_command_and_selection_without_saving_a_draft(cx: &mut TestAppContext) {
    for (project, change, pick) in [
        (None, None, false),
        (Some("one"), None, false),
        (Some("two"), Some("replaced"), false),
        (Some("two"), Some("moved"), false),
        (Some("two"), Some("removed"), false),
        (Some("two"), Some("replaced"), true),
        (Some("two"), Some("moved"), true),
        (Some("two"), Some("removed"), true),
        (Some("two"), None, true),
    ] {
        let model = model(cx);
        model.update(cx, |m, _| {
            if pick {
                let key = m.agent.current_draft_key();
                m.agent
                    .handle_intent(AgentIntent::Action(ThreadAction::DiscardDraft(key)));
            } else {
                let new = project.map_or(ThreadAction::New, |id| ThreadAction::NewInProject(id.into()));
                m.agent.handle_intent(AgentIntent::Action(new));
            }
            assert_eq!(m.agent.current_draft(), "");
        });
        let (view, win, commands) = setup(cx, model, 360.);
        if pick {
            win.simulate_keystrokes("ctrl-shift-p");
            win.run_until_parked();
            assert!(has(win, Role::TextInput, "Find a project by name or folder"));
            win.simulate_input("Routes");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
        }
        let text = "/review Check the migration plan";
        win.simulate_input(text);
        win.simulate_keystrokes("end shift-left shift-left shift-left shift-left");
        win.run_until_parked();
        let (key, drafts) = view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.current_draft(), text);
            assert_eq!(v.input.read(cx).selection(), (text.len(), text.len() - 4));
            assert_eq!(agent.selected_project(), project);
            assert_eq!(agent.current_draft_key().is_empty(), pick);
            assert!(agent.unsent_drafts().iter().all(|draft| draft.text == DRAFT));
            (agent.current_draft_key(), agent.unsent_drafts().to_vec())
        });
        commands.try_iter().for_each(drop);
        visit_old_reply(&view, win, &commands);
        if let Some(change) = change {
            let mut projects = search_projects();
            match change {
                "removed" => projects["projects"].as_array_mut().unwrap().truncate(1),
                "moved" => projects["projects"][1]["primary"] = json!("/new/walks"),
                _ => projects["projects"][1]["folder_identities"] = json!({"/walks":"different"}),
            }
            deliver(&view, win, projects);
        }
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert_eq!(focused(win), "Find work or a command");
        assert!(selected(win).contains(EXCERPT));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        let warning = "The project folder changed. Choose a destination with Ctrl+Shift+P.";
        assert_eq!(has(win, Role::Alert, warning), change.is_some());
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.current_draft_key(), key);
            assert_eq!(agent.selected_project(), project);
            assert_eq!(agent.current_draft(), text);
            assert_eq!(v.input.read(cx).text(), text);
            assert_eq!(v.input.read(cx).selection(), (text.len(), text.len() - 4));
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(agent.unsent_drafts(), drafts);
        });
        if change.is_some() {
            assert!(has(win, Role::Button, "Choose destination"));
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            view.read_with(win, |v, cx| {
                let agent = &v.model.read(cx).agent;
                assert_eq!(agent.state().cwd(), Some("/walks"));
                assert_eq!(agent.current_draft(), text);
                assert!(!agent.state().sending());
            });
        }
        let sent: Vec<_> = commands.try_iter().collect();
        no_harness(&sent);
        assert!(!sent.iter().any(|cmd| matches!(cmd, AgentCommand::Send { .. })));
        if pick {
            win.simulate_keystrokes("ctrl-a");
            win.simulate_input("New question");
            win.run_until_parked();
            view.read_with(win, |v, cx| {
                let agent = &v.model.read(cx).agent;
                assert!(!agent.current_draft_key().is_empty());
                assert_eq!(agent.unsent_drafts().len(), 1);
                let saved = &agent.unsent_drafts()[0];
                assert_eq!(saved.id, agent.current_draft_key());
                assert_eq!(saved.text, "New question");
                assert_eq!(saved.project.as_ref().unwrap().primary, "/walks");
            });
            assert_eq!(has(win, Role::Alert, warning), change.is_some());
        }
    }
}

fn waiting_question_on_parent() -> (Value, Value) {
    let mut rows = threads();
    let mut parent = request_source("parent")["source"].take();
    let mut waiting = parent["turns"][0].take();
    waiting["turn"] = json!(3);
    parent["turns"] = json!(turns(1, 2));
    parent["turns"].as_array_mut().unwrap().push(waiting);
    let row = &mut rows["threads"][0];
    row["turns"] = json!(3);
    row["working"] = json!(true);
    row["waiting"] = json!(true);
    row["pending"] = json!([
        {"link":{"thread":"parent","turn":3,"request":"same"},"title":"Which part?"}
    ]);
    parent["cwd"] = json!("/studio/Books");
    (rows, parent)
}

fn question_during_draft(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Value {
    let (rows, mut parent) = waiting_question_on_parent();
    deliver(view, win, rows);
    parent["reply"] = json!("resumed");
    deliver(view, win, parent.clone());
    parent.as_object_mut().unwrap().remove("reply");
    parent
}

fn return_to_waiting_parent(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    commands: &Receiver<AgentCommand>,
    parent: Value,
) {
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    let (request, link) = open(commands);
    assert_eq!(link.thread, "parent");
    deliver(
        view,
        win,
        json!({"reply":"history-source","request":request,"source":parent}),
    );
    assert_eq!(focused(win), "Find work or a command");
    assert!(selected(win).contains(EXCERPT));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
}

#[gpui::test]
fn a_question_arriving_during_a_visit_leaves_an_existing_follow_up_in_front(cx: &mut TestAppContext) {
    for cleared in [false, true] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        let (text, selection) = if cleared {
            win.simulate_keystrokes("ctrl-a backspace");
            ("", (0, 0))
        } else {
            win.simulate_keystrokes("end shift-left");
            (DRAFT, (DRAFT.len(), DRAFT.len() - 1))
        };
        win.run_until_parked();
        visit_old_reply(&view, win, &commands);
        let (rows, parent) = waiting_question_on_parent();
        deliver(&view, win, rows);
        return_to_waiting_parent(&view, win, &commands, parent);
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some("parent"));
            assert_eq!(v.input.read(cx).text(), text);
            assert_eq!(v.input.read(cx).selection(), selection);
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(agent.pending_question().is_some(), cleared);
            assert_eq!(agent.pending_ask().unwrap().collapsed, !cleared);
        });
        let mut sent: Vec<_> = commands.try_iter().collect();
        no_harness(&sent);
        if !cleared {
            win.simulate_input("hs");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            assert_eq!(focused(win), "Answer question");
            view.read_with(win, |v, cx| {
                assert_eq!(v.input.read(cx).text(), "Keep the last paragraphs");
            });
        }
        sent.extend(commands.try_iter());
        assert!(!sent.iter().any(|cmd| matches!(
            cmd,
            AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } | AgentCommand::Send { .. }
        )));
    }
}

fn visit_from_question(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    commands: &Receiver<AgentCommand>,
    mut parent: Value,
    state: &str,
) {
    visit_old_reply(view, win, commands);
    if state == "gone" {
        deliver(view, win, threads());
        parent["working"] = json!(false);
        parent["turns"] = json!(turns(1, 3));
    } else if state == "changed" {
        parent["turns"][2]["requests"][0]["questions"][0]["prompt"] = json!("Which page?");
    }
    return_to_waiting_parent(view, win, commands, parent);
}

#[gpui::test]
fn back_restores_answer_focus_only_for_the_same_waiting_question(cx: &mut TestAppContext) {
    for state in ["waiting", "gone", "changed"] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        let parent = question_during_draft(&view, win);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(focused(win), "Answer question");
        visit_from_question(&view, win, &commands, parent, state);
        if state == "waiting" {
            assert_eq!(focused(win), "Answer question");
        } else {
            win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w), "{state}"));
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(v.input.focus_handle(cx).is_focused(w), state == "waiting", "{state}");
            assert_eq!(agent.pending_question().is_some(), state == "waiting");
            assert_eq!(v.input.read(cx).text(), if state == "waiting" { "" } else { DRAFT });
            assert_eq!(agent.draft_for("parent"), Some(DRAFT));
        });
        assert!(!commands.try_iter().any(|cmd| matches!(
            cmd,
            AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } | AgentCommand::Send { .. }
        )));
    }
}

#[gpui::test]
fn search_returns_to_a_partial_answer_only_while_the_same_question_waits(cx: &mut TestAppContext) {
    for state in ["waiting", "gone", "changed"] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        let parent = question_during_draft(&view, win);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(focused(win), "Answer question");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.simulate_input("Tomorrow");
        win.simulate_keystrokes("end shift-left");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(v.input.read(cx).text(), "Tomorrow");
            assert_eq!(v.input.read(cx).selection(), (8, 7));
        });
        visit_from_question(&view, win, &commands, parent, state);
        assert!(request_choices(&commands).is_empty());
        if state == "waiting" {
            win.update(|w, cx| {
                let v = view.read(cx);
                assert!(v.input.focus_handle(cx).is_focused(w));
                assert_eq!(v.input.read(cx).text(), "Tomorrow");
                assert_eq!(v.input.read(cx).selection(), (8, 7));
            });
            win.simulate_input("w morning");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            let sent = request_choices(&commands);
            assert!(
                matches!(sent.as_slice(), [AgentCommand::AnswerQuestion { thread, request, responses }]
                if thread == "parent" && request == "same" && responses["part"] == "Tomorrow morning"),
                "{sent:?}"
            );
        } else {
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            let sent = request_choices(&commands);
            assert!(sent.is_empty(), "{state}: {sent:?}");
            win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w), "{state}"));
        }
        view.read_with(win, |v, cx| {
            assert_eq!(v.model.read(cx).agent.draft_for("parent"), Some(DRAFT));
        });
        assert!(request_choices(&commands).is_empty());
    }
}

fn set_waiting_on_parent(view: &Entity<AgentSurface>, win: &mut VisualTestContext, request: Value) -> Value {
    let mut rows = threads();
    let share = request["kind"] == "clipboard";
    let mut parent = request_source("parent")["source"].take();
    parent["cwd"] = json!("/studio/Books");
    parent["turns"][0]["thoughts"] = json!([{"thought":"plan","text":"Checking the connection","at":0}]);
    rows["threads"][0]["working"] = json!(true);
    rows["threads"][0]["waiting"] = json!(true);
    rows["threads"][0]["pending"] = json!([
        {"link":{"thread":"parent","turn":1,"request":"same","share":share},"title":request["title"]}
    ]);
    let turn = &mut parent["turns"][0];
    if share {
        turn["requests"] = json!([]);
        turn["share_requests"] = json!([request]);
    } else {
        turn["requests"] = json!([request]);
    }
    deliver(view, win, rows);
    parent["reply"] = json!("resumed");
    deliver(view, win, parent.clone());
    parent.as_object_mut().unwrap().remove("reply");
    parent
}

fn request_choices(commands: &Receiver<AgentCommand>) -> Vec<AgentCommand> {
    commands
        .try_iter()
        .filter(|cmd| {
            matches!(
                cmd,
                AgentCommand::Answer { .. }
                    | AgentCommand::AnswerQuestion { .. }
                    | AgentCommand::AnswerShare { .. }
                    | AgentCommand::AnswerSecret { .. }
                    | AgentCommand::Stop { .. }
                    | AgentCommand::StopGroup { .. }
                    | AgentCommand::StopAll
                    | AgentCommand::Send { .. }
            )
        })
        .collect()
}

fn permission_on_parent() -> Value {
    json!({"request":"same","kind":"command","title":"Run the check?","state":"waiting",
           "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]})
}

fn question_on_parent() -> Value {
    json!({"request":"same","kind":"question","title":"Which part?","state":"waiting",
           "answers":[{"answer":"no","name":"Skip"}],"questions":[{"id":"part","prompt":"Which part?"}]})
}

fn focus_working_parent(view: &Entity<AgentSurface>, win: &mut VisualTestContext, control: &str) -> (Value, Value) {
    let mut rows = threads();
    rows["threads"][0]["working"] = json!(true);
    deliver(view, win, rows.clone());
    let mut parent = json!({"reply":"resumed","thread":"parent","working":true,"cwd":"/studio/Books",
        "turns":[{"turn":1,"state":"working","message":"Watch the build","mode":"ask-first"}]});
    if control == "Stop waiting command" {
        parent["turns"][0]["acts"] = json!([{"act":"a","kind":"command","title":"Running tail -f build.log",
            "detail":"First line\nSecond line","state":"working","at":0}]);
    }
    deliver(view, win, parent.clone());
    crate::drawer::render::tests::focus_button(win, control);
    assert_eq!(focused(win), control);
    (parent, rows)
}

fn attach_child(view: &Entity<AgentSurface>, win: &mut VisualTestContext, mut rows: Value, id: &str, turn: u64) {
    rows["threads"].as_array_mut().unwrap().push(
        json!({"thread":id,"turns":turn,"title":"Check the tests","working":true,
        "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"test"}}),
    );
    deliver(view, win, rows);
}

#[gpui::test]
fn stop_keeps_focus_when_the_work_changes_in_place(cx: &mut TestAppContext) {
    for (control, new_turn, label, expected) in [
        (
            "Stop",
            false,
            "Stop all work in this thread and its attached threads",
            None,
        ),
        ("Stop", true, "Stop", Some(2)),
        ("Stop waiting command", false, "Stop waiting command", Some(1)),
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let (mut parent, rows) = focus_working_parent(&view, win, control);
        if new_turn {
            parent["turns"][0]["turn"] = json!(2);
            deliver(&view, win, parent);
        } else {
            attach_child(&view, win, rows, "child", 1);
        }
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert_eq!(focused(win), label);
        assert!(request_choices(&commands).is_empty());
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        assert!(
            matches!(sent.as_slice(), [AgentCommand::Stop {thread, turn}] if thread == "parent" && *turn == expected),
            "{control}: {sent:?}"
        );
        view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
    }
}

#[gpui::test]
fn returning_to_stop_all_checks_which_children_are_still_working(cx: &mut TestAppContext) {
    for (child, turn) in [("child", 1), ("another", 1), ("child", 2)] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let (mut parent, rows) = focus_working_parent(&view, win, "Stop");
        parent.as_object_mut().unwrap().remove("reply");
        attach_child(&view, win, rows.clone(), "child", 1);
        let label = "Stop all work in this thread and its attached threads";
        assert_eq!(focused(win), label);
        visit_old_reply(&view, win, &commands);
        attach_child(&view, win, rows, child, turn);
        return_to_waiting_parent(&view, win, &commands, parent);
        let same = child == "child" && turn == 1;
        assert_eq!(focused(win) == label, same);
        assert!(request_choices(&commands).is_empty());
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        if same {
            assert!(matches!(sent.as_slice(), [AgentCommand::Stop { thread, turn: None }] if thread == "parent"));
        } else {
            assert!(sent.is_empty(), "{child} {turn}: {sent:?}");
        }
        view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
    }
}

#[gpui::test]
fn search_returns_to_stop_in_the_parent_pane_only_for_the_same_attached_work(cx: &mut TestAppContext) {
    for (child, turn) in [("second", 1), ("another", 1), ("second", 2)] {
        let model = from_thread(cx, "parent");
        let side = json!({"thread":"parent","turn":1,"independent":false,"context":"handoff"});
        let rows = |child: &str, turn: u64| {
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Plan","turns":1,"working":true},
                {"thread":"one","title":"First","turns":1,"side":side,"working":true},
                {"thread":child,"title":"Second","turns":turn,"side":side,"working":true}
            ]})
        };
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&rows("second", 1)).unwrap());
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("one".into())));
        });
        let (view, win, commands) = setup(cx, model, 900.);
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"one","working":true,"side":side,
            "turns":[{"turn":1,"state":"working","message":"Which date?"}]}),
        );
        deliver(
            &view,
            win,
            json!({"reply":"task-parent","thread":"parent","parent":{
                "thread":"parent","working":true,"turns":[{"turn":1,"state":"working","message":"When?"}]
            }}),
        );
        let label = "Stop all work in the parent and its attached threads";
        assert!(control_bounds(&view, win, "stop-parent").is_some());
        crate::drawer::render::tests::focus_button(win, label);
        assert_eq!(focused(win), label);
        win.simulate_keystrokes("ctrl-k");
        win.run_until_parked();
        assert_eq!(focused(win), "Find work or a command");
        deliver(&view, win, rows(child, turn));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        let same = child == "second" && turn == 1;
        assert!(request_choices(&commands).is_empty());
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        if same {
            assert!(
                matches!(sent.as_slice(), [AgentCommand::Stop { thread, turn: None }] if thread == "parent"),
                "{sent:?}"
            );
        } else {
            assert!(sent.is_empty(), "{child} {turn}: {sent:?}");
        }
    }
}

#[gpui::test]
fn search_restores_a_list_stop_button_only_for_the_same_work(cx: &mut TestAppContext) {
    for visit in [false, true] {
        check_list_stop_return(cx, visit);
    }
}

fn check_list_stop_return(cx: &mut TestAppContext, visit: bool) {
    for (all, change) in [
        (false, "same"),
        (true, "same"),
        (false, "turn"),
        (true, "turn"),
        (false, "child"),
        (true, "more"),
        (true, "queue"),
        (false, "more"),
        (true, "reordered"),
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let rows = |change: &str| {
            let mut rows = json!({"event":"threads","threads":[
                {"thread":"parent","title":"Plan","turns":if change == "turn" { 2 } else { 1 },"working":true},
                {"thread":"other","title":"Garden","turns":1,"queued":change == "queue","working":change == "more"},
                threads()["threads"][1]
            ]});
            if change == "child" {
                rows["threads"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"thread":"extra","title":"Side","turns":1,
                    "working":true,"side":{"thread":"parent","turn":1,"independent":false,"context":"handoff"}}));
            }
            if change == "reordered" {
                rows["threads"].as_array_mut().unwrap().reverse();
            }
            rows
        };
        deliver(&view, win, rows("same"));
        deliver(
            &view,
            win,
            json!({"event":"activity","working":["parent"],"waiting":[]}),
        );
        win.simulate_keystrokes("ctrl-l");
        win.run_until_parked();
        let label = if all { "Stop all work" } else { "Stop Plan" };
        crate::drawer::render::tests::focus_button(win, label);
        if visit {
            visit_old_reply(&view, win, &commands);
        } else {
            win.simulate_keystrokes("ctrl-k");
            win.run_until_parked();
        }
        deliver(&view, win, rows(change));
        if visit {
            win.simulate_keystrokes("alt-left");
            win.run_until_parked();
            assert!(selected(win).contains(EXCERPT));
        }
        assert_eq!(focused(win), "Find work or a command");
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        let focus = focused(win);
        assert!(request_choices(&commands).is_empty());
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        if matches!(change, "same" | "reordered") || !all && change == "more" {
            assert_eq!(focus, label);
            if all {
                assert!(
                    sent.contains(&AgentCommand::StopAll) && sent.iter().all(|c| *c == AgentCommand::StopAll),
                    "{sent:?}"
                );
            } else {
                assert!(
                    matches!(sent.as_slice(), [AgentCommand::Stop { thread, turn: None }] if thread == "parent"),
                    "{sent:?}"
                );
            }
        } else {
            assert!(sent.is_empty(), "{label} {change}: {sent:?}");
            assert_ne!(focus, label);
        }
    }
}

#[gpui::test]
fn search_restores_stop_only_for_the_same_live_work(cx: &mut TestAppContext) {
    for (control, change) in [
        ("Stop", "same"),
        ("Stop", "done"),
        ("Stop", "another turn"),
        ("Stop", "attached"),
        ("Stop waiting command", "attached"),
        ("Stop waiting command", "same"),
        ("Stop waiting command", "another command"),
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let (mut parent, mut rows) = focus_working_parent(&view, win, control);
        parent.as_object_mut().unwrap().remove("reply");
        visit_old_reply(&view, win, &commands);
        match change {
            "done" => {
                deliver(&view, win, threads());
                parent["working"] = json!(false);
                parent["turns"] = json!(turns(1, 1));
            }
            "another turn" => {
                rows["threads"][0]["turns"] = json!(2);
                deliver(&view, win, rows);
                parent["turns"][0]["turn"] = json!(2);
            }
            "attached" => attach_child(&view, win, rows, "child", 1),
            "another command" => parent["turns"][0]["acts"][0]["act"] = json!("b"),
            _ => {}
        }
        return_to_waiting_parent(&view, win, &commands, parent);
        assert!(request_choices(&commands).is_empty());
        if change == "same" {
            assert_eq!(focused(win), control);
        } else {
            win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w), "{change}"));
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        if change == "same" {
            assert!(matches!(sent.as_slice(), [AgentCommand::Stop {thread, turn: Some(1)}] if thread == "parent"));
        } else {
            assert!(sent.is_empty(), "{change}: {sent:?}");
        }
        view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
    }
}

#[gpui::test]
fn dismissing_search_before_the_return_frame_preserves_the_chosen_control(cx: &mut TestAppContext) {
    for control in [
        "Reject",
        "Decline to answer",
        "Review request",
        "Stop",
        "Request details",
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let question = control == "Decline to answer";
        let mut request = if question {
            win.simulate_keystrokes("ctrl-a backspace");
            win.run_until_parked();
            question_on_parent()
        } else {
            permission_on_parent()
        };
        if control == "Request details" {
            request["detail"] = json!("Read this command before deciding.\n".repeat(90));
        }
        let parent = set_waiting_on_parent(&view, win, request);
        if question {
            win.simulate_input("Tomorrow");
            win.run_until_parked();
        }
        if control == "Request details" {
            crate::drawer::render::tests::asks::focus_request_details(win);
        } else {
            crate::drawer::render::tests::focus_button(win, control);
        }
        visit_old_reply(&view, win, &commands);
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        let (request, link) = open(&commands);
        assert_eq!(link.thread, "parent");
        let event = parse_agent_event(&json!({"reply":"history-source","request":request,"source":parent})).unwrap();
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                let effects = v.model.update(cx, |m, _| m.agent.handle_event(event));
                v.apply_effects(effects, Some(w), cx);
                assert!(v.navigation().search_open());
                v.dismiss_search(w, cx);
                assert!(!v.navigation().search_open());
            });
        });
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert_eq!(focused(win), control);
        assert!(request_choices(&commands).is_empty());
        if control == "Request details" {
            let before = win.debug_bounds("requested-command").unwrap().top();
            win.simulate_keystrokes("pagedown");
            win.run_until_parked();
            assert!(win.debug_bounds("requested-command").unwrap().top() < before);
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        match control {
            "Stop" => {
                assert!(matches!(sent.as_slice(), [AgentCommand::Stop {thread, turn: Some(1)}] if thread == "parent"));
            }
            "Request details" => {
                assert!(sent.is_empty());
                assert_eq!(focused(win), control);
                view.read_with(win, |v, cx| {
                    assert!(!v.model.read(cx).agent.pending_ask().unwrap().collapsed);
                    assert_eq!(v.input.read(cx).text(), DRAFT);
                });
            }
            "Review request" => assert!(sent.is_empty()),
            _ => assert!(
                matches!(sent.as_slice(), [AgentCommand::Answer {thread, request, answer}]
                if thread == "parent" && request == "same" && answer == "no")
            ),
        }
    }
}

#[gpui::test]
fn search_returns_to_scrollable_request_details(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 360.);
    let mut request = permission_on_parent();
    request["detail"] = json!("Read this command before deciding.\n".repeat(90));
    let parent = set_waiting_on_parent(&view, win, request);
    crate::drawer::render::tests::asks::focus_request_details(win);
    visit_old_reply(&view, win, &commands);
    return_to_waiting_parent(&view, win, &commands, parent);
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert_eq!(focused(win), "Request details");
    win.simulate_keystrokes("pagedown space enter");
    win.run_until_parked();
    assert!(request_choices(&commands).is_empty());
    view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
}

#[gpui::test]
fn search_returns_to_the_same_decision_before_enter_acts(cx: &mut TestAppContext) {
    for (control, expected) in [("Reject", "no"), ("Allow once", "once"), ("Decline to answer", "no")] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let question = control == "Decline to answer";
        let request = if question {
            win.simulate_keystrokes("ctrl-a backspace");
            win.run_until_parked();
            question_on_parent()
        } else {
            permission_on_parent()
        };
        let parent = set_waiting_on_parent(&view, win, request);
        if question {
            win.simulate_input("Tomorrow");
            win.run_until_parked();
        }
        crate::drawer::render::tests::focus_button(win, control);
        assert_eq!(focused(win), control);
        assert!(request_choices(&commands).is_empty());
        visit_old_reply(&view, win, &commands);
        return_to_waiting_parent(&view, win, &commands, parent);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        assert_eq!(focused(win), control);
        assert!(request_choices(&commands).is_empty());
        view.read_with(win, |v, cx| {
            assert_eq!(v.input.read(cx).text(), if question { "Tomorrow" } else { DRAFT });
        });
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let sent = request_choices(&commands);
        assert!(
            matches!(sent.as_slice(), [AgentCommand::Answer {thread, request, answer}]
            if thread == "parent" && request == "same" && answer == expected),
            "{control}: {sent:?}"
        );
        if !question {
            view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
        }
    }
}

#[gpui::test]
fn search_discards_the_choice_when_a_permission_changes_or_disappears(cx: &mut TestAppContext) {
    for (control, change) in [
        ("Allow once", "gone"),
        ("Collapse Allow this command?", "gone"),
        ("Review request", "gone"),
        ("Allow once", "changed"),
        ("Collapse Allow this command?", "changed"),
        ("Review request", "changed"),
        ("Review request", "short"),
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        let mut parent = set_waiting_on_parent(&view, win, permission_on_parent());
        crate::drawer::render::tests::focus_button(win, control);
        assert_eq!(focused(win), control);
        assert!(request_choices(&commands).is_empty());
        visit_old_reply(&view, win, &commands);
        let gone = change == "gone";
        if gone {
            deliver(&view, win, threads());
            parent["working"] = json!(false);
            parent["turns"] = json!(turns(1, 1));
        } else if change == "short" {
            win.simulate_resize(size(px(360.), px(490.)));
            win.run_until_parked();
        } else {
            parent["turns"][0]["requests"][0]["detail"] = json!("Run a different check");
        }
        return_to_waiting_parent(&view, win, &commands, parent);
        win.update(|w, cx| {
            let v = view.read(cx);
            if gone {
                assert!(v.focus.is_focused(w), "{control} {change}");
            } else {
                assert!(v.decision_focus().unwrap().heading.is_focused(w), "{control} {change}");
            }
            assert_eq!(v.input.read(cx).text(), DRAFT);
        });
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let ask = v.model.read(cx).agent.pending_ask();
            assert_eq!(ask.map(|a| a.collapsed), (!gone).then_some(true));
            assert_eq!(v.input.read(cx).text(), DRAFT);
        });
        assert!(request_choices(&commands).is_empty(), "{control} {change}");
    }
}

#[gpui::test]
fn search_keeps_a_folded_question_and_its_partial_answer(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 427.);
    win.simulate_keystrokes("ctrl-a backspace");
    win.run_until_parked();
    let parent = set_waiting_on_parent(&view, win, question_on_parent());
    win.simulate_input("Tomorrow");
    win.run_until_parked();
    crate::drawer::render::tests::focus_button(win, "Collapse Question");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(focused(win), "Expand Question");
    assert!(request_choices(&commands).is_empty());
    visit_old_reply(&view, win, &commands);
    return_to_waiting_parent(&view, win, &commands, parent);
    assert_eq!(focused(win), "Expand Question");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(focused(win), "Collapse Question");
    view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), "Tomorrow"));
    assert!(request_choices(&commands).is_empty());
}

#[gpui::test]
fn search_preserves_sharing_choices_and_question_controls_without_activating_them(cx: &mut TestAppContext) {
    for control in [
        "Share once",
        "Not now",
        "Allow in thread",
        "Next",
        "Previous",
        "Submit",
        "Second",
        "Custom answer",
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 427.);
        let share = matches!(control, "Share once" | "Not now" | "Allow in thread");
        let request = if share {
            json!({"request":"same","kind":"clipboard","title":"Share clipboard?","state":"waiting"})
        } else {
            win.simulate_keystrokes("ctrl-a backspace");
            win.run_until_parked();
            let mut question = question_on_parent();
            question["questions"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"order","prompt":"Order?",
                "options":[{"id":"first","label":"First"},{"id":"second","label":"Second"}]}));
            question
        };
        let parent = set_waiting_on_parent(&view, win, request);
        if !share {
            win.simulate_input("Tomorrow");
            win.run_until_parked();
            if control != "Next" {
                win.simulate_keystrokes("enter");
                win.run_until_parked();
                win.simulate_input("Another order");
                win.run_until_parked();
            }
        }
        let notice = "Answers accept text only.";
        if control == "Submit" {
            win.update(|w, cx| {
                view.update(cx, |v, cx| {
                    v.dispatch_intent(AgentIntent::TextInputFailed(notice.into()), w, cx)
                });
            });
            win.run_until_parked();
            assert!(has(win, Role::Status, notice));
        }
        for _ in 0..32 {
            win.simulate_keystrokes("shift-tab");
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            if focused(win) == control {
                break;
            }
        }
        assert_eq!(focused(win), control);
        assert!(request_choices(&commands).is_empty());
        visit_old_reply(&view, win, &commands);
        return_to_waiting_parent(&view, win, &commands, parent);
        assert_eq!(focused(win), control);
        if control == "Submit" {
            assert!(has(win, Role::Status, notice));
        }
        assert!(request_choices(&commands).is_empty());
    }
}

#[gpui::test]
fn back_restores_the_current_request_control_without_restoring_private_input(cx: &mut TestAppContext) {
    for (control, withdrawn) in [
        ("Review request", false),
        ("Decline", false),
        ("Show Code", false),
        ("Code", false),
        ("Code", true),
    ] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 420.);
        let mut parent = set_waiting_on_parent(
            &view,
            win,
            json!({
                "request":"same","kind":"request_secret","title":"Example sign-in","state":"waiting",
                "secret":{"reason":"Connect to the service","expires_at":4102444800_i64,"ttl_seconds":86400,
                    "fields":[{"name":"login","label":"Login","secret":false},{"name":"code","label":"Code"}]}
            }),
        );
        if control == "Code" {
            click_drawer_control(&view, win, "secret-field:same:1");
            win.simulate_input("unfinished-fixture");
            win.run_until_parked();
        } else {
            crate::drawer::render::tests::focus_button(win, control);
        }
        assert_eq!(focused(win), control);
        visit_old_reply(&view, win, &commands);
        if withdrawn {
            deliver(&view, win, threads());
            parent["working"] = json!(false);
            parent["turns"] = json!(turns(1, 1));
        }
        return_to_waiting_parent(&view, win, &commands, parent);
        if withdrawn {
            win.simulate_keystrokes("1 2 3 enter");
            win.run_until_parked();
            win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
        } else {
            assert_eq!(focused(win), control);
            view.read_with(win, |v, cx| {
                let form = v.decision_focus().unwrap().secret.as_ref().unwrap();
                assert!(form.inputs.iter().all(|field| field.read(cx).is_empty()));
            });
        }
        view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
        assert!(
            !commands
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::AnswerSecret { .. } | AgentCommand::Send { .. }))
        );
    }
}

#[gpui::test]
fn back_keeps_a_follow_up_in_front_of_a_question_that_arrived_while_typing(cx: &mut TestAppContext) {
    for (same_thread, clear) in [(false, true), (false, false), (true, true), (true, false)] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        let parent = question_during_draft(&view, win);
        let (text, selection, edited) = if clear {
            win.simulate_keystrokes("ctrl-a backspace");
            ("", (0, 0), "hs")
        } else {
            win.simulate_keystrokes("end shift-left");
            (DRAFT, (DRAFT.len(), DRAFT.len() - 1), "Keep the last paragraphs")
        };
        win.run_until_parked();
        let check = |win: &mut VisualTestContext| {
            win.update(|w, cx| {
                let v = view.read(cx);
                let agent = &v.model.read(cx).agent;
                assert_eq!(agent.state().thread(), Some("parent"));
                assert_eq!(v.input.read(cx).text(), text);
                assert_eq!(v.input.read(cx).selection(), selection);
                assert!(v.input.focus_handle(cx).is_focused(w));
                assert!(agent.pending_ask().unwrap().collapsed);
                assert!(agent.pending_question().is_none());
            });
        };
        check(win);
        if same_thread {
            win.simulate_keystrokes("ctrl-k");
            win.simulate_input("blue heron");
            let entry = hit("parent", "one", 2, EXCERPT, "blue heron");
            deliver(&view, win, results(query(&commands).request, &[entry]));
            win.simulate_keystrokes("enter");
            let (request, link) = open(&commands);
            assert_eq!(link.thread, "parent");
            deliver(
                &view,
                win,
                json!({"reply":"history-source","request":request,"passage":passage(EXCERPT),"source":parent}),
            );
            assert!(has(win, Role::Button, "Back to results"));
            view.read_with(win, |v, cx| {
                let agent = &v.model.read(cx).agent;
                assert!(agent.pending_ask().unwrap().collapsed);
                assert!(agent.pending_question().is_none());
            });
        } else {
            visit_old_reply(&view, win, &commands);
        }
        return_to_waiting_parent(&view, win, &commands, parent);
        check(win);
        let mut sent: Vec<_> = commands.try_iter().collect();
        no_harness(&sent);
        win.simulate_input("hs");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert_eq!(v.input.read(cx).text(), edited);
            assert!(v.model.read(cx).agent.pending_question().is_none());
        });
        sent.extend(commands.try_iter());
        assert!(!sent.iter().any(|cmd| matches!(
            cmd,
            AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } | AgentCommand::Send { .. }
        )));
        click_drawer_control(&view, win, "answer-question");
        win.simulate_input("Second chapter");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let replies: Vec<_> = commands
            .try_iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } | AgentCommand::Send { .. }
                )
            })
            .collect();
        assert!(
            matches!(replies.as_slice(), [AgentCommand::AnswerQuestion { thread, request, responses }]
                if thread == "parent" && request == "same" && responses["part"] == "Second chapter"
            )
        );
    }
}

#[gpui::test]
fn back_returns_to_the_chosen_request_only_while_it_still_waits(cx: &mut TestAppContext) {
    for (listed, recorded) in [(true, true), (false, false), (true, false), (false, true)] {
        let mut reply = request_source("parent");
        let key = reply["link"].clone();
        let mut rows = threads();
        let row = &mut rows["threads"][0];
        row["working"] = json!(true);
        row["waiting"] = json!(true);
        row["pending"] = json!([
            {"link":{"thread":"parent","turn":1,"request":"first"},"title":"Run the check?"},
            {"link":key,"title":"Which part?"}
        ]);
        reply["source"]["turns"][0]["requests"].as_array_mut().unwrap().insert(
            0,
            json!({"request":"first","kind":"command","title":"Run the check?",
                "answers":[{"answer":"once","name":"Allow once"}]}),
        );
        let model = model(cx);
        model.update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&rows).unwrap());
            let action = ThreadAction::OpenRequest(serde_json::from_value(key).unwrap());
            m.agent.handle_intent(AgentIntent::Action(action));
            m.agent.handle_event(parse_agent_event(&reply).unwrap());
            assert_eq!(m.agent.pending_ask().unwrap().link.request, "same");
        });
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_input("Second chapter");
        win.simulate_keystrokes("end shift-left shift-left");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.pending_question().unwrap().custom_answer, "Second chapter");
        });
        commands.try_iter().for_each(drop);
        visit_old_reply(&view, win, &commands);
        if !listed {
            rows["threads"][0]["pending"].as_array_mut().unwrap().pop();
            deliver(&view, win, rows);
        }
        if !recorded {
            reply["source"]["turns"][0]["requests"].as_array_mut().unwrap().pop();
        }
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        let (request, link) = open(&commands);
        assert_eq!(link.thread, "parent");
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":request,"source":reply["source"]}),
        );
        assert_eq!(focused(win), "Find work or a command");
        assert!(selected(win).contains(EXCERPT));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some("parent"));
            let active = agent.pending_ask().unwrap().link;
            if listed && recorded {
                assert_eq!(active.request, "same");
                assert_eq!(agent.pending_question().unwrap().custom_answer, "Second chapter");
                assert_eq!(v.input.read(cx).text(), "Second chapter");
                assert_eq!(v.input.read(cx).selection(), (14, 12));
                assert!(v.input.focus_handle(cx).is_focused(w));
            } else {
                assert_eq!(active.request, "first");
                assert!(agent.pending_question().is_none());
                assert!(v.input.read(cx).text().is_empty());
            }
        });
        let sent: Vec<_> = commands.try_iter().collect();
        no_harness(&sent);
        assert!(
            !sent
                .iter()
                .any(|cmd| matches!(cmd, AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. }))
        );
        if listed && recorded {
            win.simulate_input("er only");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            let sent: Vec<_> = commands.try_iter().collect();
            let answers: Vec<_> = sent
                .iter()
                .filter(|cmd| {
                    matches!(
                        cmd,
                        AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } | AgentCommand::Send { .. }
                    )
                })
                .collect();
            assert!(
                matches!(answers.as_slice(),
                    [AgentCommand::AnswerQuestion { thread, request, responses }]
                    if thread == "parent" && request == "same" && responses["part"] == "Second chapter only"
                ),
                "{sent:?}"
            );
        }
    }
}

#[gpui::test]
fn back_keeps_a_side_question_with_its_original_parent(cx: &mut TestAppContext) {
    use crate::agent::AgentEffect;

    for text in ["", "/review Check the migration plan", "Check the migration plan"] {
        let model = fresh_composer(cx);
        let source = model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
            let parent = json!({"reply":"resumed","thread":"parent","cwd":"/studio/Books",
                "instance":"work","model":"example","effort":"high","turns":turns(1,1)});
            m.agent.handle_event(parse_agent_event(&parent).unwrap());
            m.agent.handle_intent(AgentIntent::DraftChanged(DRAFT.into()));
            m.agent.state().side_source().unwrap()
        });
        let (view, win, commands) = setup(cx, model.clone(), 360.);
        click_drawer_control(&view, win, "side");
        if !text.is_empty() {
            win.simulate_input(text);
            win.simulate_keystrokes("end shift-left shift-left shift-left shift-left");
        }
        win.run_until_parked();
        let (key, drafts, selection) = view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().side_draft(), Some(&source));
            assert_eq!(agent.current_draft(), text);
            (
                agent.current_draft_key(),
                agent.unsent_drafts().to_vec(),
                v.input.read(cx).selection(),
            )
        });
        commands.try_iter().for_each(drop);
        visit_old_reply(&view, win, &commands);
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert_eq!(focused(win), "Find work or a command");
        assert!(selected(win).contains(EXCERPT));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().side_draft(), Some(&source));
            assert_eq!(agent.current_draft_key(), key);
            assert_eq!(agent.current_draft(), text);
            assert_eq!(agent.unsent_drafts(), drafts);
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(v.input.read(cx).selection(), selection);
        });
        no_harness(&commands.try_iter().collect::<Vec<_>>());
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input("Which chapter?");
        win.run_until_parked();
        model.update(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Which chapter?");
            let effects = m.agent.handle_intent(AgentIntent::Enter);
            let key = effects
                .iter()
                .find_map(|effect| match effect {
                    AgentEffect::SaveDrafts(archive) => {
                        assert_eq!(archive.followups["parent"], DRAFT);
                        archive.key().map(str::to_owned)
                    }
                    _ => None,
                })
                .expect("the Side question waits for its draft");
            let effects = m.agent.handle_event(AgentEvent::DraftStorage {
                key: Some(key.clone()),
                saved: true,
            });
            assert!(effects.iter().any(|effect| matches!(effect,
                AgentEffect::SendLeverCommand(AgentCommand::AskSide(ask))
                if ask.source == source && ask.draft_key == key && ask.text == "Which chapter?"
            )));
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::Send { .. })))
            );
        });
    }
}

#[gpui::test]
fn a_second_search_cancels_a_pending_return_to_the_original_thread(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("end shift-left");
    visit_old_reply(&view, win, &commands);
    win.simulate_keystrokes("alt-left");
    let (first, link) = open(&commands);
    assert_eq!(link.thread, "parent");
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("other");
    let nested = query(&commands);
    deliver(&view, win, results(nested.request, &[other()]));
    win.simulate_keystrokes("escape");
    let reply = |request| {
        json!({"reply":"history-source","request":request,"source":{
            "thread":"parent","cwd":"/studio/Books","turns":turns(1,1)
        }})
    };
    deliver(&view, win, reply(first));
    assert!(has(win, Role::Button, "Back to results"));
    old_visible(&view, win);
    win.simulate_keystrokes("alt-left");
    let (current, destination) = open(&commands);
    assert_eq!(destination, link);
    assert_ne!(first, current);
    deliver(&view, win, reply(current));
    assert_eq!(focused(win), "Find work or a command");
    assert!(selected(win).contains(EXCERPT));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("parent"));
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
    });
    no_harness(&commands.try_iter().collect::<Vec<_>>());
}

#[gpui::test]
fn back_follows_the_original_thread_if_it_moves_while_its_reply_is_in_flight(cx: &mut TestAppContext) {
    let original = json!({"thread":"parent","cwd":"/studio/Books","turns":turns(1,1)});
    for stale in [Value::Null, original] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_keystrokes("end shift-left");
        visit_old_reply(&view, win, &commands);
        win.simulate_keystrokes("alt-left");
        let (request, link) = open(&commands);
        assert_eq!(link.thread, "parent");
        assert_eq!(link.project.as_deref(), Some("one"));
        let mut rows = threads();
        rows["threads"][0]["project"] = json!("two");
        rows["threads"][0]["cwd"] = json!("/walks");
        deliver(&view, win, rows);
        let late = json!({"reply":"history-source","request":request,"source":stale});
        deliver(&view, win, late.clone());
        let (retry, current) = open(&commands);
        assert_ne!(request, retry);
        assert_eq!(
            current,
            HistoryLink {
                project: Some("two".into()),
                ..link
            }
        );
        deliver(&view, win, late);
        assert!(has(win, Role::Button, "Back to results"));
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":retry,
                "source":{"thread":"parent","cwd":"/walks","turns":turns(1,1)}}),
        );
        assert_eq!(focused(win), "Find work or a command");
        assert!(selected(win).contains(EXCERPT));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some("parent"));
            assert_eq!(agent.selected_project(), Some("two"));
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(v.input.read(cx).text(), DRAFT);
            assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
        });
        no_harness(&commands.try_iter().collect::<Vec<_>>());
    }
}

#[gpui::test]
fn a_draft_on_the_thread_restored_by_back_never_turns_into_a_new_conversation(cx: &mut TestAppContext) {
    for outcome in ["moved", "preserved", "missing"] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_keystrokes("end shift-left");
        visit_old_reply(&view, win, &commands);
        win.simulate_keystrokes("alt-left");
        let (request, link) = open(&commands);
        assert_eq!(link.thread, "parent");
        let original = json!({"thread":"parent","cwd":"/studio/Books","turns":turns(1,1)});
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":request,"source":original}),
        );
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        no_harness(&commands.try_iter().collect::<Vec<_>>());
        deliver_event(&view, win, AgentEvent::Disconnected);
        let mut event = connected_before_first_model();
        let AgentEvent::Connected {
            resumed,
            preserved_thread,
            resume_error,
            ..
        } = &mut event
        else {
            unreachable!()
        };
        let mut rows = threads();
        rows["threads"][0]["project"] = json!("two");
        match outcome {
            "moved" => {
                let mut reply = original;
                reply["reply"] = json!("resumed");
                let AgentEvent::Resumed(thread) = parse_agent_event(&reply).unwrap() else {
                    unreachable!()
                };
                *resumed = Some(Box::new(thread));
            }
            "preserved" => {
                *preserved_thread = Some("parent".into());
                *resume_error = Some("Could not reopen this thread.".into());
            }
            _ => {
                rows["threads"].as_array_mut().unwrap().remove(0);
            }
        }
        deliver_event(&view, win, event);
        deliver(&view, win, rows);
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            if outcome == "missing" {
                assert!(agent.state().list_view());
                assert!(!v.input.focus_handle(cx).is_focused(w));
            } else {
                assert_eq!(agent.state().thread(), Some("parent"));
                assert_eq!(agent.current_draft(), DRAFT);
                assert!(v.input.focus_handle(cx).is_focused(w));
                assert_eq!(v.input.read(cx).text(), DRAFT);
                assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
            }
        });
    }
}

#[gpui::test]
fn back_while_offline_does_not_leave_an_unsent_open_over_a_refreshed_search(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 360.);
    visit_old_reply(&view, win, &commands);
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let effects = v
                .model
                .update(cx, |m, _| m.agent.handle_event(AgentEvent::Disconnected));
            v.apply_effects(effects, Some(w), cx);
            v.action(ThreadAction::BackFromVisit, w, cx);
            let effects = v
                .model
                .update(cx, |m, _| m.agent.handle_event(connected_before_first_model()));
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    win.run_until_parked();
    deliver(&view, win, threads());
    assert!(has(win, Role::Status, "Searching saved messages…"));
    let scan = query(&commands);
    deliver(&view, win, results(scan.request, &[old()]));
    assert_eq!(focused(win), "Find work or a command");
    assert!(selected(win).starts_with(EXCERPT));
    assert!(!has(win, Role::Status, "Opening thread…"));
}

#[gpui::test]
fn back_to_a_saved_thread_while_offline_keeps_search_over_the_list(cx: &mut TestAppContext) {
    let model = from_thread(cx, "parent");
    let (view, win, commands) = setup(cx, model, 360.);
    visit_old_reply(&view, win, &commands);
    deliver_event(&view, win, AgentEvent::Disconnected);
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert_eq!(focused(win), "Find work or a command");
    assert!(has(
        win,
        Role::Status,
        "Saved messages are unavailable on this machine."
    ));
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.state().list_view()));
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
    deliver_event(&view, win, connected_before_first_model());
    deliver(&view, win, threads());
    let scan = query(&commands);
    assert_eq!(scan.text, "blue heron");
    deliver(&view, win, results(scan.request, &[old()]));
    assert!(selected(win).contains(EXCERPT));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(agent.state().list_view());
    });
}

#[gpui::test]
fn a_search_inside_a_waiting_request_preserves_back_to_the_original_draft(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    with_waiting_request(&view, win);
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, request_source("second"));
    assert!(control_bounds(&view, win, "request-back").is_some());
    let sent: Vec<_> = commands.try_iter().collect();
    assert!(
        sent.iter()
            .any(|command| matches!(command, AgentCommand::OpenRequest(_)))
    );
    visit_old_reply(&view, win, &commands);
    win.simulate_keystrokes("alt-left");
    let (request, link) = open(&commands);
    assert_eq!(link.thread, "second");
    deliver(
        &view,
        win,
        json!({"reply":"history-source","request":request,"source":request_source("second")["source"]}),
    );
    assert!(selected(win).contains(EXCERPT));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(has(win, Role::Button, "Back to where you left off"));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.model.read(cx).agent.state().thread().is_none());
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert!(v.input.focus_handle(cx).is_focused(w));
    });
}

#[gpui::test]
fn a_command_survives_a_project_archive_during_a_search_or_decision_visit(cx: &mut TestAppContext) {
    for decision in [false, true] {
        let model = model(cx);
        model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("two".into())));
        });
        let (view, win, commands) = setup(cx, model, 360.);
        with_waiting_request(&view, win);
        let text = "/review Check the migration plan";
        win.simulate_input(text);
        win.run_until_parked();
        let key = view.read_with(win, |v, cx| v.model.read(cx).agent.current_draft_key());
        commands.try_iter().for_each(drop);
        visit_old_reply(&view, win, &commands);
        if decision {
            win.simulate_keystrokes("ctrl-shift-l");
            deliver(&view, win, request_source("second"));
        }
        let mut archived = search_projects();
        let mut project = archived["projects"].as_array_mut().unwrap().pop().unwrap();
        project["archive"] = json!("archive-two");
        archived["hidden"] = json!([project]);
        deliver(&view, win, archived);
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        if !decision {
            win.simulate_keystrokes("escape");
            win.run_until_parked();
        }
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert!(agent.state().list_view());
            assert!(!agent.render_snapshot().back_from_list);
            assert!(agent.unsent_drafts().iter().all(|draft| draft.text != text));
        });
        deliver(&view, win, search_projects());
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.selected_project(), Some("two"));
            assert_eq!(agent.current_draft_key(), key);
            assert_eq!(v.input.read(cx).text(), text);
            assert!(v.input.focus_handle(cx).is_focused(w));
        });
        let sent = commands.try_iter().collect::<Vec<_>>();
        no_harness(&sent);
        assert!(!sent.iter().any(|cmd| matches!(cmd, AgentCommand::Send { .. })));
    }
}

#[gpui::test]
fn decision_back_preserves_an_unsaved_project_command_behind_search(cx: &mut TestAppContext) {
    for visits in [1, 2] {
        let model = model(cx);
        model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("two".into())));
        });
        let (view, win, commands) = setup(cx, model, 360.);
        with_waiting_request(&view, win);
        let text = "/review Check the migration plan";
        win.simulate_input(text);
        win.run_until_parked();
        let key = view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.current_draft(), text);
            assert!(agent.unsent_drafts().iter().all(|draft| draft.text != text));
            agent.current_draft_key()
        });
        commands.try_iter().for_each(drop);
        for index in 0..visits {
            visit_old_reply(&view, win, &commands);
            if index == 1 {
                let mut projects = search_projects();
                projects["projects"][1]["name"] = "Paths".into();
                deliver(&view, win, projects);
            }
            win.simulate_keystrokes("ctrl-shift-l");
            deliver(&view, win, request_source("second"));
            assert!(has(win, Role::Button, "Back to where you left off"));
        }
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.current_draft(), text);
            assert_eq!(v.input.read(cx).text(), text);
            assert_eq!(agent.current_draft_key(), key);
            assert_eq!(agent.selected_project(), Some("two"));
            assert_eq!(
                agent.state().draft_project().unwrap().name,
                if visits == 1 { "Routes" } else { "Paths" }
            );
            assert!(v.input.focus_handle(cx).is_focused(w));
        });
        no_harness(&commands.try_iter().collect::<Vec<_>>());
    }
}

#[gpui::test]
fn leaving_a_match_to_visit_a_request_retires_back_to_results(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    with_waiting_request(&view, win);
    visit_old_reply(&view, win, &commands);
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, request_source("second"));
    assert!(has(win, Role::Button, "Back to where you left off"));
    deliver_event(
        &view,
        win,
        AgentEvent::Lifecycle {
            thread: "second".into(),
            deleted: true,
            announced: true,
            warning: None,
        },
    );
    assert!(!has(win, Role::Button, "Back to results"));
}

#[gpui::test]
fn a_search_visit_removed_while_offline_keeps_the_query_and_draft_on_reconnect(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("end shift-left");
    visit_old_reply(&view, win, &commands);
    deliver_event(&view, win, AgentEvent::Disconnected);
    deliver_event(&view, win, connected_before_first_model());
    let mut rows = threads();
    rows["threads"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["thread"] != "old");
    deliver(&view, win, rows);
    assert!(has(win, Role::Button, "Back to results"));
    win.simulate_keystrokes("alt-left");
    let refreshed = query(&commands);
    assert_eq!(refreshed.text, "blue heron");
    deliver(&view, win, results(refreshed.request, &[other()]));
    assert_eq!(focused(win), "Find work or a command");
    assert!(has(win, Role::Status, "That result is no longer available."));
    win.simulate_keystrokes("enter");
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
    );
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.input.focus_handle(cx).is_focused(w));
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
    });
}

#[gpui::test]
fn removing_the_visited_match_keeps_back_to_the_other_results(cx: &mut TestAppContext) {
    for deleted in [false, true] {
        for returning in [false, true] {
            let model = from_thread(cx, "parent");
            let (view, win, commands) = setup(cx, model, 360.);
            win.simulate_keystrokes("end shift-left ctrl-k");
            win.simulate_input("blue heron");
            deliver(&view, win, results(query(&commands).request, &[old(), other()]));
            win.simulate_keystrokes("enter");
            let (request, _) = open(&commands);
            deliver(&view, win, old_reply(request));
            assert!(has(win, Role::Button, "Back to results"));
            if returning {
                win.simulate_keystrokes("alt-left");
            }
            deliver_event(
                &view,
                win,
                AgentEvent::Lifecycle {
                    thread: "old".into(),
                    deleted,
                    announced: true,
                    warning: None,
                },
            );
            if !returning {
                assert!(has(win, Role::Button, "Back to results"));
                if deleted {
                    win.simulate_keystrokes("alt-left");
                } else {
                    click_drawer_control(&view, win, "search-back");
                }
            }
            let (request, link) = open(&commands);
            assert_eq!(link.thread, "parent");
            deliver(
                &view,
                win,
                json!({"reply":"history-source","request":request,
                    "source":{"thread":"parent","cwd":"/studio/Books","turns":turns(1,1)}}),
            );
            assert_eq!(focused(win), "Find work or a command");
            assert!(has(win, Role::Status, "That result is no longer available."));
            assert!(control_bounds(&view, win, OLD_ROW).is_none());
            win.simulate_keystrokes("enter");
            assert!(
                !commands
                    .try_iter()
                    .any(|c| matches!(c, AgentCommand::OpenHistory { .. }))
            );
            win.simulate_keystrokes("down");
            win.run_until_parked();
            assert!(selected(win).contains("Another blue heron."));
            win.simulate_keystrokes("escape");
            win.run_until_parked();
            win.update(|w, cx| {
                let v = view.read(cx);
                assert_eq!(v.model.read(cx).agent.state().thread(), Some("parent"));
                assert!(v.input.focus_handle(cx).is_focused(w));
                assert_eq!(v.input.read(cx).text(), DRAFT);
                assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 1));
            });
        }
    }
}

#[gpui::test]
fn returning_after_the_original_thread_disappears_focuses_the_mounted_list(cx: &mut TestAppContext) {
    for (archived, before_back) in [(true, false), (false, false), (true, true), (false, true)] {
        let model = from_thread(cx, "parent");
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_keystrokes("ctrl-k");
        win.simulate_input("heron");
        deliver(&view, win, results(query(&commands).request, &[old()]));
        win.simulate_keystrokes("enter");
        let (request, _) = open(&commands);
        deliver(&view, win, old_reply(request));
        let mut rows = threads();
        if archived {
            rows["threads"][0]["archived"] = json!(true);
        } else {
            rows["threads"].as_array_mut().unwrap().remove(0);
        }
        if before_back {
            deliver(&view, win, rows);
            win.simulate_keystrokes("alt-left");
            win.run_until_parked();
            assert!(
                !commands
                    .try_iter()
                    .any(|cmd| matches!(cmd, AgentCommand::OpenHistory { .. }))
            );
        } else {
            win.simulate_keystrokes("alt-left");
            let (request, link) = open(&commands);
            assert_eq!(link.thread, "parent");
            deliver(&view, win, rows);
            deliver(
                &view,
                win,
                json!({"reply":"history-source","request":request,"source":null}),
            );
        }
        assert_eq!(focused(win), "Find work or a command");
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.model.read(cx).agent.state().list_view());
            assert!(!v.input.focus_handle(cx).is_focused(w));
            assert!(v.focus.contains_focused(w, cx));
        });
        win.simulate_keystrokes("home down");
        win.run_until_parked();
        assert!(!focused(win).is_empty());
    }
}

#[gpui::test]
fn opening_older_work_in_the_current_thread_requests_each_earlier_page_once(cx: &mut TestAppContext) {
    let model = from_thread(cx, "old");
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("heron");
    deliver(&view, win, results(query(&commands).request, &[old()]));
    win.simulate_keystrokes("enter");
    let (request, _) = open(&commands);
    deliver(&view, win, source(request));
    for (first, before) in [(33, 97), (1, 33)] {
        let sent: Vec<_> = commands.try_iter().collect();
        no_harness(&sent);
        assert_eq!(
            sent.iter()
                .filter(|c| matches!(c, AgentCommand::EarlierTurns { .. }))
                .collect::<Vec<_>>(),
            vec![&AgentCommand::EarlierTurns {
                thread: "old".into(),
                before
            }]
        );
        deliver(
            &view,
            win,
            json!({"reply":"turns","thread":"old","turns":turns(first,before-1),"more":first>1}),
        );
    }
    old_visible(&view, win);
    assert!(
        !commands
            .try_iter()
            .any(|c| matches!(c, AgentCommand::EarlierTurns { .. }))
    );
}

#[gpui::test]
fn dismissing_search_from_the_list_filter_returns_to_that_field(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    click_drawer_control(&view, win, "filter");
    win.simulate_input("Manu");
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("heron");
    deliver(&view, win, results(query(&commands).request, &[old()]));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|w, cx| assert!(view.read(cx).filter_input.focus_handle(cx).is_focused(w)));
    win.simulate_input("script");
    view.read_with(win, |v, cx| assert_eq!(v.filter_input.read(cx).text(), "Manuscript"));
}

#[gpui::test]
fn a_reply_missing_the_saved_match_cannot_open_a_different_passage(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("blue heron");
    let hit = old();
    deliver(&view, win, results(query(&commands).request, &[hit]));
    win.simulate_keystrokes("enter");
    let (request, _) = open(&commands);
    let mut reply = source(request);
    reply["passage"] = json!({"text":"The swan.","offset":0,"bytes":9});
    deliver(&view, win, reply);
    assert!(has(win, Role::Status, "That result is no longer available."));
    assert_eq!(focused(win), "Find work or a command");
    assert!(control_bounds(&view, win, OLD_ROW).is_none());
    win.simulate_keystrokes("escape");
    view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).text(), DRAFT));
}
