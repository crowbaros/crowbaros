use super::review_drawer;
use crate::{agent::wire::parse_agent_event, drawer::AgentSurface};
use gpui::{TestAppContext, px, size};
use serde_json::{Value, json};

fn turns(numbers: std::ops::RangeInclusive<u64>) -> Vec<Value> {
    numbers
        .map(|n| {
            json!({
                "turn":n, "message":format!("Question {n}"), "state":"done",
                "answer":format!("## Answer {n}\n\n{}", "A paragraph with **some emphasis**. ".repeat(10))
            })
        })
        .collect()
}

#[test]
fn messages_and_replies_keep_the_desktop_faces_and_independent_text_sizes() {
    use crate::drawer::style;
    use crowbar_theme::typography::{FontEdits, Size, Weight};

    let (mut cx, model) = super::large_text_drawer(review_drawer);
    let words = "Check `--version`\n\n```sh\nprintf HARBOR\n```";
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"parent","turns":[
                {"turn":1,"state":"done","message":words,"answer":words}
            ]}))
            .unwrap(),
        );
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
    win.simulate_resize(size(px(428.), px(760.)));
    for (words, code, weight, mono_weight) in [
        (Size::Medium, Size::Medium, Weight::Bold, Weight::Semibold),
        (Size::Large, Size::Small, Weight::Semibold, Weight::Regular),
        (Size::Small, Size::Large, Weight::Regular, Weight::Bold),
    ] {
        model.update(win, |m, cx| {
            FontEdits {
                interface_size: Some(words),
                interface_weight: Some(weight),
                monospace_size: Some(code),
                monospace_weight: Some(mono_weight),
                ..Default::default()
            }
            .apply(&mut m.themes.as_mut().unwrap().active.typography);
            cx.notify();
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let p = model.read(cx).palette();
            let face = |choice: crowbar_ui::Typeface| {
                let font = crate::theme::literal_font(choice);
                assert_eq!(font.weight, choice.weight());
                assert_eq!(font.family.as_ref(), choice.family);
                assert_eq!(font.features.is_calt_enabled(), Some(false));
                cx.text_system().resolve_font(&font)
            };
            let prose = face(p.interface);
            let mono = face(p.mono);
            let frame = v.quotes.last_frame.borrow();
            for scope in ["turn-user-1", "md-1"] {
                let pieces = frame.scope_segments(scope);
                assert_eq!(pieces.len(), 2, "{scope}");
                let text = &pieces[0].layout.line_layouts()[0].unwrapped_layout;
                let block = &pieces[1].layout.line_layouts()[0].unwrapped_layout;
                assert_eq!(text.font_size, p.interface.px(style::BODY), "{scope}");
                assert_eq!(block.font_size, p.mono.px(style::SMALL), "{scope}");
                assert_eq!(text.runs.first().unwrap().font_id, prose, "{scope}");
                assert_eq!(text.runs.last().unwrap().font_id, mono, "{scope}");
                assert_eq!(block.runs.first().unwrap().font_id, mono, "{scope}");
            }
        });
    }
}

#[gpui::test]
fn a_long_thread_builds_only_the_turns_around_the_view(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "turns":turns(1..=160)
            }))
            .unwrap(),
        );
        assert_eq!(m.agent.state().turns().len(), 160);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(900.)));
    win.run_until_parked();
    for _ in 0..3 {
        win.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
        view.read_with(win, |v, _| {
            let built = v.scroll.active.built.get();
            assert!((1..=8).contains(&built), "built {built} turns");
            let (_, place) = v.scroll.active.position(true).unwrap();
            assert!(place.turn > 150, "{place:?}");
            assert!(place.at_bottom);
        });
    }
}

fn wheel(view: &gpui::Entity<AgentSurface>, win: &mut gpui::VisualTestContext, up: f32) {
    let position = view.read_with(win, |v, _| v.scroll.active.bounds().center());
    wheel_at(win, position, up);
}

pub(super) fn wheel_at(win: &mut gpui::VisualTestContext, position: gpui::Point<gpui::Pixels>, up: f32) {
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(up))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    win.run_until_parked();
}

fn next_frame(win: &mut gpui::VisualTestContext) {
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
}

