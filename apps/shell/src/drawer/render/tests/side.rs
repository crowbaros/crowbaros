use super::{child_drawer, click_drawer_control};
use crate::agent::{AgentIntent, ThreadAction, wire::parse_agent_event};
use crate::drawer::AgentSurface;
use gpui::{Entity, Focusable, MouseButton, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

fn parent() -> Value {
    json!({"thread":"parent","title":"Plan","cwd":"/work","working":true,
        "instance":"work","model":"example","effort":"high",
        "turns":[{"turn":1,"message":"Check dates","answer":"Our meeting is on Monday afternoon.","state":"working"}]})
}

fn setup(cx: &mut TestAppContext, side: bool) -> Entity<crate::model::Model> {
    setup_with(cx, side, parent())
}

fn setup_with(cx: &mut TestAppContext, side: bool, record: Value) -> Entity<crate::model::Model> {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        let mut source = parent();
        source["reply"] = json!("resumed");
        let mut rows = vec![
            json!({"thread":"parent","title":"Plan","working":true,"turns":1,"cwd":"/work",
                                "instance":"work","model":"example","effort":"high"}),
        ];
        for thread in ["one", "two"] {
            rows.push(
                json!({"thread":thread,"title":format!("Question {thread}"),"working":true,
                "side":{"thread":"parent","turn":1,"independent":false,"context":"handoff"}}),
            );
        }
        m.agent
            .handle_event(parse_agent_event(&json!({"event":"threads","threads":rows})).unwrap());
        m.agent.handle_event(parse_agent_event(&source).unwrap());
        m.agent.handle_intent(AgentIntent::DraftChanged("Keep my draft".into()));
        if side {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("one".into())));
            for frame in [
                json!({"reply":"resumed","thread":"one","cwd":"/work","working":true,
                    "side":{"thread":"parent","turn":1,"independent":false,"context":"handoff"},
                    "instance":"work","model":"example","effort":"high","mode":"read-only+never",
                    "turns":[{"turn":1,"message":"Which week?","answer":"The first week of May.","state":"working"}]}),
                json!({"reply":"task-parent","thread":"parent","parent":record}),
            ] {
                m.agent.handle_event(parse_agent_event(&frame).unwrap());
            }
            m.agent
                .handle_intent(AgentIntent::DraftChanged("Keep my Side draft".into()));
        }
    });
    model
}

fn visible(view: &Entity<AgentSurface>, win: &mut VisualTestContext, id: &str) -> bool {
    view.read_with(win, |v, _| {
        v.frame.borrow().controls.iter().any(|(key, _, _)| key == id)
    })
}

fn select(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    let (start, end) = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("md-1")[0];
        let bounds = crate::drawer::selection::selection_rects(&segment.layout, 0..segment.display_text.len())[0];
        (bounds.center(), gpui::point(bounds.right(), bounds.center().y))
    });
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(view.read_with(win, |v, _| v.has_non_empty_selection()));
}

