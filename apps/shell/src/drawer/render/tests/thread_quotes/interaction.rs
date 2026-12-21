// SPDX-License-Identifier: MIT
use super::super::projects;
use super::*;

fn check_dialog_position(win: &mut VisualTestContext, clear: gpui::Bounds<gpui::Pixels>) {
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let dialog = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Dialog && n.label() == Some("Quote"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(
        dialog.y1 <= f64::from(f32::from(clear.top())) * scale
            || dialog.y0 >= f64::from(f32::from(clear.bottom())) * scale,
        "{clear:?} {dialog:?}"
    );
    assert!(dialog.y0 >= 0. && dialog.y1 <= 960. * scale);
}

#[gpui::test]
fn the_menu_and_comment_leave_a_sent_quotes_source_in_view(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    for (width, title) in [
        (320., "Release plan"),
        (427., "Release plan for the summer ferry schedule and harbor map"),
        (760., "Release plan"),
    ] {
        let sent = format!("{HEADER}\n> the second option\n\nIs this cheaper?");
        let (view, win) = drawer_with(
            cx,
            json!([
                {"turn":1,"message":"Which?","state":"done","answer":ANSWER},
                {"turn":2,"message":sent,"state":"done","answer":"Yes."}
            ]),
        );
        projects::deliver(
            &view,
            win,
            json!({"event":"threads","threads":[{"thread":THREAD,"title":title,"state":"done"}]}),
        );
        win.simulate_resize(size(px(width), px(960.)));
        win.run_until_parked();
        select_in(&view, win, "turn-user-2", "the second option");
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let (source, selected) = view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let scope = frame.scope_segments("turn-user-2");
            assert!(scope[0].display_text.contains(title));
            if title != "Release plan" {
                assert!(scope[0].bounds.size.height > scope[0].layout.line_height());
            }
            (
                scope[0].bounds,
                frame.selection_bounds(v.quotes.selection.as_ref().unwrap()).unwrap(),
            )
        });
        let menu = win.debug_bounds("selection-pill").unwrap();
        assert!(
            menu.bottom() <= source.top() || menu.top() >= selected.bottom(),
            "{width} {menu:?} {source:?} {selected:?}"
        );
        win.update(|w, cx| view.update(cx, |v, cx| assert!(v.open_quote_popover_from_selection(w, cx))));
        win.run_until_parked();
        check_dialog_position(win, source.union(&selected));
    }
}

#[gpui::test]
fn a_wrapped_source_keeps_the_reply_number_with_its_name(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    let title = "Harbor maps and ferry schedules";
    let sent = format!("{HEADER}\n> the second option\n\nIs this cheaper?");
    let (view, win) = drawer_with(
        cx,
        json!([
            {"turn":1,"message":"Which?","state":"done","answer":ANSWER},
            {"turn":2,"message":sent,"state":"done","answer":"Yes."}
        ]),
    );
    projects::deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":THREAD,"title":title,"state":"done"}]}),
    );
    for width in (320..=468).step_by(4) {
        win.simulate_resize(size(px(width as f32), px(960.)));
        win.run_until_parked();
        view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let source = frame.scope_segments("turn-user-2")[0];
            assert!(source.display_text.starts_with(title));
            let reply = source.display_text.rfind("reply").unwrap();
            let end = source.spans[0].label_end.unwrap();
            let lines = crate::drawer::selection::selection_rects(&source.layout, reply..end);
            assert_eq!(lines.len(), 1, "{width} {lines:?}");
        });
    }
}

#[gpui::test]
fn a_comment_leaves_every_line_of_a_wrapped_selection_visible_when_there_is_room(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    let words = "Settings → Default Apps → Web Browser and choose Google Chrome";
    for (width, resized, intro) in [(320., 427., 0), (360., 320., 8), (427., 320., 0)] {
        let answer = format!(
            "{}Yes. Open {words}. Other accounts keep their own settings.",
            "More about the settings.\n\n".repeat(intro)
        );
        let (view, win) = drawer_with(
            cx,
            json!([{"turn":1, "message":"How?", "state":"done", "answer":answer}]),
        );
        win.simulate_resize(size(px(width), px(960.)));
        win.run_until_parked();
        select_in(&view, win, "md-1", words);
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let selected = view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let selected = frame.selection_bounds(v.quotes.selection.as_ref().unwrap()).unwrap();
            assert!(selected.size.height > frame.scope_segments("md-1")[0].layout.line_height());
            selected
        });
        let menu = win.debug_bounds("selection-pill").unwrap();
        assert!(
            menu.bottom() <= selected.top() || menu.top() >= selected.bottom(),
            "{width}: {menu:?} {selected:?}"
        );
        win.update(|w, cx| view.update(cx, |v, cx| assert!(v.open_quote_popover_from_selection(w, cx))));
        for lines in [0, 6] {
            if lines > 0 {
                win.simulate_resize(size(px(resized), px(960.)));
                win.simulate_input(&"Keep this line.\n".repeat(lines));
            }
            win.run_until_parked();
            let selected = view.read_with(win, |v, _| {
                v.quotes
                    .last_frame
                    .borrow()
                    .selection_bounds(v.quotes.selection.as_ref().unwrap())
                    .unwrap()
            });
            check_dialog_position(win, selected);
            assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        }
    }
}

