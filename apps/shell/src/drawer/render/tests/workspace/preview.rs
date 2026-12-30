// SPDX-License-Identifier: MIT
use super::*;

fn next(peer: &mut UnixStream) -> Value {
    loop {
        let request: Value = serde_json::from_str(&read_frame(peer)).unwrap();
        if request["op"] != "focus_agent" {
            return request;
        }
        peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    }
}

fn open(peer: &mut UnixStream, thread: &str, window: &str) -> u64 {
    let request = next(peer);
    let number = request["preview"].as_u64().unwrap();
    assert_eq!(
        request,
        json!({"op":"open_workspace_preview","preview":number,"thread":thread,"window":window})
    );
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    number
}

fn request(peer: &mut UnixStream) -> u64 {
    let request = next(peer);
    let number = request["preview"].as_u64().unwrap();
    assert_eq!(request, json!({"op":"workspace_preview","preview":number,"width":192}));
    number
}

fn draw(peer: &mut UnixStream, number: u64, rgb: &str) {
    let reply =
        json!({"reply":"workspace_preview","preview":number,"width":192,"height":120,"rgb":rgb.repeat(192*120)});
    peer.write_all(&framed(&reply.to_string())).unwrap();
}

fn close(peer: &mut UnixStream, number: u64) {
    expect(
        peer,
        json!({"op":"close_workspace_preview","preview":number}),
        json!({"reply":"ok"}),
    );
}

fn no_frames(model: &Entity<Model>, win: &mut VisualTestContext, peer: &mut UnixStream) {
    win.executor().advance_clock(Duration::from_secs(5));
    win.run_until_parked();
    model.read_with(win, |m, _| m.compositor.follow_window(None));
    expect(peer, json!({"op":"follow_window","id":null}), json!({"reply":"ok"}));
}

fn wait_for(win: &mut VisualTestContext, mut shown: impl FnMut(&mut VisualTestContext) -> bool) {
    let start = Instant::now();
    loop {
        win.run_until_parked();
        if shown(win) {
            return;
        }
        assert!(start.elapsed() < PATIENCE, "preview did not settle");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn colour(view: &Entity<AgentSurface>, win: &mut VisualTestContext, number: u64) -> Option<[u8; 4]> {
    view.read_with(win, |v, _| {
        let preview = v.workspace_previews().active().iter().find(|p| p.number() == number)?;
        let pixel = preview.image.as_ref()?.as_bytes(0)?.first_chunk::<4>()?;
        Some(*pixel)
    })
}

fn show(view: &Entity<AgentSurface>, win: &mut VisualTestContext, peer: &mut UnixStream, task: &str) -> u64 {
    let (thread, window, rgb, bgra) = match task {
        "left" => ("one", "0x1", "123456", [0x56, 0x34, 0x12, 255]),
        "right" => ("two", "0x2", "fedcba", [0xba, 0xdc, 0xfe, 255]),
        _ => unreachable!(),
    };
    click_drawer_control(view, win, &format!("task-preview:{task}"));
    let number = open(peer, thread, window);
    assert_eq!(request(peer), number);
    assert!(control_bounds(view, win, &format!("task-preview-visit:{task}")).is_none());
    draw(peer, number, rgb);
    wait_for(win, |win| colour(view, win, number) == Some(bgra));
    assert!(control_bounds(view, win, &format!("task-preview-visit:{task}")).is_some());
    number
}

#[gpui::test]
fn two_live_previews_visit_the_clicked_child_and_each_stops_independently(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.simulate_input("Keep this draft");
    win.run_until_parked();
    no_frames(&model, win, &mut peer);
    let left = show(&view, win, &mut peer, "left");
    let right = show(&view, win, &mut peer, "right");
    assert_ne!(left, right);
    click_drawer_control(&view, win, "task-preview-visit:right");
    recheck(&mut peer, &desktop());
    expect(
        &mut peer,
        arrangement("visit", Some("0x2"), None),
        json!({"reply":"ok"}),
    );
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Keep this draft");
        assert_eq!(m.agent.state().thread(), Some("parent"));
    });
    win.executor().advance_clock(Duration::from_millis(500));
    win.run_until_parked();
    let first = request(&mut peer);
    draw(&mut peer, first, "abcdef");
    let other = request(&mut peer);
    assert!((first == left && other == right) || (first == right && other == left));
    draw(&mut peer, other, "abcdef");
    wait_for(win, |win| {
        [left, right]
            .into_iter()
            .all(|n| colour(&view, win, n) == Some([0xef, 0xcd, 0xab, 255]))
    });
    click_drawer_control(&view, win, "task-preview:left");
    close(&mut peer, left);
    assert_eq!(colour(&view, win, left), None);
    win.executor().advance_clock(Duration::from_secs(2));
    win.run_until_parked();
    assert_eq!(request(&mut peer), right);
    click_drawer_control(&view, win, "task-preview:right");
    draw(&mut peer, right, "ffeedd");
    close(&mut peer, right);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, right), None);
    assert!(control_bounds(&view, win, "task-workspace:right").is_some());
    assert!(control_bounds(&view, win, "task:right").is_some());
}