#[gpui::test]
fn live_side_has_back_parent_and_list_at_the_drawers_existing_breakpoints(cx: &mut TestAppContext) {
    let model = setup(cx, true);
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 1400., false, cx));
    for (width, beside, list) in [
        (360., false, false),
        (759., false, false),
        (760., true, false),
        (1023., true, false),
        (1024., true, true),
        (1400., true, true),
        (360., false, false),
    ] {
        win.simulate_resize(size(px(width), px(860.)));
        win.run_until_parked();
        for id in ["side-back", "ask-promotion", "side-threads:0", "stop"] {
            assert!(visible(&view, win, id), "Missing {id} at {width}");
        }
        for id in ["side", "root-allowance", "make-project"] {
            assert!(!visible(&view, win, id), "Unexpected {id} at {width}");
        }
        for (id, expected) in [
            ("resize-review", beside),
            ("stop-parent", beside),
            ("resize-threads", list),
            ("thread:parent", list),
        ] {
            assert_eq!(visible(&view, win, id), expected, "{id} at {width}");
        }
        assert!(!visible(&view, win, "thread:one"));
        assert!(!visible(&view, win, "thread:two"));
        model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep my Side draft"));
    }
    let identity = crowbar_ui::capture_window_tree(win).unwrap();
    let access = crate::agent::mode_name("read-only+never", &[]);
    assert!(identity.nodes.iter().any(|(_, n)| n.label() == Some(access.as_str())));
    for text in [
        "Recent text through parent turn 1. Files, shares and tools omitted.",
        "Works in /work, the same folder as its parent.",
    ] {
        assert!(
            identity
                .nodes
                .iter()
                .any(|(_, n)| n.value() == Some(text) || n.label() == Some(text)),
            "{text}"
        );
    }
    assert!(
        identity
            .nodes
            .iter()
            .any(|(_, n)| { n.label() == Some("Switch Side (1)") && n.is_expanded() == Some(false) })
    );
    click_drawer_control(&view, win, "side-threads:0");
    assert!(visible(&view, win, "side-open:two"));
    let switcher = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        switcher
            .nodes
            .iter()
            .any(|(_, n)| { n.label() == Some("Hide Side threads") && n.is_expanded() == Some(true) })
    );
    click_drawer_control(&view, win, "side-back");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("parent"));
        assert_eq!(m.agent.current_draft(), "Keep my draft");
        assert_eq!(m.agent.draft_for("one"), Some("Keep my Side draft"));
    });
}

#[gpui::test]
fn pressing_side_and_back_without_typing_discards_the_empty_draft(cx: &mut TestAppContext) {
    assert!(
        gpui::AssetSource::load(&crate::ui::Assets, "ask-side")
            .unwrap()
            .is_some()
    );
    let model = setup(cx, false);
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(800.)));
    win.run_until_parked();
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let side = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == gpui::Role::Button && node.label() == Some("Ask in Side"))
        .unwrap();
    assert_eq!(
        side.1.description(),
        Some("Ask or get something done alongside this conversation")
    );
    click_drawer_control(&view, win, "side");
    model.read_with(win, |m, _| assert_eq!(m.agent.state().side_parent(), Some("parent")));
    let draft = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        draft
            .nodes
            .iter()
            .any(|(_, n)| n.role() == gpui::Role::Heading && n.label() == Some("Ask in Side"))
    );
    assert!(
        !draft
            .nodes
            .iter()
            .any(|(_, n)| n.role() == gpui::Role::Button && n.label() == Some("Open Lever Settings"))
    );
    assert!(draft.nodes.iter().any(|(_, n)| n.label() == Some("Parent’s access")));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    click_drawer_control(&view, win, "side-back");
    model.read_with(win, |m, _| {
        assert!(m.agent.render_snapshot().unsent_threads.is_empty());
        assert_eq!(m.agent.current_draft(), "Keep my draft");
    });
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn unsent_side_questions_are_drafts_in_the_parent_and_the_switcher(cx: &mut TestAppContext) {
    for saved in [false, true] {
        let model = setup(cx, false);
        if !saved {
            model.update(cx, |m, _| {
                let remove = json!({"event":"thread-changes","removed":["one","two"],"threads":[]});
                m.agent.handle_event(parse_agent_event(&remove).unwrap());
            });
        }
        let surface = model.clone();
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(800.)));
        win.run_until_parked();
        click_drawer_control(&view, win, "side");
        win.simulate_input("When?");
        win.run_until_parked();
        let draft = model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "When?");
            m.agent.render_snapshot().active_unsent.unwrap()
        });
        let return_to_parent = |win: &mut VisualTestContext| {
            click_drawer_control(&view, win, "side-back");
            model.update(win, |m, cx| {
                let mut source = parent();
                source["reply"] = json!("resumed");
                m.agent.handle_event(parse_agent_event(&source).unwrap());
                cx.notify();
            });
            win.run_until_parked();
        };
        return_to_parent(win);
        let label = if saved {
            "2 Side threads · 1 draft"
        } else {
            "1 Side draft"
        };
        for parent_view in [true, false] {
            if !parent_view {
                click_drawer_control(&view, win, "side");
            }
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some(label) && n.is_expanded() == Some(false)),
                "{label}"
            );
            assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("Switch Side (1)")));
        }
        win.simulate_input("Where?");
        win.run_until_parked();
        click_drawer_control(&view, win, "side-threads:0");
        let expanded = if saved { "Hide Side list" } else { "Hide Side drafts" };
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(expanded) && n.is_expanded() == Some(true))
        );
        click_drawer_control(&view, win, &format!("side-open:{draft}"));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "When?");
            assert!(!m.agent.state().sending());
            assert_eq!(m.agent.draft_for("parent"), Some("Keep my draft"));
        });
        return_to_parent(win);
        let plural = if saved {
            "2 Side threads · 2 drafts"
        } else {
            "2 Side drafts"
        };
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(plural) && n.is_expanded() == Some(false))
        );
    }
}

