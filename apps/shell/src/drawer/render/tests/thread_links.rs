use super::{child_drawer, click_drawer_control, links::Launcher};
use crate::{
    agent::{AgentEvent, AgentIntent, ThreadAction, wire::parse_agent_event},
    drawer::{AgentSurface, controls_on_display},
};
use crowbar_protocol::lever::ForkMessage;
use gpui::{Entity, Focusable, MouseButton, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::json;

pub(super) fn drawer<'a>(
    cx: &'a mut TestAppContext,
    answer: &str,
) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    drawer_with_turn(
        cx,
        json!({"turn":1,"message":"How is the work going?","state":"done","answer":answer}),
    )
}

pub(super) fn drawer_with_turn(
    cx: &mut TestAppContext,
    turn: serde_json::Value,
) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        for event in [
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Research"},
                {"thread":"t-abc","title":"Check the tables","working":true},
                {"thread":"t-123","title":"Hidden title","archived":true}
            ]}),
            json!({"reply":"resumed","thread":"parent","turns":[turn]}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
        m.agent
            .handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(800.)));
    win.run_until_parked();
    (view, win)
}

fn shown(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> String {
    view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .segments
            .iter()
            .map(|s| s.display_text.as_str())
            .collect()
    })
}

fn check_links(win: &mut VisualTestContext, expected: &[&str]) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let names = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Link)
        .map(|(_, n)| n.label().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(names, expected);
}

#[gpui::test]
fn messages_link_to_their_sender_and_keep_the_title_without_a_link_after_deletion(cx: &mut TestAppContext) {
    let sender = json!({"thread":"t-abc","title":"Check the tables","turn":4});
    let (view, win) = drawer_with_turn(
        cx,
        json!({
            "turn":1,"origin":"launch","message":"Check these dates","sender":sender,
            "state":"done","answer":"Done",
            "steered":[{"text":"Start in June","sender":sender,"at":0}],
            "queued":[{"queued":"q-1","text":"Also check July","state":"queued","sender":sender}]
        }),
    );
    check_links(win, &["From Check the tables"; 3]);
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let links: Vec<_> = frame
            .controls
            .iter()
            .filter(|(id, _, _)| id.starts_with("message-sender:"))
            .map(|(_, bounds, _)| *bounds)
            .collect();
        assert_eq!(links.len(), 3);
        for link in &links {
            assert!(
                link.left() > px(100.) && link.right() > px(310.) && link.size.width > px(40.),
                "{links:?}"
            );
        }
    });
    super::projects::deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"parent","title":"Research"}]}),
    );
    win.run_until_parked();
    check_links(win, &[]);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|(_, n)| n.label() == Some("From Check the tables"))
            .count(),
        3
    );
}

#[gpui::test]
fn the_senders_link_opens_its_thread_and_keeps_the_draft(cx: &mut TestAppContext) {
    for keyboard in [true, false] {
        let (view, win) = drawer_with_turn(
            cx,
            json!({
                "turn":1,"state":"done","message":"Check the date",
                "sender":{"thread":"t-abc","title":"Check the tables","turn":4}
            }),
        );
        check_links(win, &["From Check the tables"]);
        if keyboard {
            win.update(|w, cx| {
                w.focus(&view.read(cx).input.focus_handle(cx), cx);
                w.refresh();
            });
            win.run_until_parked();
            let mut reached = false;
            for _ in 0..5 {
                win.simulate_keystrokes("shift-tab");
                let tree = crowbar_ui::capture_window_tree(win).unwrap();
                let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
                if focused.1.label() == Some("From Check the tables") {
                    assert_eq!(focused.1.role(), Role::Link);
                    reached = true;
                    break;
                }
            }
            assert!(reached, "the sender is outside the keyboard path");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
        } else {
            click_drawer_control(&view, win, "message-sender:turn-user-1");
        }
        view.read_with(win, |v, cx| {
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some("t-abc"));
            assert!(!agent.state().sending());
            let snapshot = agent.render_snapshot();
            assert!(snapshot.draft_threads.contains("parent"));
            let place = snapshot.place.unwrap();
            assert_eq!((place.turn, place.message), (4, Some(ForkMessage::Message)));
        });
    }
}

#[gpui::test]
fn thread_links_follow_renames_and_status_and_open_by_keyboard_without_sending(cx: &mut TestAppContext) {
    let answer = "See [old **title**](crowbar-thread://t-abc) for details.";
    let (view, win) = drawer(cx, answer);
    check_links(win, &["Open thread Check the tables, Working"]);
    assert!(shown(&view, win).contains("See Check the tables ● Working for details."));
    win.update(|w, cx| {
        let model = view.read(cx).model.clone();
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"t-abc","title":"Tables for chapter two","working":true,"waiting":true}
                ]}))
                .unwrap(),
            );
            assert_eq!(m.agent.state().turns()[0].answer, answer);
        });
        w.focus(&view.read(cx).input.focus_handle(cx), cx);
        w.refresh();
    });
    win.run_until_parked();
    check_links(win, &["Open thread Tables for chapter two, Waiting for you"]);
    win.simulate_keystrokes("shift-tab");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(focused.1.role(), Role::Link, "{:?}", focused.1.label());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-abc"));
        assert!(!agent.state().sending());
        assert!(agent.render_snapshot().draft_threads.contains("parent"));
    });
}

#[gpui::test]
fn a_sent_passage_keeps_its_link_and_leaves_personal_notes_and_outside_text_literal(cx: &mut TestAppContext) {
    let source = "[the\n**dates**](crowbar-thread://t-abc)";
    let quote = format!("> {}", source.replace('\n', "\n> "));
    let message = format!(
        "{quote}\n\nCheck [the note](crowbar-thread://t-abc)\n\nFrom clipboard:\n> [copied](crowbar-thread://t-abc)\n\n> `[code](crowbar-thread://t-abc)`"
    );
    let (view, win) = drawer_with_turn(
        cx,
        json!({
            "turn":1,"state":"done","message":message,"answer":"Friday."
        }),
    );
    check_links(win, &["Open thread Check the tables, Working"]);
    let text = shown(&view, win);
    for expected in ["Check the tables ● Working", "[the note]", "[copied]", "[code]"] {
        assert!(text.contains(expected), "{text}");
    }
    super::projects::deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Research"},
            {"thread":"t-abc","title":"Opening dates","state":"done"}
        ]}),
    );
    check_links(win, &["Open thread Opening dates, Done"]);
    view.read_with(win, |v, cx| {
        use crate::drawer::selection::{SelectionPoint, ThreadSelection};
        let frame = v.quotes.last_frame.borrow();
        let part = frame.scope_segments("turn-user-1")[0];
        let point = |offset| SelectionPoint {
            segment: part.segment_ix,
            offset,
        };
        let selected = frame
            .extract(&ThreadSelection {
                scope: part.scope.clone(),
                anchor: point(0),
                head: point(part.display_text.len()),
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            })
            .unwrap();
        assert_eq!(selected.plain, "Opening dates");
        assert_eq!(selected.markdown, quote);
        assert_eq!(v.model.read(cx).agent.state().turns()[0].message, message);
    });
    click_drawer_control(&view, win, "thread-link:t-abc");
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-abc"));
        assert!(agent.render_snapshot().draft_threads.contains("parent"));
    });
}

#[gpui::test]
fn keyboard_focus_brings_an_earlier_thread_link_into_view(cx: &mut TestAppContext) {
    let answer = format!(
        "[Earlier](crowbar-thread://t-abc)\n\n{}",
        "A longer paragraph.\n\n".repeat(65)
    );
    let (view, win) = drawer(cx, &answer);
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let visible = |win: &mut VisualTestContext| {
        view.read_with(win, |v, _| {
            controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|control| control.id == "thread-link:t-abc")
        })
    };
    win.update(|w, cx| {
        let v = view.read(cx);
        v.scroll.active.handle.scroll_to_bottom();
        w.focus(&v.input.focus_handle(cx), cx);
        w.refresh();
    });
    win.run_until_parked();
    assert!(!visible(win));
    check_links(win, &["Open thread Check the tables, Working"]);
    win.simulate_keystrokes("shift-tab");
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(focused.1.role(), Role::Link, "{:?}", focused.1.label());
    assert!(visible(win));
}

#[gpui::test]
fn both_lines_of_a_wrapped_link_label_reach_the_same_destination(cx: &mut TestAppContext) {
    let (view, win) = drawer(
        cx,
        "[the old\ntitle](crowbar-thread://t-abc)\n\n[Setup\nguide](https://example.org/help)",
    );
    check_links(
        win,
        &["Open thread Check the tables, Working", "Open Setup guide, example.org"],
    );
    assert!(shown(&view, win).contains("Setup\nguide (example.org/…)"));
    let browser = Launcher::new(&view, win);
    let targets = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let link = frame.scope_segments("md-1")[1];
        crate::drawer::selection::selection_rects(&link.layout, 0.."Setup\nguide".len())
    });
    assert_eq!(targets.len(), 2);
    for row in targets {
        win.simulate_click(row.center(), Default::default());
        win.run_until_parked();
        assert_eq!(browser.opened(), ["https://example.org/help"]);
    }
}

#[gpui::test]
fn dragging_across_a_thread_link_selects_it_and_a_web_link_after_it_still_opens(cx: &mut TestAppContext) {
    let (view, win) = drawer(
        cx,
        "[stale](crowbar-thread://t-abc)\n\n[Guide](https://example.org/help)",
    );
    let (start, end, web) = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segments = frame.scope_segments("md-1");
        let chip = &segments[0];
        let rect = |s: &crate::drawer::selection::SegmentMeta| {
            crate::drawer::selection::selection_rects(&s.layout, 0..s.display_text.len())[0]
        };
        let bounds = rect(chip);
        (
            bounds.center(),
            gpui::point(bounds.right(), bounds.center().y),
            rect(segments[1]).center(),
        )
    });
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(v.has_non_empty_selection());
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("parent"));
    });
    let browser = Launcher::new(&view, win);
    win.simulate_click(web, Default::default());
    win.run_until_parked();
    assert_eq!(browser.opened(), ["https://example.org/help"]);
}