#[gpui::test]
fn a_preview_scrolled_out_of_view_forgets_the_image_and_requests_nothing_until_visible(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, versions());
    win.run_until_parked();
    let middle = view.read_with(win, |v, _| v.scroll.active.bounds().center());
    wheel_at(win, middle, -4096.);
    let number = show(&view, win, &mut peer, "right");
    win.executor().advance_clock(Duration::from_millis(500));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    wheel_at(win, middle, 4096.);
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert_eq!(colour(&view, win, number), None);
    draw(&mut peer, number, "ab1234");
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    wheel_at(win, middle, -4096.);
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
    draw(&mut peer, number, "000000");
    wait_for(win, |win| colour(&view, win, number) == Some([0, 0, 0, 255]));
    win.update(|window, cx| view.update(cx, |v, cx| v.prepare_put_away(window, cx)));
    let mut acknowledge = || {
        let operation = next(&mut peer);
        peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        operation
    };
    let closing = [acknowledge(), acknowledge()];
    assert!(closing.contains(&json!({"op":"unfocus_agent"})));
    assert!(closing.contains(&json!({"op":"close_workspace_preview","preview":number})));
    no_frames(&model, win, &mut peer);
    view.read_with(win, |v, _| assert!(v.workspace_previews().active().is_empty()));
}

#[gpui::test]
fn a_denial_drops_the_image_without_losing_the_record_or_visit_and_a_late_frame_cannot_revive_it(
    cx: &mut TestAppContext,
) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    focus_button(win, "Preview workspace for right");
    press_and_hold(win, "space");
    let number = open(&mut peer, "two", "0x2");
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "345678");
    wait_for(win, |win| colour(&view, win, number).is_some());
    win.executor().advance_clock(Duration::from_millis(500));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    win.cx.update(|cx| {
        crate::handle_events(&model, vec![crate::events::Event::WorkspacePreviewEnded(number)], cx);
    });
    win.run_until_parked();
    assert!(has(win, Role::Status, "Preview unavailable"));
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
    draw(&mut peer, number, "ff0000");
    close(&mut peer, number);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    assert!(control_bounds(&view, win, "task:right").is_some());
    click_drawer_control(&view, win, "task-workspace:right");
    recheck(&mut peer, &desktop());
    expect(
        &mut peer,
        arrangement("visit", Some("0x2"), None),
        json!({"reply":"ok"}),
    );
    let fresh = show(&view, win, &mut peer, "right");
    assert_ne!(number, fresh);
    win.cx.update(|cx| {
        crate::handle_events(&model, vec![crate::events::Event::WorkspacePreviewEnded(number)], cx);
    });
    assert!(colour(&view, win, fresh).is_some());
    model.update(win, |m, _| m.snapshot.locked = true);
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    close(&mut peer, fresh);
    assert_eq!(colour(&view, win, fresh), None);
    model.update(win, |m, _| m.snapshot.locked = false);
    win.update(|w, _| w.refresh());
    no_frames(&model, win, &mut peer);
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
}

#[gpui::test]
fn a_refused_preview_never_requests_a_frame_and_can_be_opened_again_by_keyboard(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    click_drawer_control(&view, win, "task-preview:right");
    let rejected = next(&mut peer);
    assert_eq!(rejected["op"], "open_workspace_preview");
    peer.write_all(&framed(r#"{"reply":"error","message":"permission denied"}"#))
        .unwrap();
    wait_for(win, |win| has(win, Role::Status, "Preview unavailable"));
    close(&mut peer, rejected["preview"].as_u64().unwrap());
    no_frames(&model, win, &mut peer);
    for id in ["task:right", "task-workspace:right", "task-bring:right:0x2"] {
        assert!(control_bounds(&view, win, id).is_some(), "{id}");
    }
    let left = show(&view, win, &mut peer, "left");
    assert!(has(win, Role::Status, "Preview unavailable"));
    click_drawer_control(&view, win, "task-preview:left");
    close(&mut peer, left);
    focus_button(win, "Retry workspace preview for right");
    press_and_hold(win, "enter");
    let number = open(&mut peer, "two", "0x2");
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "785634");
    wait_for(win, |win| colour(&view, win, number).is_some());
    assert!(!has(win, Role::Status, "Preview unavailable"));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus
            && node.label() == Some("Hide workspace preview for right")
            && node.is_expanded() == Some(true)
    }));
    press_and_hold(win, "space");
    close(&mut peer, number);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
}

