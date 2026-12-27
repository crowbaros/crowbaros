// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::ThreadAction;

fn threads() -> Value {
    let mut rows = (0..18)
        .map(|id| {
            let mut row = json!({
                "thread":format!("t-{id}"), "project":"one", "title":format!("Chapter {id}"),
                "cwd":"/work/Books", "updated":100-id,
            });
            if matches!(id, 1 | 7 | 12) {
                row["waiting"] = json!(true);
                row["working"] = json!(true);
                row["pending"] =
                    json!([{"link":{"thread":format!("t-{id}"),"turn":1,"request":"same"},"title":"Continue?"}]);
            }
            row
        })
        .collect::<Vec<_>>();
    rows.push(
        json!({"thread":"last-review","title":"Review chapter 16", "waiting":true,
            "parent":{"access":"files-only","thread":"t-16","turn":1,"group":"check","task":"review"},
            "pending":[{"link":{"thread":"last-review","turn":1,"request":"same"},"title":"Read?"}]
        }),
    );
    rows.push(json!({"thread":"other","project":"two","title":"Chapter 17","cwd":"/other/Books"}));
    json!({"event":"threads","threads":rows})
}

fn listed(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Vec<String> {
    view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .filter_map(|(id, _, _)| id.strip_prefix("thread:").map(str::to_owned))
            .collect()
    })
}

#[gpui::test]
fn older_working_and_queued_threads_are_visible_once_with_the_recent_rows(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let rows: Vec<_> = (0..12)
        .map(|i| {
            json!({"thread":format!("t-{i}"), "title":format!("Chapter {i}"),
        "updated":100-i, "working":i==8 || i==2, "queued":i==10 || i==2})
        })
        .collect();
    deliver(&view, win, json!({"event":"threads","threads":rows}));
    win.simulate_keystrokes("ctrl-l");
    assert_eq!(listed(&view, win), ["t-0", "t-1", "t-2", "t-3", "t-4", "t-8", "t-10"]);
    let top = control_bounds(&view, win, "project-heading:none").unwrap();
    let first = control_bounds(&view, win, "thread:t-0").unwrap();
    assert!(first.top() - top.bottom() <= px(6.));
    click_drawer_control(&view, win, "show-more:none");
    assert_eq!(listed(&view, win).len(), 12);
    click_drawer_control(&view, win, "project-heading:none");
    assert!(has(win, Role::Label, "2 working"));
}

#[gpui::test]
fn showing_more_keeps_the_new_page_in_view_and_the_keyboard_on_its_first_thread(cx: &mut TestAppContext) {
    bind(cx);
    for (width, height, count, click) in [
        (360., 410., 8, false),
        (760., 376., 10, true),
        (1024., 360., 12, false),
        (360., 280., 12, false),
        (360., 810., 10, true),
    ] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let rows: Vec<_> = (0..count)
            .map(|i| json!({"thread":format!("t-{i}"), "title":format!("Chapter {i}"), "updated":100-i}))
            .collect();
        deliver(&view, win, json!({"event":"threads","threads":rows}));
        win.simulate_keystrokes("ctrl-l end");
        let offset = view.read_with(win, |v, _| v.list_scroll().offset().y);
        if click {
            click_drawer_control(&view, win, "show-more:none");
        } else {
            super::super::press_and_hold(win, if count == 8 { "space" } else { "enter" });
        }
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.state().thread().is_none()));
        let first = control_bounds(&view, win, "thread:t-5").unwrap();
        let last = control_bounds(&view, win, &format!("thread:t-{}", count.min(10) - 1)).unwrap();
        view.read_with(win, |v, _| {
            let visible = v.list_scroll().bounds();
            assert!(
                first.top() >= visible.top() && first.bottom() <= visible.bottom(),
                "{width} {first:?}"
            );
            if height < 300. {
                assert!(last.bottom() - first.top() > visible.size.height);
                assert!(first.top() <= visible.top() + px(4.));
            } else {
                assert!(last.bottom() <= visible.bottom(), "{width} {last:?} below {visible:?}");
            }
            if height > 700. {
                assert_eq!(v.list_scroll().offset().y, offset);
            }
        });
        win.simulate_keystrokes("enter");
        assert_eq!(
            model
                .read_with(win, |m, _| m.agent.state().thread().map(str::to_owned))
                .as_deref(),
            Some("t-5")
        );
    }
}

#[gpui::test]
fn five_recent_rows_include_the_selection_every_wait_a_draft_and_attached_work_once(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(930.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, threads());
    for id in ["t-14", "t-13"] {
        win.update(|w, cx| view.update(cx, |v, cx| v.action(ThreadAction::Open(id.into()), w, cx)));
        deliver(&view, win, json!({"reply":"resumed","thread":id,"turns":[]}));
        if id == "t-14" {
            win.simulate_input("Follow up");
        }
    }
    win.simulate_keystrokes("ctrl-l right");
    assert_eq!(
        listed(&view, win),
        ["t-0", "t-1", "t-2", "t-3", "t-4", "t-7", "t-12", "t-13", "t-14", "t-16"]
    );
    assert!(has(win, Role::Button, "Show more"));
    assert!(has(win, Role::Status, "4 waiting"));
    click_drawer_control(&view, win, "show-more:one");
    assert_eq!(listed(&view, win).len(), 15);
    assert!(control_bounds(&view, win, "thread:t-17").is_none());
    win.simulate_keystrokes("end up up");
    click_drawer_control(&view, win, "show-more:one");
    assert_eq!(
        listed(&view, win),
        (0..18).map(|i| format!("t-{i}")).collect::<Vec<_>>()
    );
    assert!(!has(win, Role::Button, "Show more"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.list_place().pages.get("one").copied()),
        Some(2)
    );
}