#[gpui::test]
fn thread_links_ignore_code_archived_unknown_and_malformed_targets(cx: &mut TestAppContext) {
    let (view, win) = drawer(
        cx,
        concat!(
            "[Archived](crowbar-thread://t-123) [Missing](crowbar-thread://t-404)\n",
            "[Lookalike](CROWBAR-THREAD://t-abc) [Path](crowbar-thread://t-abc/extra)\n",
            "[Other](crowbar-thread://t-abc@example.org)\n",
            "[Prose](crowbar-thread://t-abc and more)\n",
            "![Image](crowbar-thread://t-abc) \\[Literal](crowbar-thread://t-abc) [ ](crowbar-thread://t-abc)\n",
            "`[Inline](crowbar-thread://t-abc)`\n",
            "```md\n[Example](crowbar-thread://t-abc)\n```\n",
            "[Guide](https://example.org/help)"
        ),
    );
    check_links(win, &["Open Guide, example.org"]);
    let text = shown(&view, win);
    for label in ["Archived", "Missing", "Lookalike", "Path", "Other"] {
        assert!(text.contains(&format!("{label} ● Unavailable")), "{text}");
    }
    assert!(text.contains("[Prose](crowbar-thread://t-abc and more)"));
    assert!(!text.contains("Hidden title"));
    assert!(!text.contains("Check the tables"));
    assert!(text.contains("![Image](crowbar-thread://t-abc)"));
    assert!(text.contains("[Literal](crowbar-thread://t-abc)"));
    assert!(text.contains("[Inline](crowbar-thread://t-abc)"));
    assert!(text.contains("[Example](crowbar-thread://t-abc)"));
    assert!(text.contains("Guide (example.org/…)"));
}

#[gpui::test]
fn unavailable_links_do_nothing_and_the_end_of_a_wrapped_link_opens_its_thread(cx: &mut TestAppContext) {
    let (view, win) = drawer(
        cx,
        concat!(
            "[Gone](crowbar-thread://t-404)\n\n",
            "[Other](crowbar-thread://t-abc@example.org)\n\n",
            "[Tables](crowbar-thread://t-abc)"
        ),
    );
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
                {"thread":"t-abc","title":"A long title that wraps across several lines in a narrow drawer","state":"done"}
            ]})).unwrap());
        });
        w.refresh();
    });
    win.run_until_parked();
    let points = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segments = frame.scope_segments("md-1");
        let rects = |index: usize| {
            let segment = segments[index];
            crate::drawer::selection::selection_rects(&segment.layout, 0..segment.display_text.len())
        };
        let wrapped = rects(2);
        assert!(wrapped.len() > 1);
        let tracked = v
            .frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == "thread-link:t-abc")
            .unwrap()
            .1;
        assert!(wrapped[0].contains(&tracked.center()));
        [
            rects(0)[0].center(),
            rects(1)[0].center(),
            wrapped.last().unwrap().center(),
        ]
    });
    let clipboard = win.read_from_clipboard().and_then(|item| item.text());
    for (point, expected) in points.into_iter().zip(["parent", "parent", "t-abc"]) {
        win.simulate_click(point, Default::default());
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert_eq!(v.model.read(cx).agent.state().thread(), Some(expected));
        });
        assert_eq!(win.read_from_clipboard().and_then(|item| item.text()), clipboard);
    }
}

#[gpui::test]
fn thread_links_open_on_click_and_recheck_the_row_at_release(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, "[target](crowbar-thread://t-abc)");
    let point = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == "thread-link:t-abc")
            .unwrap()
            .1
            .center()
    });
    win.simulate_mouse_down(point, MouseButton::Left, Default::default());
    win.update(|_, cx| {
        let model = view.read(cx).model.clone();
        model.update(cx, |m, _| {
            m.agent
                .handle_event(parse_agent_event(&json!({"event":"threads","threads":[]})).unwrap());
        });
    });
    win.simulate_mouse_up(point, MouseButton::Left, Default::default());
    win.run_until_parked();
    check_links(win, &[]);
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("parent"));
    });
    win.update(|w, cx| {
        let model = view.read(cx).model.clone();
        model.update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"t-abc","state":"done"}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    check_links(win, &["Open thread target, Done"]);
    click_drawer_control(&view, win, "thread-link:t-abc");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("t-abc"));
    });
}

#[gpui::test]
fn parent_and_delegate_links_use_the_same_visible_rows_and_preserve_both_drafts(cx: &mut TestAppContext) {
    let citation = "[Old name](crowbar-thread://t-abc)";
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_intent(AgentIntent::DraftChanged("Parent draft".into()));
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
        for event in [
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Review the work"},
                {"thread":"child","title":"Review","parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"test"}},
                {"thread":"t-abc","title":"Tables","state":"failed"}
            ]}),
            json!({"reply":"resumed","thread":"child","parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"test"},
                "turns":[{"turn":1,"message":"Review","state":"done","answer":citation}]}),
            json!({"reply":"task-parent","thread":"child","parent":{"thread":"parent","turns":[
                {"turn":1,"message":"Parent","state":"done","answer":format!("{citation} and {citation}")}
            ]}}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
        m.agent.handle_intent(AgentIntent::DraftChanged("Review draft".into()));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 940., false, cx));
    win.simulate_resize(size(px(940.), px(900.)));
    win.run_until_parked();
    check_links(win, &["Open thread Tables, Failed"; 3]);
    let (start, end) = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("parent-md-1-0")[0];
        let bounds = crate::drawer::selection::selection_rects(&segment.layout, 0..segment.display_text.len())[0];
        (bounds.center(), gpui::point(bounds.right() - px(2.), bounds.center().y))
    });
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    view.read_with(win, |v, _| {
        let pill = v.selection_pill_snapshot().unwrap();
        let parent = v.frame.borrow().parent_area.unwrap();
        assert_eq!(pill.thread_area, Some(parent));
        assert!(parent.contains(&pill.anchor.center()));
    });
    click_drawer_control(&view, win, "thread-link:t-abc");
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-abc"));
        let drafts = agent.render_snapshot().draft_threads;
        assert!(drafts.contains("child") && drafts.contains("parent"));
    });
}

#[gpui::test]
fn steering_inside_a_fence_keeps_the_example_literal_in_both_panes(cx: &mut TestAppContext) {
    let start = "```md\n";
    let answer = format!("{start}[Example](crowbar-thread://t-123)\n```\n[Live](crowbar-thread://t-abc)");
    let turn = json!({"turn":1,"message":"Review","state":"done","answer":answer,
        "steered":[{"text":"More","at":start.len()}]});
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
        let parent = json!({"access":"files-only","thread":"parent","turn":1,"group":"check","task":"test"});
        for event in [
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Parent"},
                {"thread":"child","title":"Review","parent":parent},
                {"thread":"t-abc","title":"Live","state":"done"},
                {"thread":"t-123","title":"Example","state":"done"}
            ]}),
            json!({"reply":"resumed","thread":"child","parent":parent,"turns":[turn]}),
            json!({"reply":"task-parent","thread":"child","parent":{"thread":"parent","turns":[turn]}}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 940., false, cx));
    win.simulate_resize(size(px(940.), px(900.)));
    win.run_until_parked();
    check_links(win, &["Open thread Live, Done"; 2]);
    assert_eq!(
        shown(&view, win).matches("[Example](crowbar-thread://t-123)").count(),
        2
    );
}

#[gpui::test]
fn a_fence_split_by_steering_and_an_act_stays_literal_when_work_is_shown_or_hidden(cx: &mut TestAppContext) {
    let start = "~~~md\n";
    let example = "[Example](crowbar-thread://t-123)";
    let before = format!("{start}{example}\n");
    let answer = format!("{before}{example}\n~~~\n[Live](crowbar-thread://t-abc)");
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        for event in [
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Parent"},
                {"thread":"t-abc","title":"Live","state":"done"},
                {"thread":"t-123","title":"Example","state":"done"}
            ]}),
            json!({"reply":"resumed","thread":"parent","turns":[{
                "turn":1,"message":"Read","state":"done","answer":answer,
                "steered":[{"text":"More","at":start.len()}],
                "acts":[{"act":"a","kind":"read","title":"sample.txt","state":"done","at":before.len()}]
            }]}),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 560., false, cx));
    win.simulate_resize(size(px(560.), px(980.)));
    win.run_until_parked();
    for _ in 0..3 {
        check_links(win, &["Open thread Live, Done"]);
        assert_eq!(shown(&view, win).matches(example).count(), 2);
        win.update(|w, cx| {
            model.update(cx, |m, _| {
                m.agent
                    .handle_intent(AgentIntent::Action(ThreadAction::WorkBurst("burst:a".into())));
            });
            w.refresh();
        });
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_self_link_keeps_its_title_and_status_without_another_jump(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, "[earlier label](crowbar-thread://t-abc)");
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("t-abc".into())));
            m.agent.handle_event(
                parse_agent_event(&json!({"reply":"resumed","thread":"t-abc","turns":[
                    {"turn":1,"message":"Go","state":"done","answer":"[earlier label](crowbar-thread://t-abc)"}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    check_links(win, &[]);
    let text = shown(&view, win);
    assert!(text.contains("Check the tables ● "), "{text}");
    assert!(!text.contains("Unavailable"));
}

#[gpui::test]
fn thread_links_are_inert_while_disconnected(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, "[Old title](crowbar-thread://t-abc)");
    win.update(|w, cx| {
        view.read(cx)
            .model
            .clone()
            .update(cx, |m, _| m.agent.handle_event(AgentEvent::Disconnected));
        w.refresh();
    });
    win.run_until_parked();
    check_links(win, &[]);
    assert!(shown(&view, win).contains("Old title ● Unavailable"));
}

#[gpui::test]
fn copying_and_quoting_a_renamed_thread_keeps_the_original_markdown(cx: &mut TestAppContext) {
    use crate::drawer::selection::{SelectionPoint, ThreadSelection};
    let source = "[Old **title**](crowbar-thread://t-abc)";
    let (view, win) = drawer(cx, source);
    let title = "Report](https://example.org) [Other";
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"t-abc","title":title,"state":"done"}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let segment = v.quotes.last_frame.borrow().scope_segments("md-1")[0].clone();
            assert!(segment.display_text.starts_with(title));
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: 0,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint {
                    offset: segment.display_text.len(),
                    ..anchor
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            assert!(v.copy_text_selection(false, cx));
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some(title));
            assert!(v.copy_text_selection(true, cx));
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some(source));
            v.quotes.selection.as_mut().unwrap().head.offset = "Report](https://example.org)".len();
            assert!(v.copy_text_selection(true, cx));
            let partial = cx.read_from_clipboard().unwrap().text().unwrap();
            let parsed = crate::markdown::line(&partial);
            assert_eq!(parsed.spans.len(), 1, "{partial}");
            assert_eq!(parsed.spans[0].look.link.as_deref(), Some("crowbar-thread://t-abc"));
            assert_eq!(parsed.text, "Report](https://example.org)");
            for (start, _) in title.char_indices() {
                for end in title.len()..=segment.display_text.len() {
                    let selection = v.quotes.selection.as_mut().unwrap();
                    selection.anchor.offset = start;
                    selection.head.offset = end;
                    let extract = v.quotes.last_frame.borrow().extract(selection).unwrap();
                    assert_eq!(extract.plain, title[start..], "{start}..{end}");
                    if start == 0 {
                        assert_eq!(extract.markdown, source);
                    }
                }
            }
            let selection = v.quotes.selection.as_mut().unwrap();
            selection.anchor.offset = segment.display_text.len() - 1;
            selection.head.offset = 0;
            assert!(v.open_quote_popover_from_selection(w, cx));
            assert_eq!(v.quote_popover_snapshot().unwrap().markdown, source);
            assert_eq!(v.quote_popover_snapshot().unwrap().preview, "Old title");
            assert_eq!(v.model.read(cx).agent.state().turns()[0].answer, source);
        });
    });
}

