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
            "parent":{"thread":"t-16","turn":1,"group":"check","task":"review"},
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
    win.simulate_keystrokes("ctrl-l shift-f10 down down enter");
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
    win.simulate_keystrokes("down down down right");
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
    click_drawer_control(&view, win, "project-heading:one");
    click_drawer_control(&view, win, "project-heading:two");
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
        view.read_with(win, |v, _| v.thread_menu.as_ref().map(|m| m.row)),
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
    assert!(view.read_with(win, |v, _| v.thread_menu.as_ref().unwrap().copy_beside));
    hover_drawer_control(&view, win, "thread-menu:project-icon");
    assert!(!has(win, Role::Menu, "Project icon"));
}

#[gpui::test]
fn opening_the_icon_menu_by_pointer_leaves_one_active_item_in_the_project_menu(cx: &mut TestAppContext) {
    let (view, win) = wide_project_menu(cx);
    let row = |win: &mut VisualTestContext| view.read_with(win, |v, _| v.thread_menu.as_ref().map(|m| m.row));
    click_drawer_control(&view, win, "project-options:one");
    assert_eq!(row(win), Some(Some(0)));
    hover_drawer_control(&view, win, "thread-menu:project-icon");
    assert!(has(win, Role::Menu, "Project icon"));
    assert_eq!(row(win), Some(Some(3)));
    win.simulate_keystrokes("left");
    assert!(!has(win, Role::Menu, "Project icon"));
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Menu, "Project icon"));
    assert_eq!(
        view.read_with(win, |v, cx| v.model.read(cx).agent.focused_project().map(str::to_owned)),
        None
    );
}