#[gpui::test]
fn an_incremental_update_keeps_the_pointer_and_keyboard_on_their_rows(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(820.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, threads());
    win.simulate_keystrokes("ctrl-l right down down down down down down down down down");
    assert_eq!(
        model
            .read_with(win, |m, _| m.agent.list_place().focus.clone())
            .as_deref(),
        Some("thread:t-2")
    );
    let keyboard = control_bounds(&view, win, "thread:t-2").unwrap();
    let pointer = control_bounds(&view, win, "thread:t-4").unwrap();
    let point = gpui::point(pointer.right() - px(3.), pointer.center().y);
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    win.simulate_mouse_move(point, None, Default::default());
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"t-15","project":"one","title":"Chapter 15","working":true,"updated":999},
            {"thread":"t-2","project":"one","title":"Chapter 2","updated":1},
            {"thread":"t-4","project":"one","title":"Chapter 4","working":true,"updated":1000}
        ]}),
    );
    assert_eq!(control_bounds(&view, win, "thread:t-2").unwrap().top(), keyboard.top());
    assert_eq!(control_bounds(&view, win, "thread:t-4").unwrap().top(), pointer.top());
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    assert!(control_bounds(&view, win, "stop-thread:t-15").is_some());
    assert!(control_bounds(&view, win, "thread:t-4").unwrap().contains(&point));
    win.simulate_click(point, Default::default());
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.state().thread().map(str::to_owned)),
        Some("t-4".into())
    );
}

#[gpui::test]
fn a_wait_on_an_older_page_keeps_the_next_project_under_the_pointer(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, threads());
    win.simulate_keystrokes("ctrl-l right end");
    let target = control_bounds(&view, win, "new-thread-in:two").unwrap();
    view.read_with(win, |v, _| {
        assert!(v.list_scroll().bounds().contains(&target.center()));
        assert!(v.list_scroll().offset().y < px(0.));
    });
    win.simulate_mouse_move(target.center(), None, Default::default());
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"t-17","project":"one","title":"Chapter 17","working":true,"waiting":true,"updated":1,
             "pending":[{"link":{"thread":"t-17","turn":1,"request":"again"},"title":"Read on?"}]}
        ]}),
    );
    assert!(has(win, Role::Status, "5 waiting"));
    assert!(control_bounds(&view, win, "thread:t-17").is_some());
    assert_eq!(
        control_bounds(&view, win, "new-thread-in:two").unwrap().top(),
        target.top()
    );
    win.simulate_click(target.center(), Default::default());
    win.run_until_parked();
    assert_eq!(
        model.read_with(win, |m, _| m.agent.state().cwd().map(str::to_owned)),
        Some("/other/Books".into())
    );
}