#[gpui::test]
fn bare_deep_message_links_open_other_and_current_threads_at_the_target_message(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, "See crowbar-thread://t-abc#turn-2 for context.");
    let text = shown(&view, win);
    assert!(
        text.contains("Check the tables · turn\u{a0}2\u{a0}●\u{a0}Working"),
        "{text}"
    );
    check_links(win, &["Open thread Check the tables · turn 2, Working"]);

    let control = view
        .read_with(win, |v, _| v.control_anchor("thread-link:t-abc"))
        .unwrap();
    win.simulate_mouse_move(control, None, gpui::Modifiers::none());
    win.simulate_mouse_down(control, MouseButton::Left, gpui::Modifiers::none());
    win.simulate_mouse_up(control, MouseButton::Left, gpui::Modifiers::none());
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-abc"));
        let place = agent.render_snapshot().place.unwrap();
        assert_eq!((place.turn, place.message), (2, Some(ForkMessage::Message)));
    });

    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply": "resumed",
                    "thread": "t-abc",
                    "turns": [
                        {"turn": 1, "message": "Jump to crowbar-thread://t-abc#turn-2", "state": "done", "answer": "First"},
                        {"turn": 2, "message": "Second question", "state": "done", "answer": "Second"}
                    ]
                }))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    check_links(win, &["Open thread Check the tables · turn 2, Working"]);
    let self_link = view
        .read_with(win, |v, _| v.control_anchor("thread-link:t-abc"))
        .unwrap();
    win.simulate_mouse_move(self_link, None, gpui::Modifiers::none());
    win.simulate_mouse_down(self_link, MouseButton::Left, gpui::Modifiers::none());
    win.simulate_mouse_up(self_link, MouseButton::Left, gpui::Modifiers::none());
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("t-abc"));
        let place = agent.render_snapshot().place.unwrap();
        assert_eq!((place.turn, place.message), (2, Some(ForkMessage::Message)));
    });
}

#[gpui::test]
fn bare_deep_links_strip_status_in_plain_copy_preserve_url_in_markdown_and_respect_backtick_boundaries(
    cx: &mut TestAppContext,
) {
    use crate::drawer::selection::{SelectionPoint, ThreadSelection};

    let url = "crowbar-thread://t-abc#turn-2";
    let (view, win) = drawer(cx, url);
    let title = "Report](https://example.org) [Other\u{a0}name";
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"t-abc","title":title,"state":"done"}
                ]}))
                .unwrap(),
            );
        });
        w.refresh();
    });
    win.run_until_parked();
    win.update(|_, cx| {
        view.update(cx, |v, cx| {
            let segment = v.quotes.last_frame.borrow().scope_segments("md-1")[0].clone();
            let expected_label = format!("{title} · turn 2");
            let drawn = format!("{title} · turn\u{a0}2");
            assert!(segment.display_text.starts_with(&drawn));
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: 0,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint {
                    offset: segment.display_text.len(),
                    ..anchor
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            assert!(v.copy_text_selection(false, cx));
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(expected_label.as_str())
            );
            assert!(v.copy_text_selection(true, cx));
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some(url));
            let selection = v.quotes.selection.as_mut().unwrap();
            selection.anchor.offset = drawn.find("turn").unwrap();
            selection.head.offset = drawn.len();
            assert!(v.copy_text_selection(false, cx));
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("turn 2"));
            assert!(v.copy_text_selection(true, cx));
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                format!("[turn 2]({url})")
            );
            v.quotes.selection.as_mut().unwrap().anchor.offset = 0;
            v.quotes.selection.as_mut().unwrap().head.offset = "Report](https://example.org)".len();
            assert!(v.copy_text_selection(true, cx));
            let partial = cx.read_from_clipboard().unwrap().text().unwrap();
            let parsed = crate::markdown::line(&partial);
            assert_eq!(parsed.spans.len(), 1, "{partial}");
            assert_eq!(parsed.spans[0].look.link.as_deref(), Some(url));
            assert_eq!(parsed.text, "Report](https://example.org)");
        });
    });

    let glued = crate::markdown::code_spans("`code`crowbar-thread://t-abc#turn-1");
    assert!(glued.spans.iter().all(|span| span.look.link.is_none()));
    let empty_ticks = crate::markdown::code_spans("``crowbar-thread://t-abc#turn-1");
    assert!(empty_ticks.spans.iter().all(|span| span.look.link.is_none()));
    let spaced = crate::markdown::code_spans("`code` crowbar-thread://t-abc#turn-1");
    assert!(
        spaced
            .spans
            .iter()
            .any(|span| span.look.link.as_deref() == Some("crowbar-thread://t-abc#turn-1"))
    );
}

fn selected_link(cx: &mut TestAppContext, width: f32, height: f32) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    let (view, win) = drawer_with_turn(
        cx,
        json!({
            "turn":1,"message":"Where are the dates?","state":"done","started":1,"ended":2,
            "answer":"See [Schedule](crowbar-thread://t-abc)."
        }),
    );
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
    select_schedule(&view, win);
    (view, win)
}

#[gpui::test]
fn a_drag_from_either_inside_edge_of_a_message_selects_the_whole_passage(cx: &mut TestAppContext) {
    for text in [
        "Where are the dates?",
        "Départ at dawn\nKeep the map",
        "At the lighthouse a visitor carrying a lantern sees the last of the boats returning to the harbour.",
    ] {
        for reverse in [false, true] {
            let (view, win) = drawer_with_turn(
                cx,
                json!({
                    "turn":1, "state":"done", "message":text, "answer":"Friday."
                }),
            );
            let (left, right) = view.read_with(win, |v, _| {
                let frame = v.quotes.last_frame.borrow();
                let lines = frame.scope_segments("turn-user-1");
                let first = lines[0];
                let last = lines.last().unwrap();
                let left = gpui::point(
                    first.bounds.left() - px(7.),
                    first.bounds.top() + first.layout.line_height() / 2.,
                );
                let right = gpui::point(
                    last.bounds.right() + px(7.),
                    last.bounds.bottom() - last.layout.line_height() / 2.,
                );
                (left, right)
            });
            let (start, end) = if reverse { (right, left) } else { (left, right) };
            win.simulate_mouse_down(start, MouseButton::Left, Default::default());
            win.simulate_mouse_move(end, MouseButton::Left, Default::default());
            win.simulate_mouse_up(end, MouseButton::Left, Default::default());
            win.run_until_parked();
            let selected = view.read_with(win, |v, _| v.selection_pill_snapshot().map(|p| p.extracted.plain));
            assert_eq!(selected.as_deref(), Some(text), "reverse={reverse}");
            assert!(super::projects::control_bounds(&view, win, "selection-quote").is_some());
        }
    }
}

#[gpui::test]
fn the_margin_of_a_message_never_follows_a_link_or_reaches_another_row(cx: &mut TestAppContext) {
    let (view, win) = drawer_with_turn(
        cx,
        json!({
            "turn":1, "state":"done", "message":"crowbar-thread://t-abc\n\nSecond line", "answer":"Friday."
        }),
    );
    let (one, two) = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let lines = frame.scope_segments("turn-user-1");
        (lines[0].bounds, lines[1].bounds)
    });
    for x in [one.left() - px(7.), one.right() + px(7.)] {
        win.simulate_click(gpui::point(x, one.center().y), Default::default());
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert!(!v.has_selection());
            assert_eq!(v.model.read(cx).agent.state().thread(), Some("parent"));
        });
    }
    for start in [
        gpui::point(one.left() - px(17.), one.center().y),
        gpui::point(one.left() - px(7.), (one.bottom() + two.top()) / 2.),
    ] {
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(two.center(), MouseButton::Left, Default::default());
        win.simulate_mouse_up(two.center(), MouseButton::Left, Default::default());
        win.run_until_parked();
        assert!(!view.read_with(win, |v, _| v.has_selection()));
    }
}