#[test]
fn changing_the_text_size_keeps_the_current_passage_or_follows_the_end() {
    use crowbar_theme::typography::{FontEdits, Size};

    for count in [8, 60] {
        let (mut cx, model) = super::large_text_drawer(review_drawer);
        model.update(&mut cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","turns":turns(1..=count)
                }))
                .unwrap(),
            );
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 428., false, cx));
        win.simulate_resize(size(px(428.), px(760.)));
        win.run_until_parked();
        let place =
            |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
        for following in [true, false] {
            if !following {
                wheel(&view, win, 780.);
            }
            for size in [Size::Small, Size::Large] {
                let before = place(win);
                assert_eq!(before.at_bottom, following);
                model.update(win, |m, _| {
                    FontEdits {
                        interface_size: Some(size),
                        ..Default::default()
                    }
                    .apply(&mut m.themes.as_mut().unwrap().active.typography);
                });
                view.update(win, AgentSurface::sync_palette);
                win.run_until_parked();
                let after = place(win);
                assert_eq!(after.at_bottom, following, "{count} turns: {before:?} -> {after:?}");
                if !following {
                    assert_eq!(after.turn, before.turn, "{count} turns: {before:?} -> {after:?}");
                    let expected = before.distance as f32 * after.height as f32 / before.height as f32;
                    assert!(
                        (after.distance as f32 - expected).abs() <= 2.,
                        "{count} turns: {before:?} -> {after:?}"
                    );
                }
                next_frame(win);
                assert_eq!(place(win).turn, after.turn);
                assert_eq!(place(win).distance, after.distance);
            }
        }
    }
}

#[gpui::test]
fn scrolling_a_long_thread_keeps_the_turn_when_earlier_pages_arrive(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","more":true,"turns":turns(31..=60)
            }))
            .unwrap(),
        );
    });
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(800.)));
    win.run_until_parked();
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
    for _ in 0..40 {
        if place(win).turn == 31 {
            break;
        }
        wheel(&view, win, 300.);
    }
    wheel(&view, win, 500.);
    let before = place(win);
    assert_eq!(before.turn, 31);
    assert!(before.distance > 28, "{before:?}");
    let heading = |win: &mut gpui::VisualTestContext| {
        view.read_with(win, |v, _| {
            v.quotes.last_frame.borrow().scope_segments("md-31")[0].bounds.top()
        })
    };
    let y = heading(win);
    super::click_drawer_control(&view, win, "earlier-turns");
    model.update(win, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"turns", "thread":"parent", "turns":turns(1..=30)
            }))
            .unwrap(),
        );
        assert_eq!(m.agent.state().turns().len(), 60);
    });
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    next_frame(win);
    assert!((heading(win) - y).abs() <= px(1.), "{:?} {y:?}", heading(win));
    wheel(&view, win, 150.);
    assert!(place(win).turn < 31);
    let newest = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == "newest")
            .unwrap()
            .1
            .center()
    });
    let anchor = place(win);
    wheel_at(win, newest, 45.);
    assert_ne!(place(win).distance, anchor.distance);
    super::click_drawer_control(&view, win, "newest");
    next_frame(win);
    assert!(place(win).at_bottom);
    assert!(place(win).turn > 50);
}

#[gpui::test]
fn a_docked_answer_keeps_its_lines_as_it_streams_and_finishes(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    let lines = (1..=100).map(|n| format!("Line {n}")).collect::<Vec<_>>().join("\n");
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "working":true,
                "turns":[{"turn":1, "message":"Show the lines", "state":"working", "answer":"Line 1"}]
            }))
            .unwrap(),
        );
    });
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(760.)));
    win.run_until_parked();
    let update = |win: &mut gpui::VisualTestContext, event: Value| {
        win.update(|w, cx| {
            let effects = model.update(cx, |m, _| m.agent.handle_event(parse_agent_event(&event).unwrap()));
            view.update(cx, |v, cx| v.apply_effects(effects, Some(w), cx));
        });
        win.run_until_parked();
        next_frame(win);
    };
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
    let split = lines.find("Line 60").unwrap() + 3;
    for part in [&lines["Line 1".len()..split], &lines[split..]] {
        update(win, json!({"event":"text", "thread":"parent", "turn":1, "text":part}));
        assert!(place(win).at_bottom);
    }
    view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let answer = frame.scope_segments("md-1")[0];
        assert_eq!(answer.display_text, lines);
        assert_eq!(answer.layout.line_layouts().len(), 100);
        assert!(answer.bounds.size.height >= answer.layout.line_height() * 100.);
    });
    wheel(&view, win, 300.);
    let reading = place(win);
    assert!(!reading.at_bottom);
    let more = format!("\n{}\nLast line", "A long line still wraps. ".repeat(20).trim_end());
    for event in [
        json!({"event":"text", "thread":"parent", "turn":1, "text":more}),
        json!({"event":"done", "thread":"parent", "turn":1}),
    ] {
        update(win, event);
        assert_eq!(place(win).distance, reading.distance);
        assert!(!place(win).at_bottom);
        view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let answer = frame.scope_segments("md-1")[0];
            assert_eq!(answer.display_text, format!("{lines}{more}"));
            let layouts = answer.layout.line_layouts();
            assert_eq!(layouts.len(), 102);
            assert!(!layouts[100].wrap_boundaries().is_empty());
            assert!(answer.bounds.size.height > answer.layout.line_height() * 102.);
        });
    }
}

