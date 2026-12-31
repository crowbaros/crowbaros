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

fn locate(peer: &mut UnixStream, number: u64) -> Value {
    let request = next(peer);
    assert_eq!(request["op"], "workspace_preview_area");
    assert_eq!(request["preview"], number);
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    request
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

fn end_event(preview: u64, unavailable: bool) -> crate::events::Event {
    crate::events::Event::WorkspacePreviewEnded(crate::compositor::PreviewEnd { preview, unavailable })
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
    if view.read_with(win, |v, _| v.popped) {
        locate(peer, number);
    }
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
fn a_picture_behind_jump_to_latest_does_not_request_frames(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, versions());
    win.run_until_parked();
    let area = view.read_with(win, |v, _| v.frame.borrow().thread_area.unwrap());
    wheel_at(win, area.center(), -4096.);
    let number = show(&view, win, &mut peer, "right");
    let toggle = |win: &mut VisualTestContext| control_bounds(&view, win, "task-preview:right").unwrap().top();
    let top = control_bounds(&view, win, "task-preview-visit:right").unwrap().top();
    let offset = top - toggle(win);
    let scroll = |win: &mut VisualTestContext, delta| {
        wheel_at(win, area.center(), delta);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
    };
    scroll(win, f32::from(area.bottom() - top - px(20.)));
    let jump = control_bounds(&view, win, "newest").unwrap();
    let hidden_top = toggle(win) + offset;
    assert!(
        hidden_top < area.bottom() && hidden_top >= jump.top(),
        "{hidden_top:?} {jump:?} {area:?}"
    );
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    scroll(win, -80.);
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "112233");
    wait_for(win, |win| colour(&view, win, number) == Some([0x33, 0x22, 0x11, 255]));
}

#[gpui::test]
fn a_picture_behind_the_top_fade_does_not_request_frames(cx: &mut TestAppContext) {
    let mut parent = versions();
    parent["turns"][2]["answer"] = json!("Read the rest.\n\n".repeat(45));
    let (model, view, win, mut peer) = parent_surface(cx, false, parent);
    win.run_until_parked();
    let area = view.read_with(win, |v, _| v.frame.borrow().thread_area.unwrap());
    let toggle = |win: &mut VisualTestContext| control_bounds(&view, win, "task-preview:right").unwrap().top();
    let scroll = |win: &mut VisualTestContext, delta| {
        wheel_at(win, area.center(), delta);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
    };
    let centre = area.center().y - toggle(win);
    scroll(win, f32::from(centre));
    let number = show(&view, win, &mut peer, "right");
    let bottom = control_bounds(&view, win, "task-preview-visit:right").unwrap().bottom();
    let offset = bottom - toggle(win);
    scroll(win, f32::from(area.top() - bottom + px(3.)));
    let behind = toggle(win) + offset - area.top();
    assert!(view.read_with(win, |v, _| v.scroll.active.fade_top));
    assert!(behind > px(0.) && behind < px(6.), "{behind:?}");
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    scroll(win, 80.);
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "112233");
    wait_for(win, |win| colour(&view, win, number) == Some([0x33, 0x22, 0x11, 255]));
}

#[gpui::test]
fn a_virtualized_turn_resumes_its_preview_without_another_press(cx: &mut TestAppContext) {
    let mut parent = short_parent();
    parent["turns"].as_array_mut().unwrap().extend(
        (4..=30).map(|turn| json!({"turn":turn, "message":"Read more", "state":"done", "answer":"Another chapter."})),
    );
    let (model, view, win, mut peer) = parent_surface(cx, false, parent);
    win.run_until_parked();
    let middle = view.read_with(win, |v, _| {
        assert!(v.scroll.active.is_list());
        v.scroll.active.bounds().center()
    });
    let scroll = |win: &mut VisualTestContext, delta| {
        wheel_at(win, middle, delta);
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
    };
    scroll(win, 100_000.);
    let number = show(&view, win, &mut peer, "right");
    scroll(win, -100_000.);
    assert!(control_bounds(&view, win, "task:right").is_none());
    assert_eq!(colour(&view, win, number), None);
    no_frames(&model, win, &mut peer);
    scroll(win, 100_000.);
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "000000");
    wait_for(win, |win| colour(&view, win, number) == Some([0, 0, 0, 255]));
    click_drawer_control(&view, win, "task-preview:right");
    close(&mut peer, number);
    no_frames(&model, win, &mut peer);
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
        crate::handle_events(&model, vec![end_event(number, true)], cx);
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
        crate::handle_events(&model, vec![end_event(number, true)], cx);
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