fn select_schedule(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    let bounds = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .find(|(id, _, _)| id == "thread-link:t-abc")
            .unwrap()
            .1
    });
    let start = gpui::point(bounds.left() + px(1.), bounds.center().y);
    let end = gpui::point(bounds.right() - px(1.), bounds.center().y);
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(view.read_with(win, |v, _| v.has_non_empty_selection()));
}

fn start_comment(win: &mut VisualTestContext) {
    for key in ["tab", "tab", "tab", "enter"] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_question_during_a_quote_never_turns_the_follow_up_into_an_answer(cx: &mut TestAppContext) {
    for before_comment in [true, false] {
        question_while_quoting(cx, before_comment);
    }
}

fn question_while_quoting(cx: &mut TestAppContext, before_comment: bool) {
    let (view, win) = drawer_with_turn(
        cx,
        json!({
            "turn":1,"message":"Where are the dates?","state":"working","started":1,
            "answer":"See [Schedule](crowbar-thread://t-abc)."
        }),
    );
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-a backspace");
    win.run_until_parked();
    assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.current_draft().is_empty()));
    select_schedule(&view, win);
    if !before_comment {
        start_comment(win);
        win.simulate_input("Check");
    }
    super::projects::deliver(
        &view,
        win,
        json!({
            "event":"request","thread":"parent","turn":1,"request":"day","kind":"question",
            "questions":[{"id":"day","prompt":"Which day?","options":[{"id":"today","label":"Today"}]}],
            "state":"waiting"
        }),
    );
    if before_comment {
        click_drawer_control(&view, win, "selection-quote");
        win.simulate_input("Check this");
        win.run_until_parked();
        click_drawer_control(&view, win, "quote-card-confirm");
    } else {
        win.simulate_input(" this");
        win.simulate_keystrokes("enter");
    }
    win.run_until_parked();
    assert!(super::projects::control_bounds(&view, win, "answer-question").is_some());
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(
            agent.render_snapshot().send_blocker(),
            Some("Answer the question first")
        );
        assert_eq!(agent.composer_placeholder(), "Write a follow-up");
    });
    win.simulate_input("Keep my note");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        let snap = agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, "Check this");
        assert!(agent.pending_ask().unwrap().collapsed);
        assert!(agent.pending_question().is_none());
        assert_eq!(agent.draft_for("parent"), Some("Keep my note"));
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(agent.state().turns()[0].requests[0].sending.is_none());
        assert_eq!(agent.current_draft(), "Keep my note");
    });
}

#[gpui::test]
fn tab_walks_a_thread_quote_from_its_comment_through_cancel_and_add(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (view, win) = selected_link(cx, 342., 800.);
    start_comment(win);
    for control in ["quote-card-cancel", "quote-card-confirm"] {
        assert!(
            super::projects::control_bounds(&view, win, control).is_some(),
            "{control}"
        );
    }
    let focused = |win: &mut VisualTestContext, stop: Stop| {
        win.update(|w, cx| view.read(cx).quote_card().handle(stop, cx).is_focused(w))
    };
    assert!(focused(win, Stop::Comment));
    for stop in [Stop::Cancel, Stop::Confirm, Stop::Close, Stop::Comment] {
        win.simulate_keystrokes("tab");
        assert!(focused(win, stop), "Tab reaches {stop:?}");
    }
    for stop in [Stop::Close, Stop::Confirm, Stop::Cancel, Stop::Comment, Stop::Close] {
        win.simulate_keystrokes("shift-tab");
        assert!(focused(win, stop), "Shift+Tab reaches {stop:?}");
    }
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(!v.has_quote_popover());
        assert!(v.model.read(cx).agent.render_snapshot().staged_quotes.is_empty());
    });
}

#[gpui::test]
fn space_on_close_quote_cancels_the_thread_quote_and_leaves_the_selection(cx: &mut TestAppContext) {
    use crate::quote_card::Stop;
    let (view, win) = selected_link(cx, 342., 800.);
    start_comment(win);
    win.simulate_input("Not this one");
    win.simulate_keystrokes("shift-tab");
    assert!(win.update(|w, cx| view.read(cx).quote_card().handle(Stop::Close, cx).is_focused(w)));
    win.simulate_keystrokes("space");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(!v.has_quote_popover());
        assert!(v.has_non_empty_selection());
        assert!(v.focus.is_focused(w));
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_quotes.is_empty());
        assert_eq!(snap.draft, "Keep this draft");
    });
}

#[gpui::test]
fn a_click_behind_an_empty_comment_dismisses_it_without_sending(cx: &mut TestAppContext) {
    let (view, win) = selected_link(cx, 342., 320.);
    let send = super::projects::control_bounds(&view, win, "send").unwrap().center();
    start_comment(win);
    assert!(view.read_with(win, |v, _| v.has_quote_popover()));
    win.simulate_mouse_down(send, MouseButton::Left, Default::default());
    win.simulate_mouse_up(send, MouseButton::Left, Default::default());
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(!v.has_quote_popover());
        assert!(v.has_non_empty_selection());
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_quotes.is_empty());
        assert_eq!(snap.draft, "Keep this draft");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn a_click_outside_a_failed_paste_keeps_the_quote_and_retry_available(cx: &mut TestAppContext) {
    let (view, win) = selected_link(cx, 342., 320.);
    let send = super::projects::control_bounds(&view, win, "send").unwrap().center();
    start_comment(win);
    let field = view.read_with(win, |v, _| v.quote_comment_entity());
    field.update(win, |field, cx| {
        field.receive_comment_paste(gpui::Task::ready(None), cx);
    });
    win.run_until_parked();
    assert!(super::projects::has(win, Role::Status, "Paste failed. Try again."));
    win.simulate_click(send, Default::default());
    win.run_until_parked();
    assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
    assert!(super::projects::has(win, Role::Status, "Paste failed. Try again."));
    field.update(win, |field, cx| {
        field.receive_comment_paste(gpui::Task::ready(Some("The dates".into())), cx);
    });
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, "The dates");
        assert_eq!(snap.draft, "Keep this draft");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn a_click_behind_a_quote_cannot_erase_the_comment_or_send_the_draft(cx: &mut TestAppContext) {
    for (height, button) in [(320., MouseButton::Left), (800., MouseButton::Right)] {
        let (view, win) = selected_link(cx, 342., height);
        let send = super::projects::control_bounds(&view, win, "send").unwrap().center();
        start_comment(win);
        win.simulate_input("Check the schedule");
        win.simulate_keystrokes("shift-tab");
        win.run_until_parked();
        assert!(win.debug_bounds("quote-card-confirm").unwrap().bottom() < send.y);
        win.simulate_mouse_down(send, button, Default::default());
        win.simulate_mouse_up(send, button, Default::default());
        win.run_until_parked();
        assert!(view.read_with(win, |v, _| v.has_quote_popover()));
        win.simulate_input(" today");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes[0].comment, "Check the schedule today");
            assert_eq!(snap.draft, "Keep this draft");
            assert!(!snap.state.sending());
        });
    }
}

#[gpui::test]
fn a_changing_thread_link_clears_stale_highlights_and_keeps_the_open_quote(cx: &mut TestAppContext) {
    for action in ["enter", "escape"] {
        let (view, win) = selected_link(cx, 342., 320.);
        start_comment(win);
        win.simulate_input("Check");
        super::projects::deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"parent","title":"Research"},
                {"thread":"t-abc","title":"Dates","state":"done"}
            ]}),
        );
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        view.read_with(win, |v, _| {
            assert!(!v.has_selection());
            assert!(v.has_quote_popover());
        });
        win.simulate_input(" this");
        win.simulate_keystrokes(action);
        win.run_until_parked();
        win.simulate_input(" here");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert!(!snap.state.sending());
            assert_eq!(snap.draft, "Keep this draft here");
            if action == "enter" {
                assert_eq!(snap.staged_quotes[0].markdown, "[Schedule](crowbar-thread://t-abc)");
                assert_eq!(snap.staged_quotes[0].comment, "Check this");
            } else {
                assert!(snap.staged_quotes.is_empty());
            }
        });
    }
}

#[gpui::test]
fn staging_a_passage_keeps_the_last_line_of_the_reply_in_view(cx: &mut TestAppContext) {
    let (view, win) = selected_link(cx, 342., 320.);
    let latest = |win: &mut VisualTestContext| {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let draft = win.debug_bounds("composer-surround").unwrap();
        let fade = win.debug_bounds("drawer-top-fade");
        view.read_with(win, |v, _| {
            let area = v.scroll.active.bounds();
            let frame = v.quotes.last_frame.borrow();
            let line = frame.scope_segments("md-1")[0];
            assert!(line.display_text.contains("Check the tables"));
            let rows = crate::drawer::selection::selection_rects(&line.layout, 0..line.display_text.len());
            let last = rows.last().unwrap();
            assert!(
                last.top() >= area.top() && last.bottom() <= area.bottom(),
                "{last:?} outside {area:?}"
            );
            assert!(last.bottom() <= draft.top());
            if v.scroll.active.fade_top && last.top() >= area.top() + px(14.) {
                assert_eq!(fade.unwrap().size.height, px(14.), "line {last:?} in {area:?}");
            }
            if let Some(fade) = fade {
                assert!(last.top() >= fade.bottom(), "{last:?} under {fade:?}");
            }
            assert!(v.near_bottom());
        });
    };
    latest(win);
    start_comment(win);
    win.simulate_input("Check the dates on each of the exhibition labels before Friday.");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.render_snapshot().staged_quotes.len(), 1);
    });
    latest(win);
    win.simulate_input(" again");
    win.run_until_parked();
    latest(win);
    win.simulate_input("\nCheck the rooms too.");
    win.run_until_parked();
    latest(win);
}