#[gpui::test]
fn selected_text_moves_only_into_the_chosen_composer(cx: &mut TestAppContext) {
    for from_side in [false, true] {
        let model = setup(cx, from_side);
        let surface = model.clone();
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(800.)));
        win.run_until_parked();
        select(&view, win);
        let id = if from_side {
            "add-to-conversation"
        } else {
            "ask-in-side"
        };
        click_drawer_control(&view, win, id);
        model.read_with(win, |m, _| {
            let snapshot = m.agent.render_snapshot();
            assert_eq!(snapshot.staged_quotes.len(), 1, "{id}");
            assert!(!snapshot.staged_quotes[0].preview.is_empty());
            assert!(!m.agent.state().sending());
            assert_eq!(m.agent.draft_for("parent"), Some("Keep my draft"));
            if from_side {
                assert_eq!(m.agent.state().thread(), Some("parent"));
                assert_eq!(m.agent.current_draft(), "Keep my draft");
            } else {
                assert_eq!(m.agent.state().side_parent(), Some("parent"));
                assert_eq!(m.agent.current_draft(), "");
            }
        });
    }
}

#[gpui::test]
fn parent_details_and_person_search_keep_the_same_attached_threads(cx: &mut TestAppContext) {
    let model = setup(cx, false);
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(800.)));
    win.run_until_parked();
    click_drawer_control(&view, win, "side-threads:0");
    for id in ["side-open:one", "side-open:two"] {
        assert!(visible(&view, win, id));
    }
    model.read_with(win, |m, _| {
        let snapshot = m.agent.render_snapshot();
        let ids = |query| {
            crate::drawer::rows::groups(&snapshot, query)
                .into_iter()
                .flat_map(|group| group.threads)
                .map(|t| t.thread.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(""), ["parent"]);
        assert_eq!(ids("question"), ["one", "two"]);
        assert_eq!(ids("question two"), ["two"]);
    });
    click_drawer_control(&view, win, "side-open:two");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("two"));
        assert_eq!(m.agent.draft_for("parent"), Some("Keep my draft"));
    });
}

#[test]
fn an_older_parent_stays_selected_and_on_the_first_page_beside_its_side() {
    let mut cx = TestAppContext::single();
    let model = setup(&mut cx, true);
    model.update(&mut cx, |m, _| {
        let newer = (0..6)
            .map(|i| json!({"thread":format!("newer-{i}"),"title":format!("Newer {i}"),"updated":100 + i}))
            .collect::<Vec<_>>();
        let event = json!({"event":"thread-changes","removed":[],"threads":newer});
        m.agent.handle_event(parse_agent_event(&event).unwrap());
    });
    model.read_with(&cx, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("one"));
        let snapshot = m.agent.render_snapshot();
        let mut groups = crate::drawer::rows::groups(&snapshot, "");
        let group = &mut groups[0];
        assert_eq!(group.selected, Some("parent"));
        group.page(Some(0), &[], None);
        assert!(group.threads.iter().any(|t| t.thread == "parent"));
        assert_eq!(group.threads.len(), 6);
    });
}