#[gpui::test]
fn a_quote_edit_started_before_the_first_paint_stays_open(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (popped, width) in [(false, 360.), (true, 1024.)] {
        let model = review_drawer(cx);
        let quote = model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                    preview: "a fresh start".into(),
                    markdown: "a fresh start".into(),
                    comment: "Keep".into(),
                    ..Default::default()
                })));
            m.agent.render_snapshot().staged_quotes[0].clone()
        });
        let (view, win) = cx.add_window_view(|w, cx| {
            let mut v = AgentSurface::new(model, "Virtual-1".into(), 0., width, popped, cx);
            v.edit_staged_quote(&quote, w, cx);
            v
        });
        win.simulate_resize(size(px(width), px(760.)));
        win.run_until_parked();
        assert_eq!(view.read_with(win, |v, _| v.quote_editing_id()), Some(quote.id));
        assert!(projects::has(win, Role::Button, "Save"));
        assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        win.simulate_input(" going");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert!(!v.has_quote_popover());
            let snapshot = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snapshot.staged_quotes[0].comment, "Keep going");
            assert_eq!(snapshot.draft, "");
        });
    }
}

#[gpui::test]
fn pressing_reply_text_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    press_during_paste(cx, "reply");
}

#[gpui::test]
fn pressing_a_sent_message_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    press_during_paste(cx, "message");
}

#[gpui::test]
fn pressing_a_thread_link_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    press_during_paste(cx, "thread-link:t-abc");
}

#[gpui::test]
fn pressing_a_sent_source_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    press_during_paste(cx, "thread-link:t-other");
}

#[gpui::test]
fn pressing_a_fork_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    press_during_paste(cx, "fork-child:t-other");
}

#[gpui::test]
fn pressing_a_fork_origin_waits_for_the_comment_paste(cx: &mut TestAppContext) {
    press_during_paste(cx, "fork-origin:t-abc:1");
}

fn press_during_paste(cx: &mut TestAppContext, target: &str) {
    for held in [false, true] {
        let place = other_place("t-other");
        let message = format!("{}\n> other plan\n\nReview this", place.header().unwrap());
        let (view, win) = drawer_with(
            cx,
            json!([{"turn":1, "message":message, "state":"done","ended":1,
                "answer":"Read this first.\n\nSee [the work](crowbar-thread://t-abc)"}]),
        );
        win.simulate_resize(size(px(427.), px(960.)));
        projects::deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":THREAD,"title":"Release plan","state":"done",
                 "fork":{"thread":"t-abc","point":{"turn":1,"message":"reply"}}},
                {"thread":"t-abc","title":"Review the work","state":"done"},
                {"thread":"t-other","title":"Other plan","state":"done",
                 "fork":{"thread":THREAD,"point":{"turn":1,"message":"reply"}}}
            ]}),
        );
        stage(&view, win, place, "other plan");
        let quote = view.read_with(win, |v, cx| {
            v.model.read(cx).agent.render_snapshot().staged_quotes[0].clone()
        });
        win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&quote, w, cx)));
        win.simulate_input("Keep");
        paste_later(&view, win, " this");
        let at = if matches!(target, "reply" | "message") {
            view.read_with(win, |v, _| {
                let frame = v.quotes.last_frame.borrow();
                let (scope, words) = if target == "reply" {
                    ("md-1", "Read")
                } else {
                    ("turn-user-1", "Review")
                };
                let text = frame
                    .scope_segments(scope)
                    .into_iter()
                    .find(|s| s.display_text.starts_with(words))
                    .unwrap();
                crate::drawer::selection::selection_rects(&text.layout, 0..4)[0].center()
            })
        } else {
            projects::control_bounds(&view, win, target)
                .unwrap_or_else(|| panic!("{target}: {:?}", links(win)))
                .center()
        };
        win.simulate_mouse_down(at, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert!(v.pasting_comment(cx), "{target}");
            assert!(!v.is_selecting(), "{target}");
            assert_eq!(v.quote_comment_entity().read(cx).text(), "Keep", "{target}");
        });
        let wait = |win: &mut VisualTestContext| {
            win.executor().advance_clock(std::time::Duration::from_secs(3));
            win.run_until_parked();
        };
        if held {
            wait(win);
        }
        win.simulate_mouse_up(at, gpui::MouseButton::Left, Default::default());
        win.run_until_parked();
        assert!(
            win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)),
            "{target} held={held}"
        );
        if !held {
            wait(win);
        }
        assert!(
            win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)),
            "{target}"
        );
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.state.thread(), Some(THREAD), "{target}");
            assert!(!snap.state.sending());
            assert!(!v.has_quote_popover(), "{target}");
            assert_eq!(snap.staged_quotes[0].comment, "Keep this", "{target}");
        });
        if let Some(thread) = target.split(':').nth(1) {
            click_drawer_control(&view, win, target);
            view.read_with(win, |v, cx| {
                let state = v.model.read(cx).agent.state();
                assert_eq!(state.thread(), Some(thread), "{target}");
            });
        }
    }
}