#[gpui::test]
fn growing_a_draft_keeps_the_latest_reply_or_the_passage_being_read(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for count in [1, 60] {
        let model = review_drawer(cx);
        let mut history = turns(1..=count);
        history.last_mut().unwrap()["answer"] = json!("A line in the reply.\n".repeat(90));
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","turns":history
                }))
                .unwrap(),
            );
        });
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(760.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        let place =
            |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
        for following in [true, false] {
            if !following {
                wheel(&view, win, 360.);
            }
            let before = place(win);
            assert_eq!(before.at_bottom, following);
            for draft in ["A pasted line.\n".repeat(32), String::new()] {
                win.update(|_, cx| {
                    view.read(cx)
                        .input
                        .clone()
                        .update(cx, |input, cx| input.set_text(draft, cx));
                });
                win.run_until_parked();
                next_frame(win);
                let after = place(win);
                assert_eq!(after.at_bottom, following, "{count} turns: {before:?} -> {after:?}");
                if !following {
                    assert_eq!(after.distance, before.distance);
                }
                view.read_with(win, |v, _| {
                    assert_eq!(
                        v.frame.borrow().controls.iter().any(|(id, _, _)| id == "newest"),
                        !following
                    );
                });
            }
        }
    }
}

#[gpui::test]
fn adding_material_to_a_draft_preserves_following_during_a_live_reply(cx: &mut TestAppContext) {
    for (count, following) in [(1, true), (1, false), (60, true), (60, false)] {
        let model = review_drawer(cx);
        let mut history = turns(1..=count);
        *history.last_mut().unwrap() = json!({
            "turn":count,"message":"Check the dates","state":"working","answer":"A line in the reply.\n".repeat(90)
        });
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","working":true,"turns":history
                }))
                .unwrap(),
            );
        });
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(760.)));
        win.run_until_parked();
        if !following {
            wheel(&view, win, 360.);
        }
        let place =
            |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
        let before = place(win);
        assert_eq!(before.at_bottom, following);
        let check = |win: &mut gpui::VisualTestContext| {
            let after = place(win);
            assert_eq!(after.at_bottom, following, "{count} turns: {before:?} -> {after:?}");
            if !following {
                assert_eq!((after.turn, after.distance), (before.turn, before.distance));
            }
        };
        win.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.dispatch_intent(
                    crate::agent::AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                        preview: "Thursday".into(),
                        markdown: "Thursday".into(),
                        is_code: false,
                        code_language: None,
                        comment: "Check the date".into(),
                        ..Default::default()
                    })),
                    w,
                    cx,
                );
            });
        });
        win.run_until_parked();
        assert!(win.debug_bounds("staged-material").is_some());
        check(win);
        super::projects::deliver(
            &view,
            win,
            json!({"event":"text","thread":"parent","turn":count,"text":"\nFriday"}),
        );
        next_frame(win);
        check(win);
        assert_eq!(
            super::projects::control_bounds(&view, win, "newest").is_none(),
            following
        );
    }
}