#[gpui::test]
fn a_sender_stays_with_the_message_and_the_steer_in_the_parent_pane(cx: &mut TestAppContext) {
    let sender = json!({"thread":"two","title":"Question two","turn":1});
    let mut record = parent();
    record["turns"][0] = json!({"turn":1,"message":"Check dates","sender":sender,"state":"done",
        "steered":[{"text":"Only weekdays","at":0,"sender":sender}],"answer":"Monday."});
    let model = setup_with(cx, true, record);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1400., false, cx));
    for width in [760., 1024.] {
        win.simulate_resize(size(px(width), px(860.)));
        win.run_until_parked();
        for (scope, bubble) in [
            ("parent-user-1", "bubble-parent-user-1"),
            ("parent-steer-1-0", "bubble-parent-steer-1-0"),
        ] {
            let link = super::projects::control_bounds(&view, win, &format!("message-sender:{scope}")).unwrap();
            let message = win.debug_bounds(bubble).unwrap();
            let link_border = px(1.);
            assert_eq!(
                message.top() - link.bottom() - link_border,
                px(4.),
                "{scope} at {width}"
            );
        }
    }
}

#[gpui::test]
fn the_parent_beside_side_shows_a_sent_thread_quote_as_the_conversation_does(cx: &mut TestAppContext) {
    let sent = "From thread \"Plan\" (message: crowbar-thread://t-5ce#turn-1-reply, \
                text before: \"Our \", text after: \" is late\"):\n> meeting\n\nWhen?";
    let mut record = parent();
    record["turns"][0]["message"] = json!(sent);
    let model = setup_with(cx, true, record);
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 1400., false, cx));
    win.simulate_resize(size(px(1024.), px(860.)));
    win.run_until_parked();
    let shown = view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .scope_segments("parent-user-1")
            .iter()
            .map(|segment| segment.display_text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    });
    assert!(shown.contains("Our meeting is late"), "{shown}");
    assert!(shown.contains("When?"), "{shown}");
    assert!(!shown.contains("text before"), "{shown}");
}

#[gpui::test]
fn a_quote_from_the_parent_beside_side_names_the_parent_thread_and_its_message(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::ForkMessage;

    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let parent = json!({"thread":"t-9a","title":"Plan","cwd":"/work","working":false,
        "instance":"work","model":"example","effort":"high",
        "turns":[{"turn":1,"message":"Check dates","answer":"Our meeting is on Monday.","state":"done",
            "steered":[{"text":"Only weekdays","at":0,"order":2}]}]});
    model.update(cx, |m, _| {
        let rows = json!([
            {"thread":"t-9a","title":"Plan","turns":1,"cwd":"/work","instance":"work","model":"example","effort":"high"},
            {"thread":"t-9b","title":"Question","working":true,
             "side":{"thread":"t-9a","turn":1,"independent":false,"context":"handoff"}}
        ]);
        m.agent
            .handle_event(parse_agent_event(&json!({"event":"threads","threads":rows})).unwrap());
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("t-9b".into())));
        for frame in [
            json!({"reply":"resumed","thread":"t-9b","cwd":"/work","working":true,
                "side":{"thread":"t-9a","turn":1,"independent":false,"context":"handoff"},
                "instance":"work","model":"example","effort":"high","mode":"read-only+never",
                "turns":[{"turn":1,"message":"Which week?","answer":"May.","state":"working"}]}),
            json!({"reply":"task-parent","thread":"t-9a","parent":parent}),
        ] {
            m.agent.handle_event(parse_agent_event(&frame).unwrap());
        }
    });
    let surface = model.clone();
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 1400., false, cx));
    win.simulate_resize(size(px(1024.), px(860.)));
    win.run_until_parked();
    let scopes: Vec<String> = view.read_with(win, |v, _| {
        let mut scopes: Vec<String> = v
            .quotes
            .last_frame
            .borrow()
            .segments
            .iter()
            .map(|s| s.scope.clone())
            .filter(|scope| scope.starts_with("parent-"))
            .collect();
        scopes.dedup();
        scopes
    });
    let mut seen = Vec::new();
    for scope in scopes {
        let segment = view.read_with(win, |v, _| {
            v.quotes.last_frame.borrow().scope_segments(&scope)[0].clone()
        });
        win.update(|_, cx| {
            view.update(cx, |v, _| {
                let at = crate::drawer::selection::SelectionPoint {
                    segment: segment.segment_ix,
                    offset: 0,
                };
                v.quotes.selection = Some(crate::drawer::selection::ThreadSelection {
                    scope: scope.clone(),
                    anchor: at,
                    head: crate::drawer::selection::SelectionPoint {
                        offset: segment.display_text.len(),
                        ..at
                    },
                    granularity: Default::default(),
                    anchor_word: 0..0,
                    anchor_snippet: None,
                    tail_snippet: None,
                });
            });
        });
        let quote = view.read_with(win, |v, cx| v.selection_quote(v.model.read(cx).agent.state()).unwrap());
        let place = quote.place.unwrap_or_else(|| panic!("no place for {scope}"));
        assert_eq!(place.thread, "t-9a", "{scope}");
        seen.push((quote.extracted.plain, place.point.map(|point| point.message)));
        assert_eq!(place.point.map(|point| point.turn), Some(1), "{scope}");
    }
    for expected in [
        ("Check dates".to_string(), Some(ForkMessage::Message)),
        ("Only weekdays".to_string(), Some(ForkMessage::Steer(0))),
        ("Our meeting is on Monday.".to_string(), Some(ForkMessage::Reply)),
    ] {
        assert!(seen.contains(&expected), "{seen:?}");
    }
}

