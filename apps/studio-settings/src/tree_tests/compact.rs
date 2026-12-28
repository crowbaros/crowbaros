use super::tests::{click_control, fake_backends, keypress};
use crate::{Settings, pages::PageId};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};

pub(super) fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
}

pub(super) fn visible(cx: &mut VisualTestContext, role: Role, name: &str) {
    let report = assert_window_tree(cx);
    let element = report.find(role, name).unwrap_or_else(|| panic!("missing {name}"));
    let bounds = element.bounds.unwrap_or_else(|| panic!("no bounds for {name}"));
    let (width, height) = cx.update(|w, _| {
        let frame = w.viewport_size();
        let scale = f64::from(w.scale_factor());
        (
            f64::from(f32::from(frame.width)) * scale,
            f64::from(f32::from(frame.height)) * scale,
        )
    });
    assert!(
        bounds.x0 >= 0.
            && bounds.y0 >= 0.
            && bounds.x1 <= width
            && bounds.y1 <= height
            && bounds.height() >= 16.
            && bounds.width() >= 20.
            && !element.hidden,
        "{name} at {width}×{height} {bounds:?}"
    );
}

pub(super) fn focused(cx: &mut VisualTestContext, role: Role, name: &str) {
    visible(cx, role, name);
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(report.find(role, name).unwrap().id, tree.focus, "{name}");
}

#[gpui::test]
fn the_shortest_window_offers_full_screen_and_a_way_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 209., 27.);
    assert!(!cx.update(|w, _| w.is_fullscreen()));
    visible(cx, Role::Heading, "Appearance");
    focused(cx, Role::Button, "Full screen");
    click_control(cx, Role::Button, "Full screen");
    assert!(cx.update(|w, _| w.is_fullscreen()));
    resize(cx, 213., 133.);
    visible(cx, Role::Button, "Exit full screen");
    visible(cx, Role::Button, "Settings pages: Appearance");
    keypress(cx, "f11");
    assert!(!cx.update(|w, _| w.is_fullscreen()));
    resize(cx, 209., 27.);
    focused(cx, Role::Button, "Full screen");
}

#[gpui::test]
fn choose_a_page_by_pointer_or_keyboard_without_a_permanent_sidebar(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height) in [(316., 94.), (213., 133.), (636., 294.), (496., 650.)] {
        resize(cx, width, height);
        visible(cx, Role::Button, "Settings pages: Appearance");
        let closed = assert_window_tree(cx);
        assert!(closed.find(Role::Tab, "Displays").is_none());
        assert_eq!(
            closed
                .find(Role::Button, "Settings pages: Appearance")
                .unwrap()
                .expanded,
            Some(false)
        );
        click_control(cx, Role::Button, "Settings pages: Appearance");
        focused(cx, Role::Tab, "Appearance");
        assert_eq!(
            assert_window_tree(cx).find(Role::Button, "Back").unwrap().expanded,
            Some(true)
        );
        keypress(cx, "end");
        focused(cx, Role::Tab, "Storage");
        keypress(cx, "enter");
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Storage);
        focused(cx, Role::Button, "Settings pages: Storage");
        keypress(cx, "ctrl-l");
        focused(cx, Role::Tab, "Storage");
        keypress(cx, "home");
        focused(cx, Role::Tab, "Appearance");
        click_control(cx, Role::Button, "Back");
        focused(cx, Role::Button, "Settings pages: Storage");
        keypress(cx, "ctrl-l");
        keypress(cx, "home");
        click_control(cx, Role::Tab, "Appearance");
        focused(cx, Role::Button, "Settings pages: Appearance");
    }
    resize(cx, 800., 640.);
    focused(cx, Role::Tab, "Appearance");
}

#[test]
fn remote_access_leaves_room_for_full_screen_at_large_type() {
    let mut app = super::typography::text_app();
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    super::icons::large_text(&paths, 20, None);
    let (_, cx) = app.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::RemoteAccess, w, cx));
    for width in [209., 252., 320.] {
        resize(cx, width, 160.);
        visible(cx, Role::Button, "Settings pages: Remote Access");
        visible(cx, Role::Button, "Full screen");
    }
}

pub(super) fn focused_control(cx: &mut VisualTestContext) -> (Role, String) {
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let focused = report
        .controls
        .iter()
        .find(|c| c.id == tree.focus)
        .expect("focused control");
    (focused.role, focused.name.clone())
}

pub(super) fn wheel(cx: &mut VisualTestContext, lines: f32) {
    let viewport = cx.update(|w, _| w.viewport_size());
    let position = gpui::point(viewport.width - px(60.), viewport.height * 0.7);
    wheel_at(cx, position, lines);
}

fn wheel_at(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>, lines: f32) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., lines)),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_wheel_can_reach_the_last_page_without_moving_the_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-l");
    focused(cx, Role::Tab, "Appearance");
    wheel(cx, -30.);
    visible(cx, Role::Tab, "Storage");
    assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Appearance);
    click_control(cx, Role::Tab, "Storage");
    assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Storage);
}

pub(super) fn repeated_click(cx: &mut VisualTestContext, role: Role, label: &str) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let scale = cx.update(|w, _| w.scale_factor());
    let position = assert_window_tree(cx)
        .find(role, label)
        .unwrap()
        .center_logical(scale)
        .unwrap();
    cx.simulate_mouse_move(position, None, Default::default());
    cx.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_short_window_can_tab_from_the_page_menu_past_full_screen_to_the_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 316., 124.);
    keypress(cx, "ctrl-l");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Settings pages: Appearance");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "tab");
    focused(cx, Role::Tab, "Themes");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Customize");
    keypress(cx, "shift-tab");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Full screen");
    resize(cx, 504., 284.);
    focused(cx, Role::Button, "Settings pages: Appearance");
    assert!(assert_window_tree(cx).find(Role::Button, "Full screen").is_none());
}

#[gpui::test]
fn a_page_list_keeps_keyboard_navigation_when_full_screen_disappears(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 316., 124.);
    keypress(cx, "ctrl-l");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Full screen");
    resize(cx, 636., 324.);
    focused(cx, Role::Tab, "Appearance");
    keypress(cx, "down");
    focused(cx, Role::Tab, "Wallpapers");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Settings pages: Appearance");
}

#[gpui::test]
fn full_screen_returns_keyboard_focus_from_the_title_bar(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let handle = cx.update(|w, _| w.window_handle());
    cx.simulate_window_decorations_change(
        handle,
        gpui::Decorations::Client {
            tiling: Default::default(),
        },
    );
    resize(cx, 636., 324.);
    keypress(cx, "ctrl-l");
    keypress(cx, "escape");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Close");
    keypress(cx, "f11");
    resize(cx, 640., 400.);
    focused(cx, Role::Button, "Settings pages: Appearance");
    keypress(cx, "ctrl-l");
    focused(cx, Role::Tab, "Appearance");
    keypress(cx, "escape");
    keypress(cx, "f11");
    resize(cx, 636., 324.);
    resize(cx, 209., crowbar_ui::TITLEBAR_HEIGHT + 27.);
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Close");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Full screen");
}
