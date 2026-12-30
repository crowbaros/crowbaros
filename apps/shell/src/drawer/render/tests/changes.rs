use super::{child_drawer, click_drawer_control};
use crate::{
    agent::{AgentIntent, wire::parse_agent_event},
    drawer::{AgentSurface, controls_on_display, selection::selection_rects},
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

fn receive(view: &Entity<AgentSurface>, win: &mut VisualTestContext, reply: Value) {
    win.update(|w, cx| {
        view.read(cx).model.clone().update(cx, |m, _| {
            m.agent.handle_event(parse_agent_event(&reply).unwrap());
        });
        w.refresh();
    });
    win.run_until_parked();
}

fn check_button(win: &mut VisualTestContext, label: &str, open: bool) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| { n.role() == Role::Button && n.label() == Some(label) && n.is_expanded() == Some(open) }),
        "{label}"
    );
}

fn tab_to(win: &mut VisualTestContext, key: &str, label: &str) {
    for _ in 0..16 {
        win.simulate_keystrokes(key);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        if tree
            .nodes
            .iter()
            .any(|(id, n)| *id == tree.focus && n.label() == Some(label))
        {
            return;
        }
    }
    panic!("Keyboard focus never reached {label}");
}

#[gpui::test]
fn the_narrow_drawer_opens_changes_by_keyboard_and_wraps_plain_diffs_on_request(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let answer = "An answer that fills the narrow drawer. ".repeat(100);
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Write a chapter","answer":answer,"state":"done","changes":{"files":3,"incomplete":true}}
        ]})).unwrap());
        m.agent.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(850.)));
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let title = "Changes";
    check_button(win, title, false);
    let shown = |win: &mut VisualTestContext| {
        view.read_with(win, |v, _| {
            controls_on_display(&v.frame.borrow(), 0.)
                .iter()
                .any(|control| control.id == "change-view")
        })
    };
    win.update(|w, cx| {
        let v = view.read(cx);
        v.scroll.active.handle.set_offset(gpui::point(px(0.), px(-120.)));
        w.focus(&v.input.focus_handle(cx), cx);
        w.refresh();
    });
    win.run_until_parked();
    assert!(shown(win));
    assert_eq!(view.read_with(win, |v, _| v.scroll.active.handle.offset()).y, px(-120.));
    tab_to(win, "shift-tab", title);
    assert!(shown(win));
    let place = view.read_with(win, |v, _| v.scroll.active.handle.offset());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_button(win, "Back to thread", true);
    let path = "chapters/this-is-a-long-chapter-name-that-must-wrap-in-a-narrow-drawer.txt";
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"files":[
            {"path":path,"kind":"modified","detail":"text"},
            {"path":"illustrations/cover.png","kind":"added","detail":"binary"},
            {"path":"notes.txt","kind":"deleted","detail":"unavailable"}
        ]}),
    );
    let file = format!("Modified {path}");
    check_button(win, &file, false);
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        for id in ["change-file:1:0", "change-binary:1:1", "change-unavailable:1:2"] {
            let area = frame.controls.iter().find(|(key, _, _)| key == id).unwrap().1;
            assert!(
                area.left() >= px(0.) && area.right() <= px(360.) && area.size.height >= px(36.),
                "{id} {area:?}"
            );
        }
        assert!(!frame.controls.iter().any(|(id, _, _)| id.starts_with("change-diff:")));
    });
    tab_to(win, "tab", &file);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let diff = format!(
        "@@ -1 +1 @@\n-before\n+after [a link to a different thread](crowbar-thread://child)\n{}",
        " context\n".repeat(100)
    );
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"file":0,"diff":diff}),
    );
    check_button(win, &file, true);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
    assert_eq!(focused.label(), Some(file.as_str()));
    win.update(|w, _| assert!(w.last_input_was_keyboard()));
    assert!(
        !crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Link)
    );
    view.read_with(win, |v, cx| {
        let frame = v.quotes.last_frame.borrow();
        let segments = frame.scope_segments("change-diff:1:0");
        assert_eq!(segments[0].display_text, "Line 1");
        assert_eq!(segments[1].display_text, "-");
        assert_eq!(segments[2].display_text, "before");
        assert_eq!(segments[3].display_text, "+");
        let segment = segments[4];
        assert_eq!(segments[0].layout.bounds().left(), segment.layout.bounds().left());
        assert_eq!(
            segment.display_text,
            "after [a link to a different thread](crowbar-thread://child)"
        );
        let rects = selection_rects(&segment.layout, 0..segment.display_text.len());
        assert!(
            rects.len() > 1 && rects.iter().all(|r| r.left() > px(36.) && r.right() <= px(360.)),
            "{rects:?}"
        );
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("parent"));
        assert_eq!(agent.current_draft(), "Keep this draft");
        assert!(!agent.state().sending());
    });
    win.simulate_keystrokes("pagedown");
    win.run_until_parked();
    view.read_with(win, |v, _| {
        assert!(v.scroll.changes.offset().y < px(-200.));
        assert_eq!(v.scroll.active.handle.offset(), place);
    });
    win.simulate_keystrokes("home");
    win.run_until_parked();
    view.read_with(win, |v, _| assert_eq!(v.scroll.changes.offset().y, px(0.)));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    check_button(win, title, false);
    view.read_with(win, |v, _| {
        assert_eq!(v.scroll.active.handle.offset(), place);
        assert!(
            v.quotes
                .last_frame
                .borrow()
                .scope_segments("change-diff:1:0")
                .is_empty()
        );
    });
}