#[gpui::test]
fn reviewing_and_stopping_a_command_keeps_the_live_end_or_the_passage_in_view(cx: &mut TestAppContext) {
    use super::{click_drawer_control, projects::deliver};
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    for (count, following) in [(1, true), (8, true), (8, false), (60, true), (60, false)] {
        for (height, action) in [
            (320., "answer:ask:no"),
            (320., "stop-all"),
            (320., "stop"),
            (448., "stop"),
            (760., "stop"),
        ] {
            let model = review_drawer(cx);
            let mut history = turns(1..=count - 1);
            history.push(json!({"turn":count,"state":"working","message":"Test a command","mode":"ask-first"}));
            model.update(cx, |m, _| {
                m.agent.handle_event(
                    parse_agent_event(&json!({
                        "reply":"resumed","thread":"parent","working":true,"turns":history
                    }))
                    .unwrap(),
                );
            });
            let (view, win) =
                cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
            win.simulate_resize(size(px(340.), px(height)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            win.run_until_parked();
            if !following {
                wheel(&view, win, 815.);
            }
            let place = |win: &mut gpui::VisualTestContext| {
                view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1)
            };
            let before = place(win);
            assert_eq!(before.at_bottom, following);
            let check = |win: &mut gpui::VisualTestContext, stage: &str| {
                next_frame(win);
                let after = place(win);
                assert_eq!(
                    after.at_bottom, following,
                    "{stage} at {height}, {count} turns: {before:?} -> {after:?}"
                );
                if !following {
                    assert_eq!(
                        (after.turn, after.distance),
                        (before.turn, before.distance),
                        "{stage} at {height}, {count} turns"
                    );
                }
            };
            win.simulate_input("/");
            win.run_until_parked();
            deliver(
                &view,
                win,
                json!({"event":"act","thread":"parent","turn":count,"act":"shell","kind":"command",
                "title":"printf HARBOR","detail":"printf HARBOR","state":"working","at":0,"order":1}),
            );
            deliver(
                &view,
                win,
                json!({"event":"request","thread":"parent","turn":count,"request":"ask","act":"shell",
                "kind":"command","title":"Run a command","state":"waiting","detail":"printf HARBOR",
                "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Refuse"}]}),
            );
            win.simulate_keystrokes("escape");
            check(win, "escape");
            win.simulate_input("m");
            win.run_until_parked();
            click_drawer_control(&view, win, "menu-review-request");
            check(win, "review");
            if action == "stop-all" {
                win.update(|w, cx| {
                    view.update(cx, |v, cx| {
                        v.dispatch_intent(crate::agent::AgentIntent::StopAllFromMark, w, cx)
                    });
                });
                win.run_until_parked();
            } else {
                click_drawer_control(&view, win, action);
            }
            check(win, action);
            if action.starts_with("stop") {
                assert!(model.read_with(win, |m, _| m.agent.stopping_threads().contains("parent")));
                deliver(
                    &view,
                    win,
                    json!({"event":"request","thread":"parent","turn":count,
                    "request":"ask","kind":"command","state":"withdrawn"}),
                );
                deliver(&view, win, json!({"event":"stopped","thread":"parent","turn":count}));
                check(win, "stopped");
            } else {
                model.read_with(win, |m, _| {
                    let turn = m.agent.state().turns().last().unwrap();
                    assert_eq!(turn.requests[0].sending.as_deref(), Some("no"));
                });
                deliver(
                    &view,
                    win,
                    json!({"event":"request","thread":"parent","turn":count,
                    "request":"ask","act":"shell","kind":"command","state":"answered","answer":"no"}),
                );
                check(win, "declined");
            }
            assert_eq!(
                super::projects::control_bounds(&view, win, "newest").is_none(),
                following
            );
            assert!(model.read_with(win, |m, _| m.agent.current_draft() == "/m"));
        }
    }
}

#[gpui::test]
fn the_keyboard_can_follow_a_live_or_finished_reply_without_sending_the_draft(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","working":true,
            "turns":[{"turn":1,"state":"working","message":"Check the list","answer":"A line of the list.\n".repeat(80)}]
        })).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(760.)));
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("d r a f t");
    for (label, key) in [("Jump to live reply", "enter"), ("Jump to latest", "space")] {
        wheel(&view, win, 420.);
        if key == "space" {
            win.update(|w, cx| {
                let effects = model.update(cx, |m, _| {
                    m.agent
                        .handle_event(parse_agent_event(&json!({"event":"done","thread":"parent","turn":1})).unwrap())
                });
                view.update(cx, |v, cx| v.apply_effects(effects, Some(w), cx));
            });
        }
        next_frame(win);
        assert!(!view.read_with(win, |v, _| v.scroll.active.near_bottom()));
        win.simulate_keystrokes("shift-tab");
        next_frame(win);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, focused) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(focused.label(), Some(label));
        assert_eq!(focused.role(), gpui::Role::Button);
        super::repeat_and_release(win, key);
        assert!(!view.read_with(win, |v, _| v.scroll.active.near_bottom()));
        super::press_and_hold(win, key);
        next_frame(win);
        win.update(|w, cx| {
            let surface = view.read(cx);
            assert!(surface.scroll.active.near_bottom());
            assert!(surface.input.focus_handle(cx).is_focused(w));
            assert_eq!(surface.input.read(cx).text(), "draft");
            assert!(!surface.model.read(cx).agent.state().sending());
            assert!(!surface.frame.borrow().controls.iter().any(|(id, _, _)| id == "newest"));
        });
    }
}