#[gpui::test]
fn changing_owner_access_or_conversation_drops_the_grant_even_if_the_same_task_returns(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    let redraw = |win: &mut VisualTestContext| {
        win.update(|window, _| window.refresh());
        win.run_until_parked();
    };
    let owner = show(&view, win, &mut peer, "right");
    model.update(win, |m, _| m.snapshot.clients[2].thread = Some("one".into()));
    redraw(win);
    close(&mut peer, owner);
    assert_eq!(colour(&view, win, owner), None);
    assert!(control_bounds(&view, win, "task-workspace:right").is_some());
    model.update(win, |m, _| m.snapshot = desktop());
    redraw(win);
    no_frames(&model, win, &mut peer);
    let permission = show(&view, win, &mut peer, "right");
    let mut limited = children();
    limited["threads"][2]["parent"]["access"] = json!("files-only");
    model.update(win, |m, _| m.agent.handle_event(parse_agent_event(&limited).unwrap()));
    redraw(win);
    close(&mut peer, permission);
    assert_eq!(colour(&view, win, permission), None);
    assert!(control_bounds(&view, win, "task:right").is_some());
    assert!(control_bounds(&view, win, "task-preview:right").is_none());
    model.update(win, |m, _| {
        m.agent.handle_event(parse_agent_event(&children()).unwrap())
    });
    redraw(win);
    no_frames(&model, win, &mut peer);
    let row = show(&view, win, &mut peer, "right");
    click_drawer_control(&view, win, "threads");
    close(&mut peer, row);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, row), None);
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    no_frames(&model, win, &mut peer);
    assert!(control_bounds(&view, win, "task-preview:right").is_some());
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
    let reopened = show(&view, win, &mut peer, "right");
    click_drawer_control(&view, win, "task:right");
    close(&mut peer, reopened);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, reopened), None);
    model.read_with(win, |m, _| assert_eq!(m.agent.state().thread(), Some("two")));
}

#[gpui::test]
fn restoring_access_before_the_next_paint_cannot_restore_a_preview(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    let first = show(&view, win, &mut peer, "right");
    let mut limited = children();
    limited["threads"][2]["parent"]["access"] = json!("files-only");
    win.cx.update(|cx| {
        for event in [limited, children()] {
            crate::drawer::handle_agent_event(&model, parse_agent_event(&event).unwrap(), cx);
        }
    });
    close(&mut peer, first);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, first), None);
    assert!(control_bounds(&view, win, "task-preview:right").is_some());
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
    let second = show(&view, win, &mut peer, "right");
    assert_ne!(first, second);
    win.cx.update(|cx| {
        crate::drawer::handle_agent_event(&model, crate::agent::AgentEvent::Disconnected, cx);
    });
    close(&mut peer, second);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, second), None);
}

#[test]
fn a_narrow_drawer_keeps_the_live_picture_and_a_partial_result_reachable_at_large_text() {
    let (mut cx, model) = super::super::large_text_drawer(child_drawer);
    let mut parent = short_parent();
    parent["turns"][1]["tasks"][0]["state"] = json!("failed");
    let (model, view, win, mut peer) = with_parent(&mut cx, model, false, parent);
    win.simulate_resize(size(px(360.), px(1440.)));
    win.run_until_parked();
    let number = show(&view, win, &mut peer, "right");
    for dark in [false, true] {
        let theme = crowbar_theme::builtin_themes()
            .into_iter()
            .find(|theme| crate::theme::Palette::from_colors(&theme.colors).is_dark() == dark)
            .unwrap();
        model.update(win, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::text_size(20);
            m.themes = Some(catalog);
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        let area = view.read_with(win, |v, _| v.scroll.active.bounds());
        let mut occupied = Vec::new();
        for id in [
            "task:right",
            "task-workspace:right",
            "task-preview:right",
            "task-preview-visit:right",
            "task-bring:right:0x2",
            "review-result:right",
        ] {
            let bounds = control_bounds(&view, win, id).unwrap();
            assert_eq!(bounds.intersect(&area), bounds, "{id} in {area:?}");
            assert!(
                !bounds.is_empty() && occupied.iter().all(|other| bounds.intersect(other).is_empty()),
                "{id}"
            );
            occupied.push(bounds);
        }
    }
    win.executor().advance_clock(Duration::from_millis(500));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    peer.write_all(&framed(r#"{"reply":"error","message":"unavailable"}"#))
        .unwrap();
    wait_for(win, |win| has(win, Role::Status, "Preview unavailable"));
    close(&mut peer, number);
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
    click_drawer_control(&view, win, "review-result:right");
    model.read_with(win, |m, _| assert_eq!(m.agent.state().thread(), Some("two")));
    no_frames(&model, win, &mut peer);
}