#[gpui::test]
fn short_paths_fit_one_row_and_the_last_file_scrolls_above_the_composer(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Lay out pages","state":"done","changes":{"files":24,"incomplete":false}},
            {"turn":2,"message":"Read","state":"done","changes":{"files":0,"incomplete":false}}
        ]}),
    );
    click_drawer_control(&view, win, "change-view");
    let files = (0..24)
        .map(|index| {
            json!({
                "path":format!("pages/edition-{index:02}-draft.txt"),"kind":"added","detail":"text"
            })
        })
        .collect::<Vec<_>>();
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"files":files}),
    );
    let bounds = |win: &mut VisualTestContext, file: &str| {
        view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let area = frame.controls.iter().find(|(id, _, _)| id == file).unwrap().1;
            (area, v.scroll.changes.bounds())
        })
    };
    let (first, viewport) = bounds(win, "change-file:1:0");
    let next_turn = bounds(win, "changes:2").0;
    assert!(
        first.size.height >= px(32.) && first.size.height <= px(42.),
        "{first:?}"
    );
    assert!(bounds(win, "change-file:1:23").0.bottom() > viewport.bottom());
    win.simulate_keystrokes("end");
    win.run_until_parked();
    let (last, viewport) = bounds(win, "change-file:1:23");
    assert_eq!(bounds(win, "changes:2").0, next_turn);
    assert!(next_turn.bottom() <= viewport.top());
    view.read_with(win, |v, _| {
        let visible = controls_on_display(&v.frame.borrow(), 0.);
        assert!(visible.iter().any(|c| c.id == "changes:2"));
        assert!(!visible.iter().any(|c| c.id == "change-file:1:0"));
    });
    assert!(
        last.top() >= viewport.top() && last.bottom() <= viewport.bottom(),
        "{last:?}"
    );
    click_drawer_control(&view, win, "change-file:1:23");
    check_button(win, "Added pages/edition-23-draft.txt", true);
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"file":23,
            "diff":"@@ -0,0 +1,4 @@\n+one\n+two\n+three\n+four\n"}),
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let (expanded, viewport) = bounds(win, "change-diff:1:23");
    assert!(bounds(win, "change-file:1:23").0.top() >= viewport.top());
    assert!(
        expanded.bottom() <= viewport.bottom() - px(28.),
        "Leave one control height between the comparison and composer, {expanded:?} {viewport:?}"
    );
    win.simulate_keystrokes("shift-tab");
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    check_button(win, "Added pages/edition-22-draft.txt", true);
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"file":22,"diff":"@@ -0,0 +1 @@\n+page 22\n"}),
    );
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
    assert_eq!(focused.label(), Some("Added pages/edition-22-draft.txt"));
    win.update(|w, _| assert!(w.last_input_was_keyboard()));
    win.simulate_keystrokes("home");
    win.run_until_parked();
    assert!(bounds(win, "change-file:1:0").0.top() >= viewport.top());
    click_drawer_control(&view, win, "changes:2");
    check_button(win, "Back to thread", true);
    view.read_with(win, |v, _| assert_eq!(v.scroll.change_turn, Some(2)));
}