#[gpui::test]
fn dragging_across_rendered_quotes_and_list_items_copies_both_lines_and_their_formatting(cx: &mut TestAppContext) {
    use crate::drawer::selection::selection_rects;
    use gpui::MouseButton;
    let model = review_drawer(cx);
    let quote = "> **First** line\n> Second line";
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","turns":[{"turn":1,"message":"Quote","state":"done","answer":format!("{quote}\n\n- First item\n  continued")}]
        })).unwrap());
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(760.)));
    win.run_until_parked();
    for (plain, formatted) in [
        ("First line\nSecond line", quote),
        ("First item\ncontinued", "- First item\n  continued"),
    ] {
        let (start, end) = view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let segment = frame
                .scope_segments("md-1")
                .into_iter()
                .find(|s| s.display_text == plain)
                .unwrap();
            assert_eq!(segment.layout.line_layouts().len(), 2);
            let rects = selection_rects(&segment.layout, 0..segment.display_text.len());
            assert_eq!(rects.len(), 2);
            (
                gpui::point(rects[0].left() + px(1.), rects[0].center().y),
                gpui::point(rects[1].right(), rects[1].center().y),
            )
        });
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(end, MouseButton::Left, Default::default());
        win.simulate_mouse_up(end, MouseButton::Left, Default::default());
        win.run_until_parked();
        next_frame(win);
        view.update(win, |v, cx| {
            for (markdown, expected) in [(false, plain), (true, formatted)] {
                assert!(v.copy_text_selection(markdown, cx));
                assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some(expected));
            }
        });
    }
}

#[gpui::test]
fn the_end_of_a_long_thread_follows_streamed_text_only_while_reading_the_end(cx: &mut TestAppContext) {
    use crate::agent::AgentEvent;
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        let mut rows = turns(1..=50);
        rows[49]["state"] = json!("working");
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","working":true,"turns":rows
            }))
            .unwrap(),
        );
    });
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(780.)));
    win.run_until_parked();
    let append = |win: &mut gpui::VisualTestContext| {
        model.update(win, |m, _| {
            m.agent.handle_event(AgentEvent::Text {
                thread: "parent".into(),
                turn: 50,
                text: "\n\nMore text.".repeat(30),
            });
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
    };
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
    append(win);
    let first = place(win);
    assert!(first.at_bottom && first.turn == 50 && first.distance < 0, "{first:?}");
    wheel(&view, win, 1.);
    assert!(place(win).at_bottom);
    wheel(&view, win, 140.);
    let before = place(win);
    assert!(!before.at_bottom);
    append(win);
    let after = place(win);
    assert_eq!(before.turn, after.turn);
    assert_eq!(before.distance, after.distance);
    assert!(!after.at_bottom);
}

#[gpui::test]
fn an_offscreen_link_is_in_the_accessibility_tree_of_a_long_thread(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        let mut rows = turns(1..=40);
        rows[0]["answer"] = json!("[Details](crowbar-thread://t-abc)");
        for event in [
            json!({"event":"threads","threads":[{"thread":"parent"},{"thread":"t-abc","title":"See the result"}]}),
            json!({"reply":"resumed","thread":"parent","turns":rows}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(800.)));
    win.run_until_parked();
    view.read_with(win, |v, _| assert!(v.scroll.active.built.get() < 10));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| node.role() == gpui::Role::Link
        && node.label().is_some_and(|label| label.contains("See the result"))));
    next_frame(win);
    view.read_with(win, |v, _| assert!(v.scroll.active.near_bottom()));
}

#[gpui::test]
fn a_long_thread_keeps_selected_text_when_it_scrolls_out_of_view(cx: &mut TestAppContext) {
    use crate::drawer::selection::selection_rects;
    use gpui::MouseButton;
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","turns":turns(1..=40)
            }))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(800.)));
    win.run_until_parked();
    let (start, end) = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("md-40")[0];
        let area = selection_rects(&segment.layout, 0..segment.display_text.len())[0];
        (
            gpui::point(area.left() + px(1.), area.center().y),
            gpui::point(area.right(), area.center().y),
        )
    });
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    next_frame(win);
    wheel(&view, win, 1500.);
    view.read_with(win, |v, _| {
        assert!(!v.scroll.active.near_bottom());
        let frame = v.quotes.last_frame.borrow();
        let selection = v.quotes.selection.as_ref().unwrap();
        assert_eq!(frame.extract(selection).unwrap().plain, "Answer 40");
    });
}

#[gpui::test]
fn keyboard_navigation_can_reach_an_earlier_link_in_a_long_thread(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        let mut rows = turns(1..=40);
        rows[0]["answer"] = json!("[Details](crowbar-thread://t-abc)");
        for event in [
            json!({"event":"threads","threads":[{"thread":"parent"},{"thread":"t-abc","title":"See the result"}]}),
            json!({"reply":"resumed","thread":"parent","turns":rows}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(800.)));
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    view.read_with(win, |v, _| {
        assert!(
            !crate::drawer::controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|c| c.id == "thread-link:t-abc")
        );
    });
    win.update(|w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("shift-tab").unwrap(), cx);
        w.simulate_next_frame(cx);
        assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
    });
    win.run_until_parked();
    for _ in 0..3 {
        next_frame(win);
    }
    let on_link = |win: &mut gpui::VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.role() == gpui::Role::Link)
    };
    for _ in 0..90 {
        if on_link(win) {
            break;
        }
        win.simulate_keystrokes("shift-tab");
        next_frame(win);
    }
    view.read_with(win, |v, _| {
        assert!(
            crate::drawer::controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|c| c.id == "thread-link:t-abc")
        );
    });
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, focused) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(focused.role(), gpui::Role::Link);
    assert!(focused.label().unwrap().contains("See the result"));
}