#[gpui::test]
fn restored_keyboard_focus_reaches_a_different_row_from_the_selection_even_after_newer_activity(
    cx: &mut TestAppContext,
) {
    use crate::agent::{
        AgentController,
        controller::{DraftArchive, Selection},
    };
    bind(cx);
    let model = drawer_test_model(cx);
    let mut saved = DraftArchive {
        listed: true,
        ..Default::default()
    };
    saved.history.focused = Some("one".into());
    saved.history.selected = Some(Selection::Thread("t-13".into()));
    saved.history.list.expanded.insert("one".into());
    saved.history.list.pages.insert("one".into(), 1);
    saved.history.list.focus = Some("thread:t-17".into());
    model.update(cx, |m, _| {
        m.agent = AgentController::restore(saved, 18);
        m.agent.handle_event(connected_before_first_model());
        m.agent.handle_intent(AgentIntent::DrawerOpened);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(460.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    deliver(&view, win, projects());
    deliver(&view, win, threads());
    assert_eq!(
        model
            .read_with(win, |m, _| m.agent.render_snapshot().selected_thread)
            .as_deref(),
        Some("t-13")
    );
    assert!(control_bounds(&view, win, "thread:t-13").is_some());
    let focused = control_bounds(&view, win, "thread:t-17").unwrap();
    view.read_with(win, |v, _| {
        let visible = v.list_scroll().bounds();
        assert!(focused.top() >= visible.top() && focused.bottom() <= visible.bottom());
    });
    assert!(control_bounds(&view, win, "project-heading:two").is_none());
    win.simulate_keystrokes("enter");
    assert_eq!(
        model
            .read_with(win, |m, _| m.agent.state().thread().map(str::to_owned))
            .as_deref(),
        Some("t-17")
    );
}

#[gpui::test]
fn a_focused_project_reopens_at_the_keyboard_row_after_the_inventory_was_loaded(cx: &mut TestAppContext) {
    use crate::agent::{
        AgentController,
        controller::{DraftArchive, Selection},
    };
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let rows = json!({"event":"threads","threads":(0..10).map(|id| json!({
        "thread":format!("t-{id}"),"title":format!("Chapter {id}"),"project":"one","cwd":"/work/Books","updated":100-id,
    })).collect::<Vec<_>>()});
    deliver(&view, win, projects());
    deliver(&view, win, rows.clone());
    win.simulate_keystrokes("ctrl-l shift-f10 enter");
    click_drawer_control(&view, win, "filter");
    win.simulate_input("Chapter 9");
    assert_eq!(listed(&view, win), ["t-9"]);
    win.simulate_keystrokes("ctrl-a backspace");
    click_drawer_control(&view, win, "show-more:one");
    win.simulate_keystrokes("enter");
    assert_eq!(
        model
            .read_with(win, |m, _| m.agent.state().thread().map(str::to_owned))
            .as_deref(),
        Some("t-5")
    );
    deliver(&view, win, json!({"reply":"resumed","thread":"t-5","turns":[]}));
    win.simulate_keystrokes("ctrl-l end up");
    let mut saved = DraftArchive {
        listed: true,
        ..Default::default()
    };
    saved.history.focused = model.read_with(win, |m, _| m.agent.focused_project().map(str::to_owned));
    saved.history.selected = model.read_with(win, |m, _| {
        m.agent.render_snapshot().selected_thread.map(Selection::Thread)
    });
    saved.history.list = model.read_with(win, |m, _| m.agent.list_place().clone());
    assert_eq!(saved.history.list.focus.as_deref(), Some("thread:t-9"));
    assert_eq!(saved.history.selected, Some(Selection::Thread("t-5".into())));
    let restored = drawer_test_model(cx);
    restored.update(cx, |m, _| {
        m.agent = AgentController::restore(saved, 18);
        m.agent.handle_event(connected_before_first_model());
        m.agent.handle_event(parse_agent_event(&projects()).unwrap());
        m.agent.handle_event(parse_agent_event(&rows).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(restored.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| view.update(cx, |v, cx| v.dispatch_intent(AgentIntent::DrawerOpened, w, cx)));
    win.run_until_parked();
    assert_eq!(listed(&view, win).len(), 10);
    assert!(control_bounds(&view, win, "project-heading:two").is_none());
    win.simulate_keystrokes("enter");
    assert_eq!(
        restored
            .read_with(win, |m, _| m.agent.state().thread().map(str::to_owned))
            .as_deref(),
        Some("t-9")
    );
}

#[gpui::test]
fn a_project_name_stays_editable_across_a_window_switch(cx: &mut TestAppContext) {
    bind(cx);
    let other = cx.add_window(|_, _| gpui::EmptyView);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| {
        w.activate_window();
        w.focus(&view.read(cx).input.focus_handle(cx), cx);
    });
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l shift-f10 down down down down enter");
    win.simulate_input("New");
    assert!(control_bounds(&view, win, "project-rename").is_some());
    other.update(win, |_, w, _| w.activate_window()).unwrap();
    win.run_until_parked();
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    win.simulate_input(" title");
    assert!(control_bounds(&view, win, "project-rename").is_some());
    assert_eq!(
        view.read_with(win, |v, cx| v.rename_input.read(cx).text().to_owned()),
        "New title"
    );
    win.simulate_keystrokes("escape");
    assert!(control_bounds(&view, win, "project-rename").is_none());
}

#[gpui::test]
fn a_focused_project_scopes_history_and_new_threads_and_keeps_requests_elsewhere_in_reach(cx: &mut TestAppContext) {
    bind(cx);
    for (width, popped) in [(360., false), (760., false), (1024., true)] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, popped, cx));
        win.simulate_resize(size(px(width), px(800.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        deliver(&view, win, threads());
        win.simulate_keystrokes("ctrl-l shift-f10");
        assert!(has(win, Role::MenuItem, "Focus on project"));
        win.simulate_keystrokes("enter");
        assert!(has(win, Role::Button, "All projects"));
        assert!(has(win, Role::Button, "New thread in work/Books (Ctrl+N)"));
        assert!(control_bounds(&view, win, "thread:t-17").is_none());
        assert!(control_bounds(&view, win, "project-heading:two").is_none());
        click_drawer_control(&view, win, "filter");
        win.simulate_input("Chapter 17");
        win.run_until_parked();
        assert_eq!(listed(&view, win), ["t-17"]);
        win.simulate_keystrokes("ctrl-n");
        win.simulate_input("Stay here");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Stay here");
            assert_eq!(m.agent.state().cwd(), Some("/work/Books"));
        });
        deliver(&view, win, waiting_threads(false, true));
        win.simulate_keystrokes("ctrl-shift-l");
        deliver(&view, win, request_source("second"));
        assert!(control_bounds(&view, win, "request-back").is_some());
        assert_eq!(
            model.read_with(win, |m, _| m.agent.state().thread().map(str::to_owned)),
            Some("second".into())
        );
        win.simulate_keystrokes("alt-left");
        win.simulate_input("!");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.focused_project(), Some("one"));
            assert_eq!(m.agent.current_draft(), "Stay here!");
            assert_eq!(m.agent.state().cwd(), Some("/work/Books"));
        });
        click_drawer_control(&view, win, "all-projects");
        assert!(
            control_bounds(&view, win, "project-heading:two").is_some(),
            "width {width}"
        );
        win.simulate_keystrokes("ctrl-n");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.state().draft_project().cloned()),
            None
        );
        win.simulate_keystrokes("ctrl-shift-n");
        assert!(model.read_with(win, |m, _| m.agent.project().picking_destination()));
        win.simulate_keystrokes("escape ctrl-l");
        click_drawer_control(&view, win, "thread:parent");
        deliver(&view, win, json!({"reply":"resumed","thread":"parent","turns":[]}));
        win.simulate_keystrokes("ctrl-shift-n");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.state().cwd().map(str::to_owned)),
            Some("/work/Books".into())
        );
    }
}