#[gpui::test]
fn a_large_comparison_stays_selectable_as_one_wrapped_block(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Edit","state":"done","changes":{"files":1,"incomplete":false}}
        ]}),
    );
    click_drawer_control(&view, win, "change-view");
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"files":[
            {"path":"chapter.txt","kind":"added","detail":"text"}
        ]}),
    );
    click_drawer_control(&view, win, "change-file:1:0");
    let diff = format!(
        "@@ -0,0 +1,300 @@\n{}",
        "+A new chapter about the ferry and its midnight crossing.\n".repeat(300)
    );
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"file":0,"diff":diff}),
    );
    view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segments = frame.scope_segments("change-diff:1:0");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].display_text, diff.strip_suffix('\n').unwrap());
        let rects = selection_rects(&segments[0].layout, 0..segments[0].display_text.len());
        assert!(rects.len() > 301 && rects.iter().all(|r| r.left() >= px(0.) && r.right() <= px(360.)));
    });
}

#[gpui::test]
fn a_gap_in_saved_comparisons_explains_how_far_previous_looked(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(640.)));
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","more":true,"turns":[
            {"turn":6,"message":"Revise","state":"done","changes":{"files":0,"incomplete":false}}
        ]}),
    );
    let status = |win: &mut VisualTestContext, label: &str| {
        crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Status && n.label() == Some(label))
    };
    click_drawer_control(&view, win, "change-view");
    click_drawer_control(&view, win, "earlier-turns");
    for turn in (2..=5).rev() {
        receive(
            &view,
            win,
            json!({"reply":"turns","thread":"parent","more":true,"turns":[
                {"turn":turn,"message":"Imported","state":"done"}
            ]}),
        );
    }
    assert!(status(win, "No comparisons saved for turns 2–5."));
    click_drawer_control(&view, win, "earlier-turns");
    receive(
        &view,
        win,
        json!({"reply":"turns","thread":"parent","turns":[
            {"turn":1,"message":"Imported","state":"done"}
        ]}),
    );
    assert!(status(win, "No earlier comparisons saved."));
    assert!(!status(win, "No comparisons saved for turns 2–5."));
    check_button(win, "Back to thread", true);
}

#[gpui::test]
fn the_change_view_browses_turns_without_showing_details_in_the_conversation(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Review","state":"done","changes":{"files":0,"incomplete":true}},
            {"turn":2,"message":"Edit","state":"stopped","changes":{"files":1,"incomplete":false},
             "acts":[{"act":"edit","kind":"edit","title":"Chapter"}]},
            {"turn":3,"message":"Read","state":"done","changes":{"files":0,"incomplete":false}}
        ]}),
    );
    let heading = |win: &mut VisualTestContext, text: &str| {
        crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Heading && n.label() == Some(text))
    };
    assert!(!heading(win, "1 file changed"));
    view.read_with(win, |v, _| {
        assert!(v.frame.borrow().controls.iter().any(|(id, _, _)| id == "changes:2"));
    });
    click_drawer_control(&view, win, "change-view");
    assert!(heading(win, "1 file changed"));
    click_drawer_control(&view, win, "changes:3");
    assert!(heading(win, "No changes found"));
    let focused_arrow = |win: &mut VisualTestContext, label: &str| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let focused = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
        assert_eq!(focused.label(), Some(label));
    };
    focused_arrow(win, "Previous turn");
    click_drawer_control(&view, win, "changes:2");
    click_drawer_control(&view, win, "changes:1");
    assert!(heading(win, "File changes unavailable"));
    focused_arrow(win, "Next turn");
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    check_button(win, "Changes", false);
    click_drawer_control(&view, win, "changes:2");
    assert!(heading(win, "1 file changed"));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    check_button(win, "Changes", false);
}