#[gpui::test]
fn selection_actions_leave_the_highlight_visible_on_a_short_display(cx: &mut TestAppContext) {
    for (width, height) in [(342., 320.), (320., 320.), (360., 304.), (427., 480.), (820., 800.)] {
        let (view, win) = selected_link(cx, width, height);
        let line = view.read_with(win, |v, _| v.selection_pill_snapshot().unwrap().anchor);
        let menu = win.debug_bounds("selection-pill").unwrap();
        assert!(
            menu.bottom() <= line.top() || menu.top() >= line.bottom(),
            "{width} × {height} {line:?} {menu:?}"
        );
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        for label in ["Copy", "Copy Markdown", "Quote", "Ask in Side"] {
            let button = tree
                .nodes
                .iter()
                .rev()
                .find(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
                .unwrap_or_else(|| panic!("Missing {label}"))
                .1
                .bounds()
                .unwrap();
            assert!(
                button.y1 <= f64::from(f32::from(line.top())) * scale
                    || button.y0 >= f64::from(f32::from(line.bottom())) * scale,
                "{width} × {height} {line:?} {label} {button:?}"
            );
            assert!(button.x0 >= 0. && button.x1 <= f64::from(width) * scale);
            assert!(button.y0 >= 0. && button.y1 <= f64::from(height) * scale);
        }
    }
}

#[gpui::test]
fn selection_actions_acknowledge_the_chosen_format_without_shifting_the_buttons(cx: &mut TestAppContext) {
    let (_view, win) = selected_link(cx, 342., 320.);
    let buttons = |win: &mut VisualTestContext, labels: [&str; 3]| {
        let tree = crowbar_ui::assert_window_tree(win);
        labels.map(|label| {
            tree.find(Role::Button, label)
                .unwrap_or_else(|| panic!("Missing {label}"))
                .bounds
                .unwrap()
        })
    };
    let initial = buttons(win, ["Copy", "Copy Markdown", "Quote"]);
    for (key, labels) in [
        ("ctrl-shift-c", ["Copy", "Copied Markdown", "Quote"]),
        ("ctrl-c", ["Copied", "Copy Markdown", "Quote"]),
    ] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
        win.executor().advance_clock(std::time::Duration::from_millis(750));
        win.run_until_parked();
        assert_eq!(buttons(win, labels), initial);
    }
    win.executor().advance_clock(std::time::Duration::from_millis(750));
    win.run_until_parked();
    assert_eq!(buttons(win, ["Copy", "Copy Markdown", "Quote"]), initial);
}

#[gpui::test]
fn escaping_the_selection_actions_returns_typing_to_the_message(cx: &mut TestAppContext) {
    for keys in ["escape", "tab escape", "tab tab tab enter escape escape"] {
        let (view, win) = selected_link(cx, 342., 320.);
        for key in keys.split_whitespace() {
            win.simulate_keystrokes(key);
            win.run_until_parked();
        }
        win.simulate_input(" here");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert!(!v.has_selection());
            let snapshot = v.model.read(cx).agent.render_snapshot();
            assert!(snapshot.staged_quotes.is_empty());
            assert_eq!(snapshot.draft, "Keep this draft here", "{keys}");
            assert!(!snapshot.state.sending());
        });
    }
}

#[gpui::test]
fn selection_actions_copy_both_formats_and_quote_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, win) = selected_link(cx, 342., 320.);
    let clipboard = |win: &mut VisualTestContext| win.read_from_clipboard().and_then(|item| item.text()).unwrap();
    let source = "[Schedule](crowbar-thread://t-abc)";
    let step = |win: &mut VisualTestContext, expected: &str| {
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(node.label(), Some(expected));
        assert_eq!(node.role(), Role::Button);
    };
    step(win, "Copy");
    super::press_and_hold(win, "enter");
    assert_eq!(clipboard(win), "Check the tables");
    step(win, "Copy Markdown");
    super::press_and_hold(win, "space");
    assert_eq!(clipboard(win), source);
    step(win, "Quote");
    super::press_and_hold(win, "enter");
    view.read_with(win, |v, cx| {
        assert_eq!(v.quote_popover_snapshot().unwrap().markdown, source);
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.current_draft(), "Keep this draft");
        assert!(!agent.state().sending());
    });
}

fn quote_exhibition_link(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    let source = format!("[{}](https://example.org)", "Notes for the exhibition. ".repeat(12));
    let (view, win) = drawer(cx, &source);
    quote_first_reply(&view, win);
    (view, win)
}

fn quote_first_reply(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    use crate::drawer::selection::{SelectionPoint, ThreadSelection};
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let segment = v.quotes.last_frame.borrow().scope_segments("md-1")[0].clone();
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: 0,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint {
                    offset: segment.display_text.len(),
                    ..anchor
                },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            assert!(v.open_quote_popover_from_selection(w, cx));
        });
    });
    win.run_until_parked();
}

#[gpui::test]
fn adding_and_editing_a_quote_wait_for_its_comment_paste(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (view, win) = quote_exhibition_link(cx);
    win.simulate_resize(size(px(360.), px(384.)));
    for (button, words, complete) in [("Add", "See", "See"), ("Save", " page four", "See page four")] {
        if button == "Save" {
            let id = view.read_with(win, |v, cx| {
                v.model.read(cx).agent.render_snapshot().staged_quotes[0].id
            });
            click_drawer_control(&view, win, &format!("staged-quote:{id}"));
        }
        let field = view.read_with(win, |v, _| v.quote_comment_entity());
        field.update(win, |field, cx| {
            let delay = cx.background_executor().timer(Duration::from_secs(2));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                Some(words.into())
            });
            field.receive_comment_paste(read, cx);
        });
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(view.read_with(win, |v, _| v.has_quote_popover()), "{button}");
        let tree = crowbar_ui::assert_window_tree(win);
        assert!(tree.find(Role::Button, button).unwrap().disabled);
        assert!(tree.find(Role::Button, "Send message").is_none_or(|send| send.disabled));
        assert!(tree.find(Role::Status, "Pasting text…").is_some(), "{button}");
        if button == "Save" {
            view.read_with(win, |v, cx| {
                assert_eq!(v.model.read(cx).agent.composer_placeholder(), "Add an optional message");
            });
        } else {
            win.simulate_click(gpui::point(px(5.), px(5.)), Default::default());
            win.run_until_parked();
            assert!(view.read_with(win, |v, _| v.has_quote_popover()));
        }
        let target = if button == "Save" {
            "staged-quote-open-save"
        } else {
            "quote-card-confirm"
        };
        let center = win.debug_bounds(target).unwrap().center();
        win.simulate_mouse_move(center, None, Default::default());
        super::projects::show_tip(win);
        let enter_hint = win.debug_bounds("Tip: Enter").is_some();
        win.simulate_click(center, Default::default());
        win.run_until_parked();
        assert!(win.update(|w, cx| field.focus_handle(cx).is_focused(w)), "{button}");
        assert!(!enter_hint, "{button}");
        assert!(view.read_with(win, |v, _| v.has_quote_popover()));
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(button) && n.description() == Some("Pasting text…")),
            "{button}"
        );
        win.simulate_mouse_down(center, MouseButton::Left, Default::default());
        win.executor().advance_clock(Duration::from_secs(3));
        win.run_until_parked();
        win.simulate_mouse_up(center, MouseButton::Left, Default::default());
        win.run_until_parked();
        assert!(view.read_with(win, |v, _| v.has_quote_popover()));
        assert!(!super::projects::has(win, Role::Status, "Pasting text…"));
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes.len(), 1);
            assert_eq!(snap.staged_quotes[0].comment, complete);
            assert_eq!(snap.draft, "Keep this draft");
            assert!(!snap.state.sending());
        });
    }
}

#[gpui::test]
fn leaving_a_quote_edit_keeps_the_whole_comment_before_changing_threads(cx: &mut TestAppContext) {
    for paste in [false, true] {
        let (view, win) = editing_schedule(cx, paste);
        click_drawer_control(&view, win, "threads");
        if paste {
            assert!(view.read_with(win, |v, cx| !v.model.read(cx).agent.state().list_view()));
            assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
            win.executor().advance_clock(std::time::Duration::from_secs(3));
            win.run_until_parked();
            click_drawer_control(&view, win, "threads");
        }
        assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.state().list_view()));
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        assert_schedule_saved(&view, win);
    }
}

fn editing_schedule(cx: &mut TestAppContext, paste: bool) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    let (view, win) = selected_link(cx, 380., 800.);
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    start_comment(win);
    win.simulate_input("See");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let id = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].id
    });
    click_drawer_control(&view, win, &format!("staged-quote:{id}"));
    win.simulate_input(" page ");
    if paste {
        let field = view.read_with(win, |v, _| v.quote_comment_entity());
        field.update(win, |field, cx| {
            let delay = cx.background_executor().timer(std::time::Duration::from_secs(2));
            let read = cx.background_executor().spawn(async move {
                delay.await;
                Some("three".into())
            });
            field.receive_comment_paste(read, cx);
        });
    } else {
        win.simulate_input("three");
    }
    win.run_until_parked();
    assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
    (view, win)
}

fn assert_schedule_saved(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(!agent.state().list_view());
        assert_eq!(agent.state().thread(), Some("parent"));
        assert!(!v.has_quote_popover());
        assert_eq!(agent.render_snapshot().staged_quotes[0].comment, "See page three");
        assert_eq!(agent.current_draft(), "Keep this draft");
        assert!(!agent.state().sending());
    });
}

#[gpui::test]
fn putting_away_the_drawer_saves_a_staged_comment_with_its_own_draft(cx: &mut TestAppContext) {
    let (view, win) = editing_schedule(cx, false);
    let model = put_away(view, win);
    model.read_with(cx, |m, _| {
        let snap = m.agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, "See page three");
        assert_eq!(m.agent.draft_for("parent"), Some("Keep this draft"));
        assert!(!snap.state.sending());
    });
    let (view, win) = reopen(cx, model, false);
    assert_schedule_saved(&view, win);
    win.simulate_input(" here");
    assert_eq!(
        view.read_with(win, |v, cx| v.input.read(cx).text()),
        "Keep this draft here"
    );
}

fn put_away(view: Entity<AgentSurface>, win: &mut VisualTestContext) -> Entity<crate::model::Model> {
    win.update(|w, cx| {
        let model = view.read(cx).model.clone();
        model.update(cx, |m, _| m.agent_window = Some(w.window_handle()));
        view.update(cx, |v, cx| v.put_away(w, cx));
        model
    })
}