#[gpui::test]
fn a_long_review_and_its_parent_open_at_different_saved_turns(cx: &mut TestAppContext) {
    use crate::agent::{AgentIntent, ReadingPlace, ThreadAction};
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        let rows = turns(1..=80);
        let remember = |thread: &str, turn| AgentIntent::RememberPlace {
            thread: thread.into(),
            place: ReadingPlace {
                message: None,
                offset: 0,
                turn,
                distance: -20,
                height: 100,
                at_bottom: false,
                composer: false,
            },
        };
        m.agent.handle_intent(remember("parent", 24));
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"child","turns":rows,
                "parent":{"thread":"parent","turn":24,"group":"check","task":"test"}
            }))
            .unwrap(),
        );
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"review-parent","thread":"child","parent":{"thread":"parent","turns":rows}
            }))
            .unwrap(),
        );
        m.agent.handle_intent(remember("child", 55));
        assert_eq!(m.agent.render_snapshot().parent_place.unwrap().turn, 24);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1600., false, cx));
    win.simulate_resize(size(px(1280.), px(800.)));
    win.run_until_parked();
    next_frame(win);
    for width in [1280., 1450.] {
        win.simulate_resize(size(px(width), px(840.)));
        win.run_until_parked();
        let check = |win: &mut gpui::VisualTestContext| {
            view.read_with(win, |v, _| {
                for (reading, expected) in [(&v.scroll.active, 55), (&v.scroll.beside, 24)] {
                    let (_, place) = reading.position(false).unwrap();
                    assert_eq!(place.turn, expected, "{place:?}");
                    assert!(
                        (place.distance as f32 / place.height as f32 + 0.2).abs() < 0.02,
                        "{place:?}"
                    );
                    assert!((1..=12).contains(&reading.built.get()));
                }
            });
        };
        check(win);
        next_frame(win);
        check(win);
    }
}

#[gpui::test]
fn an_assignment_link_reaches_a_turn_in_an_earlier_page(cx: &mut TestAppContext) {
    use crate::agent::{AgentIntent, ThreadAction};
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::OpenAssignment {
            thread: "child".into(),
            turn: 12,
        }));
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"child", "more":true, "turns":turns(65..=128),
                "parent":{"thread":"parent","turn":3,"group":"check","task":"test"}
            }))
            .unwrap(),
        );
        assert_eq!(m.agent.render_snapshot().place.unwrap().turn, 12);
    });
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(800.)));
    win.run_until_parked();
    next_frame(win);
    model.update(win, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"turns", "thread":"child", "turns":turns(1..=64)
            }))
            .unwrap(),
        );
    });
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    next_frame(win);
    view.read_with(win, |v, _| {
        let (_, place) = v.scroll.active.position(false).unwrap();
        assert_eq!(place.turn, 12, "{place:?}");
        assert_eq!(place.distance, 8);
        assert!(v.scroll.active.built.get() < 10);
    });
}

#[gpui::test]
fn a_drag_into_the_next_turn_keeps_the_original_answer_and_reading_position(cx: &mut TestAppContext) {
    use crate::drawer::selection::selection_rects;
    use gpui::MouseButton;
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "turns":turns(1..=40)
            }))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(850.)));
    win.run_until_parked();
    wheel(&view, win, 588.);
    let heading = |v: &AgentSurface, number: u64| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments(&format!("md-{number}"))[0];
        selection_rects(&segment.layout, 0..segment.display_text.len())[0]
    };
    let (before, bounds, end) = view.read_with(win, |v, _| {
        let (_, place) = v.scroll.active.position(false).unwrap();
        let number = place.turn + 1;
        (place, heading(v, number), heading(v, number + 1).center())
    });
    let number = before.turn + 1;
    let start = gpui::point(bounds.left() + px(1.), bounds.center().y);
    view.read_with(win, |v, _| {
        assert!(v.scroll.active.bounds().contains(&start) && v.scroll.active.bounds().contains(&end));
    });
    let check_place = |win: &mut gpui::VisualTestContext| {
        view.read_with(win, |v, _| {
            let (_, place) = v.scroll.active.position(false).unwrap();
            assert_eq!((place.turn, place.distance), (before.turn, before.distance));
            assert_eq!(heading(v, number), bounds);
            assert!(v.frame.borrow().controls.iter().any(|(id, _, _)| id == "newest"));
        });
    };
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    let middle = gpui::point(start.x + px(32.), start.y);
    win.simulate_mouse_move(middle, MouseButton::Left, Default::default());
    win.run_until_parked();
    check_place(win);
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    next_frame(win);
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    check_place(win);
    view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let selected = frame.extract(v.quotes.selection.as_ref().unwrap()).unwrap().plain;
        assert!(selected.starts_with(&format!("Answer {number}")));
        assert!(selected.contains("some emphasis"));
        assert!(!selected.contains(&format!("Answer {}", number + 1)));
    });
    view.update(win, AgentSurface::clear_text_selection);
    win.run_until_parked();
    check_place(win);
}