#[test]
fn a_long_name_can_wrap_near_its_middle_without_losing_the_directory_or_unicode() {
    use super::super::changes::path_parts;
    assert_eq!(
        path_parts("chapters/04-the-ferry-crossing-at-dawn.txt"),
        ("chapters/04-the-ferry-", "crossing-at-dawn.txt")
    );
    for path in [
        "épisodes/船-旅-の-始まり.txt",
        "a/b/c/d/海.jpg",
        "notes",
        "folder/.draft",
    ] {
        let (first, rest) = path_parts(path);
        assert_eq!(format!("{first}{rest}"), path);
        assert!(!rest.contains('/'));
    }
}

#[test]
fn unavailable_and_partial_histories_are_distinct_from_complete_counts() {
    use crowbar_protocol::lever::ChangeSummary;
    let shared = |files, incomplete, with_others| {
        super::super::changes::label(ChangeSummary {
            files,
            incomplete,
            with_others,
        })
    };
    let label = |files, incomplete| shared(files, incomplete, 0);
    assert_eq!(label(0, true), "File changes unavailable");
    assert_eq!(label(0, false), "No changes found");
    assert_eq!(label(1, true), "1 file changed · partial");
    assert_eq!(label(2, false), "2 files changed");
    assert_eq!(shared(3, false, 1), "3 files changed · 1 may be another thread’s");
}

#[test]
fn selective_undo_names_the_assignment_that_used_a_tool_when_a_child_was_reused() {
    use super::super::changes::effect_label;
    use crowbar_protocol::lever::{RecoveryEffect, TaskSummary};

    let tasks = [("Crossing", 1), ("Key", 2)].map(|(purpose, turn)| {
        serde_json::from_value::<TaskSummary>(json!({
            "id":purpose, "purpose":purpose, "group":purpose, "turn":turn, "position":0,
            "state":"done", "access":"parent", "mode":"full-access", "started":2, "ended":3,
            "child":{"thread":"guide","turn":turn}, "instance":"work", "model":"example"
        }))
        .unwrap()
    });
    let effect = RecoveryEffect {
        thread: "guide".into(),
        turn: 2,
        task: Some("Key".into()),
        title: "Send proof".into(),
    };
    let label = |tasks: &[TaskSummary], effect: &RecoveryEffect| effect_label(Some("parent"), tasks.iter(), effect);
    assert_eq!(label(&tasks, &effect), "Key · Send proof");
    assert_eq!(label(&tasks[..1], &effect), "Child thread · Turn 2 · Send proof");
    assert_eq!(
        effect_label(Some("guide"), tasks.iter(), &effect),
        "Turn 2 · Send proof"
    );
    let following = RecoveryEffect { turn: 3, ..effect };
    assert_eq!(label(&tasks, &following), "Key · Send proof");
    let earlier = RecoveryEffect { turn: 1, ..following };
    assert_eq!(label(&tasks, &earlier), "Key · Send proof");
}