#[gpui::test]
fn a_request_chooser_hides_the_picture_and_stops_frames_until_dismissed(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    let number = show(&view, win, &mut peer, "right");
    let mut threads = children();
    for id in ["third", "fourth"] {
        threads["threads"].as_array_mut().unwrap().push(json!({
            "thread":id,"title":"Check another chapter","waiting":true,"working":true,
            "pending":[{"link":{"thread":id,"turn":1,"request":"continue"},"title":"Continue?"}]
        }));
    }
    model.update(win, |m, _| m.agent.handle_event(parse_agent_event(&threads).unwrap()));
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    assert!(colour(&view, win, number).is_some());
    let links = model.read_with(win, |m, _| {
        crate::drawer::rows::Activity::all(m.agent.state().threads(), m.agent.stopping_threads()).waiting
    });
    assert_eq!(links.len(), 2);
    win.update(|w, cx| view.update(cx, |v, cx| v.show_requests(&links, w, cx)));
    win.run_until_parked();
    assert!(has(win, Role::Dialog, "Waiting for you"));
    assert_eq!(colour(&view, win, number), None);
    no_frames(&model, win, &mut peer);
    win.update(|w, cx| view.update(cx, |v, cx| assert!(v.dismiss_requests(w, cx))));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "112233");
    wait_for(win, |win| colour(&view, win, number) == Some([0x33, 0x22, 0x11, 255]));
    win.update(|w, cx| view.update(cx, |v, cx| v.toggle_picker(w, cx)));
    win.run_until_parked();
    assert_eq!(colour(&view, win, number), None);
    no_frames(&model, win, &mut peer);
    win.update(|w, cx| view.update(cx, |v, cx| v.toggle_picker(w, cx)));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "223344");
    wait_for(win, |win| colour(&view, win, number) == Some([0x44, 0x33, 0x22, 255]));
}

fn preview_after_access_returns(
    cx: &mut TestAppContext,
    popped: bool,
    lost: crate::events::Event,
    back: crate::events::Event,
) {
    let (model, view, win, mut peer) = parent_surface(cx, popped, short_parent());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    let number = show(&view, win, &mut peer, "left");
    let toggle = control_bounds(&view, win, "task-preview:left").unwrap();
    let point = gpui::point(toggle.left() + px(22.), toggle.center().y);
    win.simulate_mouse_move(point, None, Default::default());
    win.cx.update(|cx| {
        crate::handle_events(&model, vec![end_event(number, false), lost, back], cx);
    });
    win.run_until_parked();
    close(&mut peer, number);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    assert!(!has(win, Role::Status, "Preview unavailable"));
    assert!(has(win, Role::Button, "Preview workspace for left"));
    super::super::projects::show_tip(win);
    assert!(win.debug_bounds("Tip: Hide workspace preview for left").is_none());
    assert!(win.debug_bounds("Tip: Preview workspace for left").is_some());
    assert_ne!(show(&view, win, &mut peer, "left"), number);
}

#[gpui::test]
fn a_minimized_then_restored_window_offers_a_new_preview_without_a_stale_error(cx: &mut TestAppContext) {
    use crate::events::Event::Snapshot;
    let mut minimized = desktop();
    minimized.clients[1].minimized = true;
    preview_after_access_returns(cx, false, Snapshot(minimized), Snapshot(desktop()));
}

#[gpui::test]
fn restoring_a_minimized_agent_offers_a_new_preview_without_a_stale_error(cx: &mut TestAppContext) {
    use crate::events::Event::Snapshot;
    let mut restored = desktop();
    restored.clients.push(Client {
        address: "0x4".into(),
        class: crate::agent::WINDOW_APP_ID.into(),
        ..Default::default()
    });
    let mut minimized = restored.clone();
    minimized.clients.last_mut().unwrap().minimized = true;
    preview_after_access_returns(cx, true, Snapshot(minimized), Snapshot(restored));
}

#[gpui::test]
fn returning_to_a_hidden_agent_after_a_visit_offers_fresh_previews_for_both_children(cx: &mut TestAppContext) {
    use crate::events::Event::Snapshot;
    let (model, view, win, mut peer) = parent_surface(cx, true, short_parent());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    let left = show(&view, win, &mut peer, "left");
    let right = show(&view, win, &mut peer, "right");
    click_drawer_control(&view, win, "task-preview-visit:right");
    recheck(&mut peer, &desktop());
    expect(
        &mut peer,
        arrangement("visit", Some("0x2"), None),
        json!({"reply":"ok"}),
    );
    let mut visiting = desktop();
    visiting.visiting = Some("two".into());
    win.cx.update(|cx| {
        crate::handle_events(
            &model,
            vec![
                end_event(left, false),
                end_event(right, false),
                Snapshot(visiting),
                Snapshot(desktop()),
            ],
            cx,
        );
    });
    win.run_until_parked();
    close(&mut peer, left);
    close(&mut peer, right);
    no_frames(&model, win, &mut peer);
    assert!(!has(win, Role::Status, "Preview unavailable"));
    for (task, number) in [("left", left), ("right", right)] {
        assert_eq!(colour(&view, win, number), None);
        assert!(has(win, Role::Button, &format!("Preview workspace for {task}")));
        assert!(control_bounds(&view, win, &format!("task-workspace:{task}")).is_some());
    }
    assert_ne!(show(&view, win, &mut peer, "right"), right);
}