#[gpui::test]
fn a_wheel_over_the_margin_of_a_wide_thread_still_scrolls_it(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "turns":turns(1..=40)
            }))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1440., true, cx));
    win.simulate_resize(size(px(1440.), px(800.)));
    win.run_until_parked();
    let area = view.read_with(win, |v, _| v.frame.borrow().thread_area.unwrap());
    assert!(area.size.width > px(900.));
    let position = gpui::point(area.right() - px(12.), area.center().y);
    wheel_at(win, position, 120.);
    view.read_with(win, |v, _| {
        assert!(!v.scroll.active.near_bottom());
        let frame = v.quotes.last_frame.borrow();
        let heading = frame.scope_segments("md-40")[0];
        let inset = crate::drawer::style::column_inset(f32::from(area.size.width));
        assert!((heading.bounds.left() - area.left() - px(inset)).abs() < px(2.));
    });
}

#[gpui::test]
fn the_first_frame_of_a_reopened_answer_starts_at_the_saved_line(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "turns":[{
                    "turn":1,"message":"What should I know?","state":"done",
                    "answer":"A paragraph long enough to fill the window.\n\n".repeat(80)
                }]
            }))
            .unwrap(),
        );
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.run_until_parked();
    wheel(&view, win, 760.);
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
    let before = place(win);
    assert!(before.distance < -200 && !before.at_bottom, "{before:?}");
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.remember_place(Some(w), cx);
            v.scroll.active = Default::default();
            cx.notify();
        });
        w.refresh();
        w.draw(cx).clear(cx);
    });
    assert_eq!(place(win).distance, before.distance);
    win.simulate_resize(size(px(427.), px(900.)));
    next_frame(win);
    assert_eq!(place(win).distance, before.distance);
}

#[gpui::test]
fn resizing_the_drawer_as_a_reply_arrives_keeps_the_line_in_view(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    let lines = "A line of the reply.\n".repeat(80);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed", "thread":"parent", "working":true,
                "turns":[{"turn":1,"message":"Tell me about sailing","state":"working","answer":lines}]
            }))
            .unwrap(),
        );
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.run_until_parked();
    wheel(&view, win, 640.);
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
    let before = place(win);
    assert!(before.distance < -200 && !before.at_bottom, "{before:?}");
    model.update(win, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "event":"text","thread":"parent","turn":1,"text":lines
            }))
            .unwrap(),
        );
    });
    win.simulate_resize(size(px(427.), px(900.)));
    win.run_until_parked();
    next_frame(win);
    win.update(|w, _| assert_eq!(w.viewport_size().height, px(900.)));
    assert!(place(win).height > before.height + 800);
    assert_eq!(place(win).distance, before.distance);
}

#[gpui::test]
fn reopening_a_stream_keeps_the_passage_or_follows_the_end(cx: &mut TestAppContext) {
    use crate::agent::{AgentEffect, AgentIntent};

    fn open(
        cx: &mut TestAppContext,
        model: gpui::Entity<crate::model::Model>,
    ) -> (gpui::Entity<AgentSurface>, &mut gpui::VisualTestContext) {
        let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
        win.simulate_resize(size(px(427.), px(960.)));
        win.run_until_parked();
        (view, win)
    }

    for following in [false, true] {
        let model = review_drawer(cx);
        let prose = "A long line in a reply still being written.\n\n".repeat(48);
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed", "thread":"parent", "working":true,
                    "turns":[{"turn":1,"message":"Tell me about sailing","state":"working","answer":prose}]
                }))
                .unwrap(),
            );
        });
        let (first, win) = open(cx, model.clone());
        if !following {
            wheel(&first, win, 460.);
        }
        let before = first.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
        assert_eq!(before.at_bottom, following);
        win.update(|w, cx| first.update(cx, |v, cx| v.put_away(w, cx)));
        let effects = model.update(cx, |m, _| {
            assert_eq!(m.agent.render_snapshot().place.unwrap().distance, before.distance);
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "event":"text","thread":"parent","turn":1,"text":prose
                }))
                .unwrap(),
            );
            m.agent.handle_intent(AgentIntent::DrawerOpened)
        });
        let jumps = effects.contains(&AgentEffect::ScrollToBottom);
        let (again, win) = open(cx, model.clone());
        win.update(|w, cx| again.update(cx, |v, cx| v.apply_effects(effects, Some(w), cx)));
        win.run_until_parked();
        next_frame(win);
        next_frame(win);
        let after = again.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
        assert_eq!(after.at_bottom, following, "{before:?} -> {after:?}");
        if !following {
            assert!(!jumps);
            assert_eq!(after.distance, before.distance);
            assert!(again.read_with(win, |v, _| v.scroll.active.show_newest));
        }
    }
}