#[gpui::test]
fn selective_undo_by_keyboard_shows_conflicts_disables_apply_and_leaves_the_draft_intact(cx: &mut TestAppContext) {
    use crate::agent::controller::UndoView;
    use crate::agent::types::{AgentEvent, FileResult};

    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(740.)));
    let task = |id: &str, position: u32| {
        json!({
            "id":id, "purpose":id, "group":"versions", "group_purpose":"Edit the guide",
            "turn":1, "position":position, "state":"done", "access":"parent", "mode":"full-access",
            "child":{"thread":id,"turn":1}, "instance":"work", "model":"example", "started":2, "ended":3
        })
    };
    receive(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Review the book","state":"done","changes":{"files":1,"incomplete":false},
             "tasks":[task("crossing",0),task("key",1)]}
        ]}),
    );
    win.update(|w, cx| {
        let v = view.read(cx);
        let input = v.input.focus_handle(cx);
        let model = v.model.clone();
        model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::DraftChanged("Keep this draft".into()))
        });
        w.focus(&input, cx);
        w.refresh();
    });
    win.run_until_parked();
    let key = |win: &mut VisualTestContext, label: &str| {
        tab_to(win, "tab", label);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
    };
    tab_to(win, "shift-tab", "Changes");
    win.simulate_keystrokes("enter");
    receive(
        &view,
        win,
        json!({"reply":"changes","thread":"parent","turn":1,"files":[
            {"path":"chapter.txt","kind":"modified","detail":"text"}
        ]}),
    );
    key(win, "Preview undo");
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    for label in ["Task 1", "Task 2"] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label)),
            "{label}"
        );
    }
    let confirm = |win: &mut VisualTestContext, stops: &[&str]| {
        for (index, label) in stops.iter().enumerate() {
            if index != 0 {
                win.simulate_keystrokes("tab");
                win.run_until_parked();
            }
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus);
            assert_eq!(focused.and_then(|(_, node)| node.label()), Some(*label), "{stops:?}");
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
    };
    let review = |win: &mut VisualTestContext, stale: bool| {
        win.update(|w, cx| {
            view.read(cx).model.clone().update(cx, |m, _| {
                let Some(UndoView::Waiting { serial, applying, .. }) = m.agent.render_snapshot().changes.unwrap().undo else {
                    panic!("the group review did not start");
                };
                assert_eq!(applying, stale);
                let chapter = if stale {
                    json!({"path":"chapter.txt","kind":"modified","outcome":"conflict","conflict":"changed-since"})
                } else {
                    json!({"path":"chapter.txt","kind":"modified","outcome":"keeps-later-edits"})
                };
                let page = serde_json::from_value(json!({
                    "thread":"parent","scope":{"kind":"group","group":"versions"},"turns":2,
                    "digest":if stale {"changed"} else {"first"},"folders":["/Book"],"at":1,"stale":stale,
                    "base":"/Book","files":[chapter,{"path":"key.txt","kind":"modified","outcome":"conflict","conflict":"shared"}],
                    "other_acts":1,"effects":[{"thread":"crossing","turn":1,"title":"Send proof"}]
                })).unwrap();
                m.agent.handle_event(AgentEvent::FilesReviewed {
                    serial,
                    result: Ok(FileResult::Preview(Box::new(page))),
                });
            });
            w.refresh();
        });
        win.run_until_parked();
    };
    confirm(win, &["Cancel", "Turn 1", "Whole thread", "All 2 tasks"]);
    review(win, false);
    confirm(win, &["Cancel", "Undo edits in 1 file"]);
    review(win, true);
    view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let controls = controls_on_display(&frame, 0.);
        for expected in ["undo-stale", "undo-conflict:0", "undo-conflict:1"] {
            assert!(controls.iter().any(|item| item.id == expected), "{expected}");
        }
        assert!(!frame.controls.iter().any(|(id, _, _)| id == "undo-apply"));
        for (id, area, _) in frame.controls.iter().filter(|(id, _, _)| id.starts_with("undo-")) {
            assert!(area.left() >= px(0.) && area.right() <= px(360.), "{id} {area:?}");
        }
    });
    confirm(win, &["Cancel"]);
    check_button(win, "Modified chapter.txt", false);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus);
    assert_eq!(focused.and_then(|(_, node)| node.label()), Some("Preview undo"));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(agent.render_snapshot().changes.is_none());
        assert_eq!(agent.current_draft(), "Keep this draft");
    });
}