#[gpui::test]
fn opening_a_project_menu_does_not_activate_the_highlighted_item(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l");
    for key in ["enter", "space"] {
        super::super::focus_button(win, "Project menu for Books");
        super::super::press_and_hold(win, key);
        assert!(has(win, Role::Menu, "Project"), "{key}");
        assert!(model.read_with(win, |m, _| m.agent.focused_project().is_none()));
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn heading_actions_keep_the_invoking_control_and_separate_the_project_name_from_its_folder(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_keystrokes("ctrl-l");
    let focus = crowbar_ui::capture_window_tree(win).unwrap().focus;
    win.simulate_keystrokes("menu");
    assert!(has(win, Role::Menu, "Project"));
    for item in [
        "Pin project",
        "Rename project",
        "Move down",
        "Order by recent use",
        "Change icon",
    ] {
        assert!(has(win, Role::MenuItem, item), "{item}");
    }
    win.simulate_keystrokes("down down down down down right");
    assert!(has(win, Role::Menu, "Project icon"));
    for icon in ["Folder", "Pencil", "Image", "Terminal", "File"] {
        assert!(has(win, Role::MenuItem, icon));
    }
    win.simulate_keystrokes("escape escape");
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    win.simulate_keystrokes("f2");
    assert!(control_bounds(&view, win, "project-rename").is_some());
    win.simulate_keystrokes("backspace enter");
    assert!(has(win, Role::Status, "Enter a name on one line, up to 128 bytes."));
    win.simulate_input("Library");
    win.simulate_keystrokes("escape");
    assert_eq!(crowbar_ui::capture_window_tree(win).unwrap().focus, focus);
    win.simulate_keystrokes("f2");
    win.simulate_input("Library");
    win.simulate_keystrokes("enter");
    assert!(control_bounds(&view, win, "project-rename").is_none());
    let mut saved = projects();
    saved["projects"][0]["name"] = json!("Library");
    saved["projects"][0]["icon"] = json!("pencil");
    deliver(&view, win, saved.clone());
    assert!(has(win, Role::Button, "Library"));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.project().saved[0].primary.clone()),
        "/work/Books"
    );
    click_drawer_control(&view, win, "project-options:one");
    click_drawer_control(&view, win, "thread-menu:move-project-down");
    assert!(model.read_with(win, |m, _| m.agent.manual_order()));
    assert!(
        control_bounds(&view, win, "project-heading:two").unwrap().top()
            < control_bounds(&view, win, "project-heading:one").unwrap().top()
    );
    click_drawer_control(&view, win, "project-options:one");
    click_drawer_control(&view, win, "thread-menu:pin-project");
    saved["projects"][0]["pinned"] = json!(true);
    deliver(&view, win, saved);
    assert!(
        control_bounds(&view, win, "project-heading:one").unwrap().top()
            < control_bounds(&view, win, "project-heading:two").unwrap().top()
    );
    click_drawer_control(&view, win, "project-options:one");
    assert!(has(win, Role::MenuItem, "Unpin project"));
    click_drawer_control(&view, win, "thread-menu:recent-use");
    assert!(!model.read_with(win, |m, _| m.agent.manual_order()));
    win.simulate_keystrokes("ctrl-l shift-f10 enter shift-f10 enter");
    assert_eq!(
        model.read_with(win, |m, _| m.agent.focused_project().map(str::to_owned)),
        None
    );
    assert!(has(win, Role::Button, "New thread in Books"));
}