fn reopen(
    cx: &mut TestAppContext,
    model: Entity<crate::model::Model>,
    popped: bool,
) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    let width = if popped { 960. } else { 380. };
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, popped, cx));
    win.simulate_resize(size(px(width), px(800.)));
    win.update(|w, cx| {
        w.activate_window();
        model.update(cx, |m, _| m.agent_window = Some(w.window_handle()));
        view.update(cx, |v, cx| v.dispatch_intent(AgentIntent::DrawerOpened, w, cx));
    });
    win.run_until_parked();
    (view, win)
}

#[gpui::test]
fn the_pop_out_shortcut_keeps_the_quote_field_and_its_place_on_return(cx: &mut TestAppContext) {
    for editing in [true, false] {
        pop_out_quote(cx, editing);
    }
}

fn pop_out_quote(cx: &mut TestAppContext, editing: bool) {
    let (view, win) = if editing {
        editing_schedule(cx, false)
    } else {
        quote_exhibition_link(cx)
    };
    let model = win.update(|w, cx| {
        let model = view.read(cx).model.clone();
        model.update(cx, |m, _| m.agent_window = Some(w.window_handle()));
        model
    });
    let mut window = model.read_with(cx, |m, _| m.agent_window.unwrap());
    for popped in [true, false] {
        let mut win = VisualTestContext::from_window(window, cx);
        win.simulate_keystrokes("ctrl-o");
        win.run_until_parked();
        win.executor().advance_clock(std::time::Duration::from_millis(60));
        win.run_until_parked();
        window = model.read_with(cx, |m, _| {
            assert_eq!(m.drawer_place.popped, popped);
            let staged = m.agent.render_snapshot().staged_quotes;
            if editing {
                assert_eq!(staged[0].comment, "See");
            } else {
                assert!(staged.is_empty());
            }
            assert_eq!(m.agent.current_draft(), "Keep this draft");
            m.agent_window.unwrap()
        });
        let mut win = VisualTestContext::from_window(window, cx);
        win.simulate_resize(size(px(if popped { 980. } else { 380. }), px(800.)));
        win.run_until_parked();
        window
            .downcast::<AgentSurface>()
            .unwrap()
            .update(cx, |v, w, cx| {
                assert!(v.has_quote_popover());
                assert!(v.quote_comment_focused(w, cx));
                if popped {
                    let expected = if editing { "See page three" } else { "" };
                    assert_eq!(v.quote_comment_entity().read(cx).text(), expected);
                }
            })
            .unwrap();
        if popped {
            win.simulate_keystrokes("ctrl-a");
            win.simulate_input("Notes here");
            win.simulate_keystrokes("left left left left");
        }
    }
    let mut win = VisualTestContext::from_window(window, cx);
    win.simulate_input("go ");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        let snap = m.agent.render_snapshot();
        assert_eq!(snap.staged_quotes.len(), 1);
        assert_eq!(snap.staged_quotes[0].comment, "Notes go here");
        assert_eq!(snap.draft, "Keep this draft");
        assert!(!snap.state.sending());
    });
}

fn ferry_reply(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    super::thread_quotes::drawer_with(
        cx,
        json!([{"turn":1,"message":"How is the work going?","state":"done","answer":"Take the ferry at noon."}]),
    )
}

#[gpui::test]
fn reopening_a_comment_keeps_it_beside_the_same_words(cx: &mut TestAppContext) {
    for popped in [false, true] {
        let (view, win) = ferry_reply(cx);
        win.simulate_resize(size(px(380.), px(800.)));
        win.run_until_parked();
        quote_first_reply(&view, win);
        win.simulate_input("Keep the map.");
        win.simulate_keystrokes("left left left left");
        win.run_until_parked();
        let before = win.debug_bounds("quote-card-comment").unwrap();
        assert!(view.read_with(win, |v, _| v.quote_popover_snapshot().unwrap().place.is_some()));
        let model = put_away(view, win);
        let (view, win) = reopen(cx, model, popped);
        let current = win.debug_bounds("quote-card-comment").unwrap();
        if !popped {
            assert_eq!(current, before);
        }
        view.read_with(win, |v, _| {
            let frame = v.quotes.last_frame.borrow();
            let selection = v.quotes.selection.as_ref().unwrap();
            let bounds = frame.selection_bounds(selection).unwrap();
            assert!(bounds.bottom() <= current.top() || bounds.top() >= current.bottom());
            assert_eq!(frame.extract(selection).unwrap().plain, "Take the ferry at noon.");
        });
        win.simulate_input("paper ");
        view.read_with(win, |v, cx| {
            assert_eq!(v.quote_comment_entity().read(cx).text(), "Keep the paper map.");
        });
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert!(win.debug_bounds("selection-pill").is_some());
        view.read_with(win, |v, cx| {
            assert!(v.has_non_empty_selection());
            assert!(v.model.read(cx).agent.render_snapshot().staged_quotes.is_empty());
        });
    }
}

#[gpui::test]
fn opening_a_thread_waits_for_its_reply_before_restoring_the_highlight(cx: &mut TestAppContext) {
    let (view, win) = ferry_reply(cx);
    quote_first_reply(&view, win);
    win.simulate_input("Keep the map.");
    win.simulate_keystrokes("left left left left");
    win.run_until_parked();
    let before = win.debug_bounds("quote-card-comment").unwrap();
    let open = |thread: &str, win: &mut VisualTestContext| {
        win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::Open(thread.into()), w, cx)));
        win.run_until_parked();
        assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.state().loading()));
    };
    let loaded = |thread: &str, win: &mut VisualTestContext| {
        super::projects::deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":thread,"turns":[
                {"turn":1,"message":"How is the work going?","state":"done","answer":"Take the ferry at noon."}
            ]}),
        );
    };
    open("t-other", win);
    loaded("t-other", win);
    assert!(!view.read_with(win, |v, _| v.has_selection() || v.has_quote_popover()));
    open(super::thread_quotes::THREAD, win);
    assert_eq!(win.debug_bounds("quote-card-comment"), Some(before));
    assert!(!view.read_with(win, |v, _| v.has_selection()));
    loaded(super::thread_quotes::THREAD, win);
    assert_eq!(win.debug_bounds("quote-card-comment"), Some(before));
    assert!(view.read_with(win, |v, _| v.has_non_empty_selection()));
    win.simulate_input("paper ");
    view.read_with(win, |v, cx| {
        assert_eq!(v.quote_comment_entity().read(cx).text(), "Keep the paper map.");
        assert!(v.model.read(cx).agent.render_snapshot().staged_quotes.is_empty());
    });
}

#[gpui::test]
fn a_changed_reply_cannot_inherit_a_suspended_quotes_highlight(cx: &mut TestAppContext) {
    let (view, win) = ferry_reply(cx);
    quote_first_reply(&view, win);
    win.simulate_input("Keep the map.");
    let model = put_away(view, win);
    model.update(cx, |m, _| {
        m.agent.handle_event(
            parse_agent_event(
                &json!({"reply":"resumed","thread":super::thread_quotes::THREAD,"turns":[
                    {"turn":1,"message":"How is the work going?","state":"done","answer":"Take the train at noon."}
                ]}),
            )
            .unwrap(),
        );
    });
    let (view, win) = reopen(cx, model, false);
    assert!(shown(&view, win).contains("Take the train at noon."));
    win.simulate_input(" Again.");
    view.read_with(win, |v, cx| {
        assert!(!v.has_selection());
        assert_eq!(v.quote_popover_snapshot().unwrap().preview, "Take the ferry at noon.");
        assert_eq!(v.quote_comment_entity().read(cx).text(), "Keep the map. Again.");
    });
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(win.debug_bounds("selection-pill").is_none());
}

#[gpui::test]
fn reopening_a_quote_before_adding_it_returns_to_the_unsent_comment(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    win.simulate_input("Check the dates");
    let model = put_away(view, win);
    let (view, win) = reopen(cx, model, true);
    assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
    win.simulate_input(" again");
    view.read_with(win, |v, cx| {
        assert_eq!(v.quote_comment_entity().read(cx).text(), "Check the dates again");
        assert!(v.model.read(cx).agent.render_snapshot().staged_quotes.is_empty());
    });
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    let model = put_away(view, win);
    let (view, win) = reopen(cx, model, false);
    view.read_with(win, |v, cx| {
        assert!(!v.has_quote_popover());
        let snap = v.model.read(cx).agent.render_snapshot();
        assert!(snap.staged_quotes.is_empty());
        assert_eq!(snap.draft, "Keep this draft");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn a_reopened_comment_only_adds_its_quote_once_and_only_to_its_own_thread(cx: &mut TestAppContext) {
    for switched in [false, true] {
        let (view, win) = quote_exhibition_link(cx);
        win.simulate_input("Check the dates");
        let model = put_away(view, win);
        if switched {
            model.update(cx, |m, _| {
                m.agent
                    .handle_intent(AgentIntent::Action(ThreadAction::Open("t-abc".into())));
                m.agent.handle_event(
                    parse_agent_event(&json!({
                        "reply":"resumed", "thread":"t-abc", "turns":[]
                    }))
                    .unwrap(),
                );
            });
        }
        let (view, win) = reopen(cx, model, false);
        assert_eq!(view.read_with(win, |v, _| v.has_quote_popover()), !switched);
        if !switched {
            win.simulate_keystrokes("enter");
            win.run_until_parked();
        }
        let model = put_away(view, win);
        let (view, win) = reopen(cx, model, true);
        view.read_with(win, |v, cx| {
            assert!(!v.has_quote_popover());
            let agent = &v.model.read(cx).agent;
            let snap = agent.render_snapshot();
            assert!(!snap.state.sending());
            assert_eq!(agent.draft_for("parent"), Some("Keep this draft"));
            if switched {
                assert_eq!(snap.state.thread(), Some("t-abc"));
                assert!(snap.staged_quotes.is_empty());
            } else {
                assert_eq!(snap.staged_quotes.len(), 1);
                assert_eq!(snap.staged_quotes[0].comment, "Check the dates");
                assert!(snap.staged_quotes[0].markdown.contains("https://example.org"));
            }
        });
    }
}

#[gpui::test]
fn returning_to_an_unfinished_comment_in_a_short_drawer_keeps_its_text_capped(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    win.simulate_input("Check dates");
    let model = view.read_with(win, |v, _| v.model.clone());
    crate::ui::text_sizes::set(&model, 20, win);
    win.simulate_resize(size(px(360.), px(500.)));
    win.run_until_parked();
    for thread in ["t-abc", "parent"] {
        win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::Open(thread.into()), w, cx)));
        win.run_until_parked();
        super::projects::deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":thread,"turns":[
                {"turn":1,"message":"How is the work going?","state":"done","answer":thread}
            ]}),
        );
    }
    assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
    let (comment, drawer) = view.read_with(win, |v, cx| {
        (
            v.quote_comment_entity().read(cx).palette.text_size().px(),
            v.palette(cx).text_size().px(),
        )
    });
    assert_eq!((comment, drawer), (13, 13));
}