#[gpui::test]
fn an_ended_grant_clears_only_its_own_late_frame_error(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, true, short_parent());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    let failed = |win: &mut VisualTestContext, peer: &mut UnixStream| {
        let number = show(&view, win, peer, "left");
        win.executor().advance_clock(Duration::from_millis(500));
        win.run_until_parked();
        assert_eq!(request(peer), number);
        peer.write_all(&framed(
            r#"{"reply":"error","message":"workspace preview unavailable"}"#,
        ))
        .unwrap();
        wait_for(win, |win| has(win, Role::Status, "Preview unavailable"));
        close(peer, number);
        number
    };
    let ended = |win: &mut VisualTestContext, number| {
        win.cx.update(|cx| {
            crate::handle_events(&model, vec![end_event(number, false)], cx);
        });
        win.run_until_parked();
    };
    let old = failed(win, &mut peer);
    ended(win, old);
    assert!(has(win, Role::Button, "Preview workspace for left"));
    let current = failed(win, &mut peer);
    ended(win, old);
    assert!(has(win, Role::Button, "Retry workspace preview for left"));
    ended(win, current);
    assert!(has(win, Role::Button, "Preview workspace for left"));
    no_frames(&model, win, &mut peer);
}

#[gpui::test]
fn after_stop_and_resume_the_row_offers_a_new_preview_without_a_stale_error(cx: &mut TestAppContext) {
    use crate::{compositor::SharesSnapshot, events::Event::SharesChanged};
    preview_after_access_returns(
        cx,
        false,
        SharesChanged(SharesSnapshot {
            stopped: true,
            ..Default::default()
        }),
        SharesChanged(SharesSnapshot::default()),
    );
}

#[gpui::test]
fn a_popped_picture_tracks_its_area_and_waits_for_visibility_before_requesting_another_frame(cx: &mut TestAppContext) {
    use crate::events::Event::WorkspacePreviewVisibility;
    let (model, view, win, mut peer) = parent_surface(cx, true, versions());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    let middle = view.read_with(win, |v, _| v.scroll.active.bounds().center());
    wheel_at(win, middle, -4096.);
    click_drawer_control(&view, win, "task-preview:right");
    let number = open(&mut peer, "two", "0x2");
    let first = locate(&mut peer, number);
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "112233");
    wait_for(win, |win| colour(&view, win, number).is_some());
    let bounds = control_bounds(&view, win, "task-preview-visit:right").unwrap();
    let x = f32::from(bounds.left()).floor() as u32;
    let y = f32::from(bounds.top()).floor() as u32;
    assert_eq!(first["x"], x);
    assert_eq!(first["y"], y);
    assert_eq!(first["width"], f32::from(bounds.right()).ceil() as u32 - x);
    assert_eq!(first["height"], f32::from(bounds.bottom()).ceil() as u32 - y);
    let visibility = |win: &mut VisualTestContext, visible| {
        win.cx.update(|cx| {
            crate::handle_events(&model, vec![WorkspacePreviewVisibility(number, visible)], cx);
        });
        win.run_until_parked();
    };
    win.executor().advance_clock(Duration::from_millis(500));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    visibility(win, false);
    draw(&mut peer, number, "ffffff");
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    assert!(control_bounds(&view, win, "task-preview-visit:right").is_none());
    wheel_at(win, middle, 24.);
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let moved = locate(&mut peer, number);
    assert!(moved["y"].as_u64().unwrap() > u64::from(y));
    no_frames(&model, win, &mut peer);
    visibility(win, true);
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "445566");
    wait_for(win, |win| colour(&view, win, number) == Some([0x66, 0x55, 0x44, 255]));
    win.executor().advance_clock(Duration::from_millis(500));
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    peer.write_all(&framed(
        &json!({"reply":"workspace_preview_paused","preview":number}).to_string(),
    ))
    .unwrap();
    wait_for(win, |win| colour(&view, win, number).is_none());
    no_frames(&model, win, &mut peer);
    assert!(!has(win, Role::Status, "Preview unavailable"));
    visibility(win, true);
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "112233");
    wait_for(win, |win| colour(&view, win, number) == Some([0x33, 0x22, 0x11, 255]));
}

#[gpui::test]
fn machine_activity_pauses_visible_workspace_previews_and_disconnect_releases_them(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    let handle = win.update(|w, _| w.window_handle());
    model.update(win, |m, _| m.agent_window = Some(handle));
    let number = show(&view, win, &mut peer, "right");
    let cover = |win: &mut VisualTestContext, peer: &mut UnixStream| {
        win.update(|w, cx| view.update(cx, |v, cx| v.show_machine_activity(w, cx)));
        win.run_until_parked();
        assert!(has(win, Role::Dialog, "Activity"));
        assert_eq!(colour(&view, win, number), None);
        no_frames(&model, win, peer);
    };
    cover(win, &mut peer);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert_eq!(request(&mut peer), number);
    draw(&mut peer, number, "112233");
    wait_for(win, |win| colour(&view, win, number) == Some([0x33, 0x22, 0x11, 255]));
    cover(win, &mut peer);
    win.cx.update(|cx| {
        crate::drawer::handle_agent_event(&model, crate::agent::AgentEvent::Disconnected, cx);
    });
    close(&mut peer, number);
    no_frames(&model, win, &mut peer);
    assert_eq!(colour(&view, win, number), None);
    assert!(has(win, Role::Dialog, "Activity"));
}