#[gpui::test]
fn opening_a_thread_beside_the_list_keeps_project_headings_in_place_until_the_list_is_shown_afresh(
    cx: &mut TestAppContext,
) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 760., false, cx));
    win.simulate_resize(size(px(760.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    deliver(&view, win, threads());
    assert!(!model.read_with(win, |m, _| m.agent.manual_order()));
    let top = |win: &mut VisualTestContext, id: &str| {
        control_bounds(&view, win, &format!("project-heading:{id}"))
            .unwrap()
            .top()
    };
    click_drawer_control(&view, win, "project-disclosure:one");
    click_drawer_control(&view, win, "project-disclosure:two");
    let published = |win: &mut VisualTestContext| {
        model.read_with(win, |m, _| {
            m.agent_view
                .lock()
                .unwrap()
                .projects
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>()
        })
    };
    let (one, two) = (top(win, "one"), top(win, "two"));
    assert!(one < two);
    assert!(control_bounds(&view, win, "thread:t-0").is_some());
    click_drawer_control(&view, win, "thread:other");
    deliver(&view, win, json!({"reply":"resumed","thread":"other","turns":[]}));
    assert_eq!(
        model.read_with(win, |m, _| m.agent.state().thread().map(str::to_owned)),
        Some("other".into())
    );
    assert_eq!((top(win, "one"), top(win, "two")), (one, two));
    win.simulate_keystrokes("ctrl-l");
    assert_eq!((top(win, "one"), top(win, "two")), (one, two));
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let mut effects = v
                .model
                .update(cx, |m, _| m.agent.handle_intent(AgentIntent::DrawerClosed));
            effects.extend(
                v.model
                    .update(cx, |m, _| m.agent.handle_intent(AgentIntent::DrawerOpened)),
            );
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    win.run_until_parked();
    assert!(top(win, "two") < top(win, "one"));
    assert_eq!(published(win), ["two", "one"]);

    win.simulate_resize(size(px(360.), px(800.)));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "thread:t-0");
    deliver(&view, win, json!({"reply":"resumed","thread":"t-0","turns":[]}));
    assert!(control_bounds(&view, win, "project-heading:one").is_none());
    win.simulate_keystrokes("ctrl-l");
    assert!(top(win, "one") < top(win, "two"));
    assert_eq!(published(win), ["one", "two"]);
}

fn wide_project_menu(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 760., false, cx));
    win.simulate_resize(size(px(760.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    (view, win)
}

fn hover_drawer_control(view: &Entity<AgentSurface>, win: &mut VisualTestContext, control: &str) {
    let bounds = control_bounds(view, win, control).unwrap_or_else(|| panic!("Missing {control}"));
    win.simulate_mouse_move(bounds.center(), None, Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn a_dimmed_change_icon_opens_no_icon_menu_while_lever_is_away(cx: &mut TestAppContext) {
    let (view, win) = wide_project_menu(cx);
    click_drawer_control(&view, win, "project-options:one");
    win.simulate_keystrokes("down down down");
    assert_eq!(
        view.read_with(win, |v, _| v.navigation().thread_menu.as_ref().map(|m| m.row)),
        Some(Some(3))
    );
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let effects = v
                .model
                .update(cx, |m, _| m.agent.handle_event(crate::agent::AgentEvent::Disconnected));
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    win.run_until_parked();
    assert!(has(win, Role::Menu, "Project"));
    win.simulate_keystrokes("right");
    assert!(has(win, Role::Menu, "Project"));
    assert!(!has(win, Role::Menu, "Project icon"));
    assert!(view.read_with(win, |v, _| v.navigation().thread_menu.as_ref().unwrap().copy_beside));
    hover_drawer_control(&view, win, "thread-menu:project-icon");
    assert!(!has(win, Role::Menu, "Project icon"));
}

#[gpui::test]
fn opening_the_icon_menu_by_pointer_leaves_one_active_item_in_the_project_menu(cx: &mut TestAppContext) {
    let (view, win) = wide_project_menu(cx);
    let row =
        |win: &mut VisualTestContext| view.read_with(win, |v, _| v.navigation().thread_menu.as_ref().map(|m| m.row));
    click_drawer_control(&view, win, "project-options:one");
    assert_eq!(row(win), Some(Some(0)));
    hover_drawer_control(&view, win, "thread-menu:project-icon");
    assert!(has(win, Role::Menu, "Project icon"));
    assert_eq!(row(win), Some(Some(5)));
    win.simulate_keystrokes("left");
    assert!(!has(win, Role::Menu, "Project icon"));
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Menu, "Project icon"));
    assert_eq!(
        view.read_with(win, |v, cx| v.model.read(cx).agent.focused_project().map(str::to_owned)),
        None
    );
}

#[gpui::test]
fn a_project_opens_old_failures_and_unread_replies_without_paging_or_stopping_work(cx: &mut TestAppContext) {
    bind(cx);
    for (kind, width, expand) in [
        ("failed", 340., true),
        ("unread", 360., false),
        ("unread", 760., true),
        ("failed", 760., false),
    ] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| m.drawer_columns.threads = std::num::NonZeroU16::new(224));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(830.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(&view, win, projects());
        let mut rows: Vec<_> = (0..16)
            .map(|i| json!({"thread":format!("t-{i}"),"project":"one","title":format!("Chapter {i}"),"updated":100-i}))
            .collect();
        for index in [12, 15] {
            rows[index]["unread"] = json!(true);
            if kind == "failed" {
                rows[index]["state"] = json!("failed");
            }
        }
        rows[12]["archived"] = json!(true);
        deliver(&view, win, json!({"event":"threads","threads":rows}));
        win.simulate_keystrokes("ctrl-l");
        let id = format!("project-{kind}:one");
        if expand {
            click_drawer_control(&view, win, "project-disclosure:one");
            assert!(control_bounds(&view, win, "show-more:one").is_some());
        }
        assert!(control_bounds(&view, win, "thread:t-15").is_none());
        assert!(
            has(win, Role::Button, &format!("Open 1 {kind} thread in work/Books")),
            "{kind}, {width}"
        );
        assert!(!has(win, Role::Button, "Stop all work"));
        let shortcut = control_bounds(&view, win, &id).unwrap();
        let heading = control_bounds(&view, win, "project-heading:one").unwrap();
        let add = control_bounds(&view, win, "new-thread-in:one").unwrap();
        assert!(
            shortcut.top() >= heading.bottom() || heading.right() <= shortcut.left() && shortcut.right() <= add.left(),
            "{heading:?} {shortcut:?} {add:?}"
        );
        click_drawer_control(&view, win, &id);
        assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("t-15")));
    }
}