#[gpui::test]
fn visiting_another_thread_keeps_an_unfinished_comment_with_its_own_passage(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    win.simulate_input("Check dates");
    win.simulate_keystrokes("left left left left left");
    let model = put_away(view, win);
    let (view, win) = reopen(cx, model, false);
    let visit = |thread: &str, win: &mut VisualTestContext| {
        win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::Open(thread.into()), w, cx)));
        win.run_until_parked();
        super::projects::deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":thread,"turns":[
                {"turn":1,"message":"How is the work going?","state":"done","answer":thread}
            ]}),
        );
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.state.thread(), Some(thread));
            assert!(!snap.state.sending());
            assert!(snap.staged_quotes.is_empty());
        });
    };
    visit("t-abc", win);
    assert!(!view.read_with(win, |v, _| v.has_quote_popover()));
    win.simulate_input("Separate note");
    quote_first_reply(&view, win);
    win.simulate_input("See table");
    visit("parent", win);
    assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
    win.simulate_input("the ");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        let snap = agent.render_snapshot();
        assert_eq!(snap.staged_quotes.len(), 1);
        assert_eq!(snap.staged_quotes[0].comment, "Check the dates");
        assert!(snap.staged_quotes[0].markdown.contains("https://example.org"));
        assert_eq!(snap.draft, "Keep this draft");
        assert_eq!(agent.draft_for("t-abc"), Some("Separate note"));
        assert!(!snap.state.sending());
    });
    visit("t-abc", win);
    assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
    win.simulate_input(" two");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.staged_quotes.len(), 1);
        assert_eq!(snap.staged_quotes[0].comment, "See table two");
        assert_eq!(snap.staged_quotes[0].markdown, "t-abc");
        assert_eq!(snap.draft, "Separate note");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn reopening_a_drawer_does_not_restore_a_removed_quote_or_stage_an_empty_comment(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    let model = put_away(view, win);
    let (view, win) = reopen(cx, model, false);
    assert!(!view.read_with(win, |v, _| v.has_quote_popover()));
    assert!(view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes.is_empty()
    }));

    let (view, win) = editing_schedule(cx, true);
    let model = put_away(view, win);
    model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::ClearQuotes));
    let (view, win) = reopen(cx, model, false);
    win.executor().advance_clock(std::time::Duration::from_secs(3));
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert!(!v.has_quote_popover());
        assert!(v.model.read(cx).agent.render_snapshot().staged_quotes.is_empty());
        assert_eq!(v.input.read(cx).text(), "Keep this draft");
    });
}

#[gpui::test]
fn a_failed_quote_paste_needs_review_even_after_blur_or_reopening(cx: &mut TestAppContext) {
    for hide in [false, true] {
        let (view, win) = editing_schedule(cx, true);
        win.simulate_keystrokes("ctrl-a");
        win.executor().advance_clock(std::time::Duration::from_secs(3));
        win.run_until_parked();
        assert!(super::projects::has(win, Role::Status, "Paste failed. Try again."));
        let (view, win) = if hide {
            let model = put_away(view, win);
            reopen(cx, model, false)
        } else {
            (view, win)
        };
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        assert!(super::projects::has(win, Role::Status, "Paste failed. Try again."));
        assert!(
            crowbar_ui::assert_window_tree(win)
                .find(Role::Button, "Send message")
                .unwrap()
                .disabled
        );
        click_drawer_control(&view, win, "threads");
        assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            assert!(!snap.state.list_view());
            assert!(!snap.state.sending());
            assert_eq!(snap.staged_quotes[0].comment, "See");
            assert_eq!(snap.draft, "Keep this draft");
        });
        win.simulate_input("See page three");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_schedule_saved(&view, win);
    }
}

#[gpui::test]
fn hiding_a_quote_with_a_pending_paste_keeps_the_transfer_with_the_comment(cx: &mut TestAppContext) {
    for hidden in [true, false] {
        let (view, win) = editing_schedule(cx, true);
        let model = put_away(view, win);
        if hidden {
            cx.executor().advance_clock(std::time::Duration::from_secs(3));
            cx.run_until_parked();
        }
        let (view, win) = reopen(cx, model, !hidden);
        assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        assert_eq!(super::projects::has(win, Role::Status, "Pasting text…"), !hidden);
        win.executor().advance_clock(std::time::Duration::from_secs(3));
        win.run_until_parked();
        assert_eq!(
            view.read_with(win, |v, cx| v.quote_comment_entity().read(cx).text()),
            "See page three"
        );
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        assert_schedule_saved(&view, win);
    }
}

#[gpui::test]
fn selecting_text_while_editing_a_quote_keeps_the_comment(cx: &mut TestAppContext) {
    let (view, win) = editing_schedule(cx, false);
    select_schedule(&view, win);
    assert_schedule_saved(&view, win);
}

#[gpui::test]
fn leaving_a_quote_edit_in_the_middle_of_a_paste_saves_it_when_complete(cx: &mut TestAppContext) {
    let (view, win) = editing_schedule(cx, true);
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    assert!(view.read_with(win, |v, _| v.has_quote_popover()));
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.executor().advance_clock(std::time::Duration::from_secs(3));
    win.run_until_parked();
    assert_schedule_saved(&view, win);
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn returning_to_a_quote_before_the_paste_finishes_keeps_it_editable(cx: &mut TestAppContext) {
    for (cancel, key) in [(true, "shift-tab"), (false, "tab")] {
        let (view, win) = editing_schedule(cx, true);
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        win.simulate_keystrokes(key);
        win.run_until_parked();
        assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        if cancel {
            win.simulate_keystrokes("escape");
            win.run_until_parked();
        }
        win.executor().advance_clock(std::time::Duration::from_secs(3));
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert_eq!(v.has_quote_popover(), !cancel);
            let snap = v.model.read(cx).agent.render_snapshot();
            assert_eq!(snap.staged_quotes[0].comment, "See");
            assert_eq!(snap.draft, "Keep this draft");
            assert!(!snap.state.sending());
        });
        if !cancel {
            assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            assert_schedule_saved(&view, win);
        }
    }
}

#[gpui::test]
fn a_paste_that_cannot_replace_a_new_selection_leaves_the_comment_for_review(cx: &mut TestAppContext) {
    for key in ["tab", "enter"] {
        let (view, win) = editing_schedule(cx, true);
        win.simulate_keystrokes("ctrl-a");
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
        assert_eq!(view.read_with(win, |v, cx| v.input.read(cx).text()), "Keep this draft");
        win.executor().advance_clock(std::time::Duration::from_secs(3));
        win.run_until_parked();
        view.read_with(win, |v, cx| {
            assert!(v.has_quote_popover());
            let field = v.quote_comment_entity();
            assert_eq!(field.read(cx).comment_paste_status(), Some("Paste failed. Try again."));
            assert_eq!(field.read(cx).text(), "See page ");
            assert_eq!(v.model.read(cx).agent.render_snapshot().staged_quotes[0].comment, "See");
        });
        assert!(super::projects::has(win, Role::Status, "Paste failed. Try again."));
        assert!(!super::projects::has(win, Role::Status, "Pasting text…"));
        assert!(super::projects::has(win, Role::Label, "Source, This thread"));
        view.read_with(win, |v, cx| {
            for (name, p) in crate::theme::nullkeel_palettes() {
                for fill in [p.elevated(), super::super::quotes::open_quote_fill(p)] {
                    let ink = v.quote_card().hint_ink(p, fill, cx);
                    assert_eq!(ink, crowbar_theme::ensure_contrast(p.warning(), fill, 4.5), "{name}");
                    assert!(crowbar_theme::contrast_ratio(ink, fill) >= 4.5, "{name}");
                }
            }
        });
        assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
        let tree = crowbar_ui::assert_window_tree(win);
        let send = tree.find(Role::Button, "Send message").unwrap();
        assert!(send.disabled);
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Send message")
                    && n.description() == Some("Review the quote before sending"))
        );
        win.simulate_keystrokes(key);
        win.run_until_parked();
        assert!(win.update(|w, cx| view.read(cx).quote_comment_focused(w, cx)));
        assert_eq!(view.read_with(win, |v, cx| v.input.read(cx).text()), "Keep this draft");
        win.simulate_input("See page three");
        win.run_until_parked();
        assert!(!super::projects::has(win, Role::Status, "Paste failed. Try again."));
        assert!(super::projects::has(win, Role::Label, "Source, This thread"));
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_schedule_saved(&view, win);
        assert!(
            !crowbar_ui::assert_window_tree(win)
                .find(Role::Button, "Send message")
                .unwrap()
                .disabled
        );
    }
}