#[gpui::test]
fn a_side_explains_the_shared_copy_before_sending_and_before_making_it_independent(cx: &mut TestAppContext) {
    for (sent, cwd) in [(false, "/work"), (false, "/work/Notes"), (true, "/work")] {
        let model = setup(cx, sent);
        model.update(cx, |m, _| {
            let mut rows = vec![json!({"thread":"parent","title":"Plan","working":true,"turns":1,"cwd":cwd,
                "instance":"work","model":"example","effort":"high","copy_id":"c-one","copy_path":"/work","copy_source":"/book"})];
            if sent {
                rows.push(json!({"thread":"one","title":"When?","working":true,"cwd":"/work",
                    "side":{"thread":"parent","turn":1,"independent":false,"context":"handoff"},
                    "copy_id":"c-one","copy_path":"/work","copy_source":"/book"}));
            }
            m.agent.handle_event(parse_agent_event(&json!({"event":"threads","threads":rows})).unwrap());
            if cwd != "/work" {
                let mut direct = parent();
                direct["reply"] = json!("resumed");
                direct["cwd"] = json!(cwd);
                m.agent.handle_event(parse_agent_event(&direct).unwrap());
            }
        });
        let surface = model.clone();
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(850.)));
        win.run_until_parked();
        if !sent {
            click_drawer_control(&view, win, "side");
        }
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Shares the parent’s copy. Both threads see the same edits."))
        );
        if sent {
            click_drawer_control(&view, win, "ask-promotion");
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            assert!(tree.nodes.iter().any(|(_, n)| {
                n.label().is_some_and(|label| {
                    label.contains("It stays in the same copy.")
                        && label.contains("asks first and only reads until you pick another mode")
                })
            }));
            assert!(visible(&view, win, "confirm-promotion"));
            click_drawer_control(&view, win, "cancel-promotion");
            assert!(visible(&view, win, "ask-promotion"));
        }
        click_drawer_control(&view, win, "side-back");
        model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep my draft"));
    }
}

#[gpui::test]
fn an_independent_side_keeps_its_copy_when_the_parent_moves_elsewhere(cx: &mut TestAppContext) {
    let model = setup(cx, true);
    model.update(cx, |m, _| {
        let rows = json!({"event":"threads","threads":[
            {"thread":"parent","title":"Plan","cwd":"/other","turns":1},
            {"thread":"one","title":"When?","working":true,"cwd":"/work",
             "side":{"thread":"parent","turn":1,"independent":true,"context":"handoff"},
             "copy_id":"c-one","copy_path":"/work","copy_source":"/book"}
        ]});
        m.agent.handle_event(parse_agent_event(&rows).unwrap());
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(850.)));
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Works in the same managed copy it started in."))
    );
    assert!(!tree.nodes.iter().any(|(_, n)| {
        n.label()
            .is_some_and(|label| label.contains("Both threads see the same edits."))
    }));
    assert!(!visible(&view, win, "ask-promotion"));
}