#[gpui::test]
fn a_project_result_chooser_does_not_redirect_enter_when_a_reply_is_seen(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let mut rows = waiting_threads(false, false);
    for i in [0, 1, 2] {
        rows["threads"][i]["unread"] = json!(true);
    }
    rows["threads"][3]["working"] = json!(false);
    deliver(&view, win, rows.clone());
    win.simulate_keystrokes("ctrl-l");
    assert!(has(win, Role::Button, "Open 2 unread threads in work/Books"));
    win.simulate_keystrokes("down enter");
    for id in ["child", "parent"] {
        assert!(control_bounds(&view, win, &format!("unread:{id}")).is_some());
    }
    assert!(control_bounds(&view, win, "unread:second").is_none());
    rows["threads"][0]["unread"] = json!(false);
    deliver(&view, win, rows);
    win.simulate_keystrokes("enter");
    assert!(model.read_with(win, |m, _| m.agent.state().list_view()));
    assert!(control_bounds(&view, win, "unread:child").is_some());
    win.simulate_keystrokes("down enter");
    assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("child")));
}

#[gpui::test]
fn a_project_result_shortcut_tracks_the_page_of_an_attached_delegate(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(840.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    let mut rows: Vec<_> = (0..12)
        .map(|i| json!({"thread":format!("t-{i}"),"project":"one","title":format!("Chapter {i}"),"updated":100-i}))
        .collect();
    rows.push(
        json!({"thread":"child","title":"Check the bridge","state":"failed","unread":true,
        "parent":{"access":"files-only","thread":"t-7","turn":1,"group":"check","task":"child"}}),
    );
    rows[11]["unread"] = json!(true);
    deliver(&view, win, json!({"event":"threads","threads":rows}));
    win.simulate_keystrokes("ctrl-l right");
    assert!(control_bounds(&view, win, "thread:t-7").is_none());
    assert!(control_bounds(&view, win, "project-failed:one").is_some());
    click_drawer_control(&view, win, "show-more:one");
    assert!(control_bounds(&view, win, "thread:t-7").is_some());
    assert!(control_bounds(&view, win, "project-failed:one").is_none());
    assert!(control_bounds(&view, win, "project-unread:one").is_some());
    click_drawer_control(&view, win, "show-more:one");
    assert!(control_bounds(&view, win, "thread:t-11").is_some());
    assert!(control_bounds(&view, win, "project-unread:one").is_none());
}

#[gpui::test]
fn work_starting_or_finishing_keeps_the_thread_under_the_pointer(cx: &mut TestAppContext) {
    bind(cx);
    for (width, held, result, queued) in [
        (427., false, "working", false),
        (360., true, "working", false),
        (760., false, "working", false),
        (760., true, "working", true),
        (427., false, "done", false),
        (427., false, "stopped", false),
        (360., true, "done", false),
        (760., false, "failed", false),
        (760., true, "stopped", false),
        (760., false, "done", true),
        (760., true, "failed", true),
    ] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| m.drawer_columns.threads = std::num::NonZeroU16::new(224));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let starting = result == "working";
        let already_working = !starting || queued;
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"writer","title":"Opening","working":already_working,"updated":3,"queued":queued && !starting},
                {"thread":"notes","title":"Footnotes","updated":2},
                {"thread":"map","title":"Map","updated":1}
            ]}),
        );
        win.simulate_keystrokes("ctrl-l");
        assert_eq!(has(win, Role::Status, "1 working"), already_working);
        let notes = control_bounds(&view, win, "thread:notes").unwrap();
        let point = notes.center();
        win.simulate_mouse_move(point, None, Default::default());
        if held {
            win.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
        }
        win.run_until_parked();
        deliver(
            &view,
            win,
            json!({"event":"thread-changes","removed":[],"threads":[
                {"thread":"writer","title":"Opening","working":starting,"queued":queued && starting,"updated":4,
                 "state":result,"unread":!starting && result!="stopped"}
            ]}),
        );
        assert_eq!(control_bounds(&view, win, "stop-all").is_some(), starting);
        assert_eq!(has(win, Role::Status, "1 working"), starting);
        assert_eq!(has(win, Role::Status, "1 queued"), queued && starting);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let after = control_bounds(&view, win, "thread:notes").unwrap();
        if held {
            win.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
        } else {
            win.simulate_click(point, Default::default());
        }
        win.run_until_parked();
        let opened = model.read_with(win, |m, _| m.agent.state().thread().map(str::to_owned));
        assert_eq!(
            opened.as_deref(),
            Some("notes"),
            "{width} {held} {result} {notes:?} {after:?}"
        );
        assert_eq!(after, notes);
    }
}