#[gpui::test]
fn confirming_a_quote_after_the_destination_changes_never_stages_it_elsewhere(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    win.simulate_input("For the exhibition");
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.model.update(cx, |m, _| {
                m.agent
                    .handle_intent(AgentIntent::Action(ThreadAction::Open("t-abc".into())));
                m.agent.handle_event(
                    parse_agent_event(&json!({
                        "reply":"resumed", "thread":"t-abc", "turns":[]
                    }))
                    .unwrap(),
                );
            });
            assert!(v.has_quote_popover());
            v.confirm_quote_popover(w, cx);
            assert!(!v.has_quote_popover());
            let agent = &v.model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some("t-abc"));
            assert!(agent.render_snapshot().staged_quotes.is_empty());
            assert!(agent.current_draft().is_empty());
            assert_eq!(agent.draft_for("parent"), Some("Keep this draft"));
        });
    });
}

#[gpui::test]
fn adding_a_quote_keeps_typing_in_the_original_message(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    win.simulate_input("See page 4.");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    win.simulate_input(" and continue");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, "See page 4.");
        assert_eq!(snap.draft, "Keep this draft and continue");
        assert!(!snap.state.sending());
    });
}

#[gpui::test]
fn a_long_code_language_keeps_close_and_paste_feedback_in_reach(cx: &mut TestAppContext) {
    let language = "language".repeat(32);
    for width in [320., 360.] {
        let (view, win) = drawer(cx, &format!("```{language}\nReview the dates\n```"));
        win.simulate_resize(size(px(width), px(640.)));
        win.run_until_parked();
        let line = view.read_with(win, |v, _| {
            v.quotes
                .last_frame
                .borrow()
                .segments
                .iter()
                .find(|s| s.display_text == "Review the dates")
                .unwrap()
                .bounds
        });
        let left = gpui::point(line.left() + px(1.), line.center().y);
        let right = gpui::point(line.right() - px(1.), line.center().y);
        win.simulate_mouse_down(left, MouseButton::Left, Default::default());
        win.simulate_mouse_move(right, MouseButton::Left, Default::default());
        win.simulate_mouse_up(right, MouseButton::Left, Default::default());
        win.run_until_parked();
        click_drawer_control(&view, win, "selection-quote");
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let tree = crowbar_ui::assert_window_tree(win);
        let close = tree.find(Role::Button, "Close quote").unwrap().bounds.unwrap();
        assert!(
            close.x1 <= f64::from(width) * scale && close.x1 - close.x0 >= 20. * scale,
            "{close:?}"
        );
        win.simulate_input("Check this");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let id = view.read_with(win, |v, cx| {
            let snap = v.model.read(cx).agent.render_snapshot();
            let quote = &snap.staged_quotes[0];
            assert_eq!(quote.code_language.as_ref(), Some(&language));
            assert!(quote.markdown.contains(&language));
            quote.id
        });
        click_drawer_control(&view, win, &format!("staged-quote:{id}"));
        let tree = crowbar_ui::assert_window_tree(win);
        let source = tree.find(Role::Label, "Source, This thread").unwrap().bounds.unwrap();
        assert!(source.x1 - source.x0 >= 40. * scale, "{source:?}");
        let field = view.read_with(win, |v, _| v.quote_comment_entity());
        field.update(win, |field, cx| {
            field.receive_comment_paste(gpui::Task::ready(None), cx);
        });
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        let warning = tree
            .find(Role::Status, "Paste failed. Try again.")
            .unwrap()
            .bounds
            .unwrap();
        let source = tree.find(Role::Label, "Source, This thread").unwrap().bounds.unwrap();
        assert!(
            warning.x0 >= 0. && warning.x1 <= source.x0 && source.x1 <= f64::from(width) * scale,
            "{warning:?} {source:?}"
        );
        assert!(source.x1 - source.x0 >= 40. * scale, "{source:?}");
    }
}

#[gpui::test]
fn a_long_link_and_comment_leave_the_quote_actions_inside_the_drawer(cx: &mut TestAppContext) {
    for (width, height, action) in [(320., 320., "Add"), (360., 384., "Cancel"), (480., 800., "Add")] {
        let (view, win) = quote_exhibition_link(cx);
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let note = "Please review.\n".repeat(12);
        win.simulate_input(&note);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let field = tree
            .find(Role::MultilineTextInput, "Quote comment")
            .unwrap()
            .bounds
            .unwrap();
        for label in ["Add", "Cancel"] {
            let bounds = tree.find(Role::Button, label).unwrap().bounds.unwrap();
            assert!(field.y1 < bounds.y0, "{height} {field:?} overlaps {label} {bounds:?}");
            assert!(bounds.x0 >= 0. && bounds.x1 <= f64::from(width) * scale);
            assert!(
                bounds.y0 >= 0. && bounds.y1 <= f64::from(height) * scale,
                "{height} {bounds:?}"
            );
        }
        assert_eq!(super::focus_button(win, action), if action == "Add" { 2 } else { 3 });
        super::press_and_hold(win, "enter");
        if action == "Add" {
            win.simulate_input(" and continue");
            win.run_until_parked();
        }
        view.read_with(win, |v, cx| {
            assert!(!v.has_quote_popover());
            let snap = v.model.read(cx).agent.render_snapshot();
            assert!(!snap.state.sending());
            assert_eq!(
                snap.draft,
                if action == "Add" {
                    "Keep this draft and continue"
                } else {
                    "Keep this draft"
                }
            );
            if action == "Add" {
                assert_eq!(snap.staged_quotes.len(), 1);
                assert_eq!(snap.staged_quotes[0].comment, note);
                assert!(snap.staged_quotes[0].markdown.contains("https://example.org"));
            } else {
                assert!(snap.staged_quotes.is_empty());
            }
        });
    }
}

#[gpui::test]
fn private_draft_quote_comments_refuse_key_pastes_before_insertion(cx: &mut TestAppContext) {
    for asynchronous in [false, true] {
        let (view, win) = quote_exhibition_link(cx);
        let field = view.read_with(win, |v, _| v.quote_comment_entity());
        let key = format!("ghp_{}", "a".repeat(36));
        field.update(win, |field, cx| {
            field.paste_text("Check this", cx);
            if asynchronous {
                field.receive_comment_paste(gpui::Task::ready(Some(key.clone())), cx);
            } else {
                field.paste_text(&key, cx);
            }
        });
        win.run_until_parked();
        view.read_with(win, |_, cx| {
            assert_eq!(field.read(cx).text(), "Check this");
            assert!(
                field
                    .read(cx)
                    .comment_paste_status()
                    .is_some_and(|notice| notice.contains("key"))
            );
        });
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(!tree.nodes.iter().any(|(_, n)| {
            [n.label(), n.description(), n.value()]
                .into_iter()
                .flatten()
                .any(|s| s.contains(&key))
        }));
    }
}

#[gpui::test]
fn a_quote_refuses_a_key_completed_by_paste_even_when_more_typing_follows(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    let field = view.read_with(win, |v, _| v.quote_comment_entity());
    field.update(win, |field, cx| {
        field.paste_text("Check ghp_", cx);
        let delay = cx.background_executor().timer(std::time::Duration::from_secs(1));
        let read = cx.background_executor().spawn(async move {
            delay.await;
            Some("a".repeat(36))
        });
        field.receive_comment_paste(read, cx);
    });
    win.simulate_input("notes");
    win.executor().advance_clock(std::time::Duration::from_secs(2));
    win.run_until_parked();
    view.read_with(win, |_, cx| {
        assert_eq!(field.read(cx).text(), "Check ghp_notes");
        assert!(
            field
                .read(cx)
                .comment_paste_status()
                .is_some_and(|notice| notice.contains("key"))
        );
    });
}

#[gpui::test]
fn private_draft_comment_edits_and_pastes_cannot_repeat_an_attached_value(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    let sample = "example-value";
    let field = view.read_with(win, |v, _| v.quote_comment_entity());
    win.update(|_, cx| {
        view.read(cx).model.clone().update(cx, |model, _| {
            model.agent.handle_intent(AgentIntent::StageSecrets(
                [("Service".into(), crowbar_protocol::lever::SecretValue::new(sample))].into(),
            ));
            assert_eq!(model.agent.staged_secrets().len(), 1);
        });
    });
    field.update(win, |field, cx| field.paste_text("See ", cx));
    for paste in [false, true] {
        if paste {
            field.update(win, |field, cx| {
                field.receive_comment_paste(gpui::Task::ready(Some(sample.into())), cx);
            });
        } else {
            win.simulate_input(sample);
        }
        win.run_until_parked();
        view.read_with(win, |_, cx| {
            assert_eq!(field.read(cx).text(), "See ");
            assert!(
                field
                    .read(cx)
                    .comment_paste_status()
                    .is_some_and(|notice| notice.contains("secret"))
            );
        });
    }
}

#[gpui::test]
fn private_draft_reopening_a_comment_keeps_a_word_staged_in_another_thread(cx: &mut TestAppContext) {
    let (view, win) = quote_exhibition_link(cx);
    let comment = "Compare staging with production.";
    win.simulate_input(comment);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let id = view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().staged_quotes[0].id
    });
    let visit = |thread: &str, win: &mut VisualTestContext| {
        win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::Open(thread.into()), w, cx)));
        win.run_until_parked();
        super::projects::deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":thread,"turns":[
                {"turn":1,"message":"How is the work going?","state":"done","answer":thread}
            ]}),
        );
    };
    visit("t-abc", win);
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch_intent(
                AgentIntent::StageSecrets(
                    [("Service".into(), crowbar_protocol::lever::SecretValue::new("staging"))].into(),
                ),
                w,
                cx,
            );
            assert_eq!(v.model.read(cx).agent.staged_secrets().len(), 1);
        });
    });
    visit("parent", win);
    click_drawer_control(&view, win, &format!("staged-quote:{id}"));
    view.read_with(win, |v, cx| {
        assert_eq!(v.quote_comment_entity().read(cx).text(), comment);
    });
    win.simulate_input(" Check both.");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let snap = v.model.read(cx).agent.render_snapshot();
        assert_eq!(snap.staged_quotes[0].comment, format!("{comment} Check both."));
        assert!(snap.staged_secrets.is_empty());
    });
}