#[gpui::test]
fn starting_a_long_thread_keeps_the_place_unless_sent_to_the_end(cx: &mut TestAppContext) {
    for bottom in [false, true] {
        let model = review_drawer(cx);
        let load = |m: &mut crate::model::Model, count| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":"parent","turns":turns(1..=count)
                }))
                .unwrap(),
            );
        };
        model.update(cx, |m, _| load(m, 16));
        let surface = model.clone();
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 560., false, cx));
        win.simulate_resize(size(px(560.), px(800.)));
        win.run_until_parked();
        wheel(&view, win, 800.);
        let place =
            |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
        let before = place(win);
        assert!(!before.at_bottom, "{before:?}");
        win.update(|w, cx| {
            model.update(cx, |m, _| load(m, 17));
            view.update(cx, |v, _| v.scroll_to_bottom = bottom);
            w.refresh();
        });
        win.run_until_parked();
        next_frame(win);
        let after = place(win);
        assert_eq!(after.at_bottom, bottom, "{after:?}");
        if !bottom {
            assert_eq!((after.turn, after.distance), (before.turn, before.distance));
        }
    }
}

#[gpui::test]
fn a_large_wheel_step_from_a_saved_place_does_not_skip_to_the_end(cx: &mut TestAppContext) {
    use crate::agent::{AgentIntent, ReadingPlace};
    let model = review_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"parent","turns":turns(1..=160)
            }))
            .unwrap(),
        );
        m.agent.handle_intent(AgentIntent::RememberPlace {
            thread: "parent".into(),
            place: ReadingPlace {
                message: None,
                offset: 0,
                turn: 64,
                distance: -20,
                height: 100,
                at_bottom: false,
                composer: false,
            },
        });
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(800.)));
    win.run_until_parked();
    next_frame(win);
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap().1);
    assert_eq!(place(win).turn, 64);
    wheel(&view, win, -1500.);
    let after = place(win);
    assert!(!after.at_bottom && (65..80).contains(&after.turn), "{after:?}");
}

#[gpui::test]
fn reading_a_diff_keeps_the_place_and_newest_in_the_long_thread(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = review_drawer(cx);
    let mut history = turns(1..=80);
    history[79]["changes"] = json!({"files":1,"incomplete":false});
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 440., false, cx));
    win.simulate_resize(size(px(440.), px(800.)));
    let receive = |win: &mut gpui::VisualTestContext, reply: Value| {
        model.update(win, |m, _| {
            m.agent.handle_event(parse_agent_event(&reply).unwrap());
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
    };
    receive(win, json!({"reply":"resumed","thread":"parent","turns":history}));
    wheel(&view, win, 1200.);
    let newest = |win: &mut gpui::VisualTestContext| {
        view.read_with(win, |v, _| {
            v.frame.borrow().controls.iter().any(|(id, _, _)| id == "newest")
        })
    };
    let place =
        |win: &mut gpui::VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(false).unwrap().1);
    let before = place(win);
    assert!(!before.at_bottom);
    assert!(newest(win));
    super::click_drawer_control(&view, win, "change-view");
    assert!(!newest(win));
    receive(
        win,
        json!({"reply":"changes","thread":"parent","turn":80,"files":[
            {"path":"chapter.txt","kind":"modified","detail":"text"}
        ]}),
    );
    super::click_drawer_control(&view, win, "change-file:80:0");
    let diff = format!("@@ -1 +1 @@\n-early\n+late\n{}", " line\n".repeat(100));
    receive(
        win,
        json!({"reply":"changes","thread":"parent","turn":80,"file":0,"diff":diff}),
    );
    win.simulate_keystrokes("pagedown");
    win.run_until_parked();
    assert!(view.read_with(win, |v, _| v.scroll.changes.offset().y < px(-200.)));
    win.simulate_keystrokes("escape");
    next_frame(win);
    assert!(newest(win));
    let after = place(win);
    assert_eq!(after.turn, before.turn);
    assert_eq!(after.distance, before.distance);
}