#[gpui::test]
fn a_new_activity_count_stays_within_reach_until_the_list_reopens(cx: &mut TestAppContext) {
    bind(cx);
    for (width, queued) in [(360., false), (427., true), (760., false), (760., true)] {
        let model = new_thread_before_inventory(cx);
        model.update(cx, |m, _| m.drawer_columns.threads = std::num::NonZeroU16::new(224));
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let threads = |live| {
            json!({"event":"threads","threads":[
                {"thread":"writer","title":"Opening","updated":3,"working":queued || live,"queued":queued && live},
                {"thread":"notes","title":"Footnotes","updated":2}
            ]})
        };
        deliver(&view, win, threads(false));
        win.simulate_keystrokes("ctrl-l");
        let notes = control_bounds(&view, win, "thread:notes").unwrap();
        let stop = control_bounds(&view, win, "stop-all");
        win.simulate_mouse_move(notes.center(), None, Default::default());
        deliver(&view, win, threads(true));
        let key = if queued { "queued" } else { "working" };
        let chip = control_bounds(&view, win, key).unwrap();
        let bounds = view.read_with(win, |v, _| v.list_scroll().bounds());
        assert!(
            chip.top() >= bounds.bottom() && chip.bottom() < px(680.),
            "{width} {chip:?} {bounds:?}"
        );
        if let Some(stop) = stop {
            assert_eq!(control_bounds(&view, win, "stop-all"), Some(stop));
        }
        for y in [notes.bottom(), bounds.bottom() - px(4.), chip.center().y] {
            win.simulate_mouse_move(gpui::point(chip.center().x, y), None, Default::default());
            win.update(gpui::Window::simulate_next_frame);
            win.run_until_parked();
            assert_eq!(control_bounds(&view, win, key), Some(chip));
        }
        win.simulate_click(chip.center(), Default::default());
        win.run_until_parked();
        assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("writer")));
        if style::layout_for(width) == style::Layout::Single {
            deliver(
                &view,
                win,
                json!({"reply":"resumed","thread":"writer","turns":[
                    {"turn":1,"message":"Begin a new chapter","state":"working"}
                ]}),
            );
            deliver(&view, win, threads(true));
            win.simulate_keystrokes("ctrl-l");
            let bounds = view.read_with(win, |v, _| v.list_scroll().bounds());
            assert!(control_bounds(&view, win, key).unwrap().bottom() <= bounds.top());
        }
    }
}

#[gpui::test]
fn activity_arriving_near_the_end_of_the_view_keeps_the_last_visible_target(cx: &mut TestAppContext) {
    bind(cx);
    for height in [315., 320., 330., 360., 480.] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        let threads = |live| {
            json!({"event":"threads","threads":[
                {"thread":"writer","title":"Opening","updated":5,"working":live},
                {"thread":"notes","title":"Footnotes","updated":4},
                {"thread":"map","title":"Map","updated":3},
                {"thread":"bridge","title":"Bridge","updated":2},
                {"thread":"end","title":"End","updated":1}
            ]})
        };
        deliver(&view, win, threads(false));
        win.simulate_keystrokes("ctrl-l");
        let bounds = view.read_with(win, |v, _| v.list_scroll().bounds());
        let (id, initial) = ["end", "bridge", "map", "notes"]
            .into_iter()
            .find_map(|id| {
                let rect = control_bounds(&view, win, &format!("thread:{id}"))?;
                (rect.center().y < bounds.bottom()).then_some((id, rect))
            })
            .unwrap();
        let point = initial.center();
        win.simulate_mouse_move(point, None, Default::default());
        win.run_until_parked();
        deliver(&view, win, threads(true));
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let after = control_bounds(&view, win, &format!("thread:{id}")).unwrap();
        win.simulate_click(point, Default::default());
        win.run_until_parked();
        let opened = model.read_with(win, |m, _| m.agent.state().thread().map(str::to_owned));
        assert_eq!(
            opened.as_deref(),
            Some(id),
            "{height} {id} {initial:?} {after:?} {bounds:?}"
        );
        assert_eq!(after, initial, "{height} {id}");
    }
}

#[gpui::test]
fn stopped_and_interrupted_work_keeps_its_outcome_in_details_and_the_chooser(cx: &mut TestAppContext) {
    bind(cx);
    for unread in [false, true] {
        let model = new_thread_before_inventory(cx);
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(780.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"a","title":"Coast","working":true},
                {"thread":"b","title":"Hill","working":true}
            ]}),
        );
        win.simulate_keystrokes("ctrl-l");
        assert!(has(win, Role::Status, "2 working"));
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"a","title":"Coast","turns":1,"state":"stopped","unread":unread},
                {"thread":"b","title":"Hill","turns":1,"state":"interrupted","unread":unread}
            ]}),
        );
        for (id, label) in [("a", "Stopped"), ("b", "Interrupted")] {
            let detail = format!("thread-details:{id}");
            click_drawer_control(&view, win, &detail);
            let expected = if unread {
                format!("{label}, unread")
            } else {
                label.to_owned()
            };
            assert!(has(win, Role::Label, &expected), "{expected}");
            assert!(!has(win, Role::Label, "Done, unread"));
            click_drawer_control(&view, win, &detail);
        }
        if !unread {
            assert!(control_bounds(&view, win, "unread").is_none());
            continue;
        }
        assert!(has(win, Role::Status, "2 updates"));
        assert!(!has(win, Role::Status, "2 new replies"));
        click_drawer_control(&view, win, "unread");
        assert!(has(win, Role::Button, "Coast, No project · Stopped"));
        assert!(has(win, Role::Button, "Hill, No project · Interrupted"));
        win.simulate_keystrokes("end");
        deliver(
            &view,
            win,
            json!({"event":"thread-changes","removed":[],"threads":[
                {"thread":"b","title":"Hill","turns":2,"state":"done","unread":true}
            ]}),
        );
        win.simulate_keystrokes("enter");
        assert!(has(win, Role::Dialog, "Unread threads"));
        win.simulate_keystrokes("home enter");
        assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("a")));
    }
}

#[gpui::test]
fn the_activity_line_offers_only_results_from_work_seen_in_this_list_visit(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"writer","title":"Opening","working":true},
            {"thread":"index","title":"Index","working":true},
            {"thread":"old","title":"Yesterday","unread":true},
            {"thread":"earlier","title":"Previous chapter","state":"failed"}
        ]}),
    );
    win.simulate_keystrokes("ctrl-l");
    let start = control_bounds(&view, win, "working").unwrap();
    let before = control_bounds(&view, win, "project-heading:none").unwrap();
    assert!(has(win, Role::Status, "2 working"));
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"writer","title":"Opening","state":"done","unread":true}
        ]}),
    );
    assert!(has(win, Role::Status, "1 working"));
    assert!(control_bounds(&view, win, "unread").is_none());
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"index","title":"Index","state":"failed","unread":true}
        ]}),
    );
    assert!(has(win, Role::Status, "1 new failure"));
    assert!(has(win, Role::Status, "1 new reply"));
    assert_eq!(control_bounds(&view, win, "project-heading:none").unwrap(), before);
    assert_eq!(control_bounds(&view, win, "failed").unwrap().top(), start.top());
    assert!(control_bounds(&view, win, "stop-all").is_none());
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"index","title":"Index","state":"failed","unread":false}
        ]}),
    );
    assert!(control_bounds(&view, win, "failed").is_none());
    assert!(has(win, Role::Status, "1 new reply"));
    deliver(
        &view,
        win,
        json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"index","title":"Index","state":"failed","unread":true}
        ]}),
    );
    assert!(control_bounds(&view, win, "failed").is_none());
    click_drawer_control(&view, win, "unread");
    assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("writer")));
    win.simulate_keystrokes("ctrl-l");
    for id in ["working", "unread", "failed", "stop-all"] {
        assert!(control_bounds(&view, win, id).is_none(), "{id}");
    }
}

#[gpui::test]
fn a_thread_tip_only_covers_the_next_row_when_there_is_more_to_read(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let names = |title: &str| {
        json!({"event":"threads","threads":[
            {"thread":"walk","title":title,"updated":2},
            {"thread":"light","title":"Night watch","updated":1,"working":true}
        ]})
    };
    deliver(&view, win, names("Plan the coastal walk"));
    win.simulate_keystrokes("ctrl-l");
    let title = win.debug_bounds("thread-title-walk").unwrap();
    let point = gpui::point(title.left() + px(20.), title.center().y);
    win.simulate_mouse_move(point, None, Default::default());
    show_tip(win);
    assert!(win.debug_bounds("Tip: Plan the coastal walk").is_none());
    win.simulate_mouse_move(gpui::point(px(2.), px(6.)), None, Default::default());
    deliver(
        &view,
        win,
        names("Plan the coastal walk past the lighthouse and over the footbridge to the old town"),
    );
    win.simulate_mouse_move(point, None, Default::default());
    show_tip(win);
    const TIP: &str = "Tip: Plan the coastal walk past the lighthouse and over the footbridge to the old town";
    assert!(win.debug_bounds(TIP).is_some());
    deliver(&view, win, names("Coastal walk"));
    show_tip(win);
    assert!(win.debug_bounds(TIP).is_none());
    assert!(win.debug_bounds("Tip: Coastal walk").is_none());
    win.simulate_click(point, Default::default());
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.state().thread() == Some("walk")));
}
