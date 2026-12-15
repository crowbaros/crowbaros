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

#[gpui::test]
fn a_draft_survives_resizing_and_the_close_prompt_stays_in_reach(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 800., 640.);
    keypress(cx, "right");
    assert!(cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
    visible(cx, Role::Status, "Unsaved changes");
    keypress(cx, "ctrl-q");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Discard & close");
    keypress(cx, "tab");
    focused(cx, Role::Tab, "Appearance");
    resize(cx, 636., 294.);
    focused(cx, Role::Button, "Keep editing");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Save changes");
    for (width, height) in [(213., 133.), (316., 94.), (636., 294.)] {
        resize(cx, width, height);
        visible(cx, Role::Button, "Undo");
        visible(cx, Role::Button, "Save changes");
        visible(cx, Role::Status, "Settings preview");
        assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_none());
        keypress(cx, "ctrl-q");
        focused(cx, Role::Button, "Keep editing");
        visible(cx, Role::Button, "Discard & close");
        keypress(cx, "escape");
        focused(cx, Role::Button, "Save changes");
    }
    resize(cx, 209., 27.);
    visible(cx, Role::Status, "Settings preview");
    keypress(cx, "ctrl-q");
    focused(cx, Role::Button, "Keep editing");
    visible(cx, Role::Button, "Discard & close");
    click_control(cx, Role::Button, "Keep editing");
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "f11");
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Undo");
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
    assert!(assert_window_tree(cx).find(Role::Button, "Save changes").is_none());
}

fn focused_control(cx: &mut VisualTestContext) -> (Role, String) {
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let focused = report
        .controls
        .iter()
        .find(|c| c.id == tree.focus)
        .expect("focused control");
    (focused.role, focused.name.clone())
}

#[gpui::test]
fn the_compact_gallery_keeps_the_focused_choice_between_navigation_and_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    for (width, height) in [(213., 133.), (316., 94.), (396., 215.), (636., 294.)] {
        resize(cx, width, height);
        let label = "Theme: Nullkeel Light";
        focused(cx, Role::RadioButton, label);
        let tree = assert_window_tree(cx);
        let card = tree.find(Role::RadioButton, label).unwrap().bounds.unwrap();
        let save = tree.find(Role::Button, "Save changes").unwrap().bounds.unwrap();
        let menu = tree
            .find(Role::Button, "Settings pages: Appearance")
            .unwrap()
            .bounds
            .unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            card.width() >= 104. * scale && card.y0 >= menu.y1 && card.y1 <= save.y0,
            "{width} {card:?} {menu:?} {save:?}"
        );
        keypress(cx, "down");
        let (role, wallpaper) = focused_control(cx);
        assert!(wallpaper.starts_with("Wallpaper: "), "{wallpaper}");
        visible(cx, role, &wallpaper);
        keypress(cx, "up");
        focused(cx, Role::RadioButton, label);
    }
    keypress(cx, "ctrl-z");
    focused(cx, Role::RadioButton, "Theme: Nullkeel Dark");
}

#[gpui::test]
fn search_and_inspection_are_in_view_on_a_narrow_desktop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-f");
    focused(cx, Role::TextInput, "Search themes");
    cx.simulate_input("warm");
    cx.run_until_parked();
    visible(cx, Role::Button, "Clear search");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Theme: Warm Paper");
    keypress(cx, "ctrl-i");
    focused(cx, Role::Button, "Accent & details");
    let mut reached_switch = false;
    for _ in 0..28 {
        keypress(cx, "tab");
        let (role, name) = focused_control(cx);
        visible(cx, role, &name);
        if name == "Reduced motion preference" {
            reached_switch = true;
            break;
        }
    }
    assert!(reached_switch);
}

#[gpui::test]
fn accented_choices_leave_space_for_their_labels_in_a_small_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 356.);
    keypress(cx, "ctrl-i");
    for _ in 0..20 {
        keypress(cx, "tab");
        if focused_control(cx).1.starts_with("Accent: ") {
            break;
        }
    }
    for name in ["Default", "Blue", "Orange", "Green", "Violet", "Rose"] {
        let label = format!("Accent: {name}");
        focused(cx, Role::RadioButton, &label);
        let tree = assert_window_tree(cx);
        let rect = tree.find(Role::RadioButton, &label).unwrap().bounds.unwrap();
        assert!(
            rect.width() >= 44. * cx.update(|w, _| f64::from(w.scale_factor())),
            "{name} {rect:?}"
        );
        keypress(cx, "right");
    }
}

pub(super) fn wheel(cx: &mut VisualTestContext, lines: f32) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    cx.simulate_event(ScrollEvent {
        position: point(px(60.), px(46.)),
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

#[gpui::test]
fn compact_history_reveals_the_selected_design_and_the_restore_prompt(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-h");
    for (width, height) in [(213., 133.), (316., 94.), (396., 215.), (636., 294.)] {
        resize(cx, width, height);
        visible(cx, Role::Status, "Selected · Revision 2 · Harbor");
        keypress(cx, "right");
        visible(cx, Role::Status, "Selected · Revision 1 · Nullkeel Dark");
        keypress(cx, "left");
        keypress(cx, "enter");
        focused(cx, Role::Button, "Cancel");
        visible(cx, Role::Button, "Confirm restore");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Confirm restore");
        keypress(cx, "escape");
        visible(cx, Role::Status, "Selected · Revision 2 · Harbor");
    }
    keypress(cx, "escape");
    focused(cx, Role::Button, "History");
    assert_eq!(store.display_appearance().unwrap(), before);
}

#[gpui::test]
fn blocked_draft_actions_explain_what_to_do_without_hiding_the_preview_scope(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    for key in ["ctrl-h", "ctrl-shift-w", "ctrl-alt-w"] {
        keypress(cx, key);
        let tree = assert_window_tree(cx);
        let save = tree.find(Role::Button, "Save changes").unwrap().bounds.unwrap();
        let notice = tree
            .controls
            .iter()
            .find(|c| {
                c.role == Role::Status
                    && c.name == "Save or undo first"
                    && c.bounds.is_some_and(|b| b.y0 >= save.y0 && b.y1 <= save.y1)
            })
            .expect("a visible explanation beside the draft actions");
        let tree = capture_window_tree(cx).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == notice.id).unwrap();
        assert!(node.description().unwrap().contains("before"));
        visible(cx, Role::Status, "Settings preview");
        focused(cx, Role::RadioButton, "Theme: Nullkeel Light");
        keypress(cx, "tab");
        keypress(cx, "shift-tab");
    }
    keypress(cx, "ctrl-z");
    assert!(assert_window_tree(cx).find(Role::Button, "Save changes").is_none());
}

#[gpui::test]
fn a_long_settings_error_leaves_the_draft_and_recovery_controls_reachable(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    let message = "Cannot write the appearance settings. Restore write permission for the settings directory and try Save changes again. Your draft is still available in Settings.";
    view.update(cx, |this, cx| {
        this.pages.appearance.state.error = Some(message.into());
        cx.notify();
    });
    cx.run_until_parked();
    for (width, height) in [(213., 133.), (316., 94.)] {
        resize(cx, width, height);
        visible(cx, Role::Button, "Undo");
        visible(cx, Role::Button, "Save changes");
        visible(cx, Role::Status, "Settings preview");
        visible(cx, Role::Button, "Error details");
        click_control(cx, Role::Button, "Error details");
        focused(cx, Role::Button, "Back");
        let top = |cx: &mut VisualTestContext| {
            assert_window_tree(cx)
                .find(Role::Alert, message)
                .unwrap()
                .bounds
                .unwrap()
                .y0
        };
        let start = top(cx);
        keypress(cx, "end");
        assert!(top(cx) < start);
        keypress(cx, "home");
        assert!((top(cx) - start).abs() < 1.);
        keypress(cx, "tab");
        focused(cx, Role::Button, "Reload saved");
        keypress(cx, "escape");
        focused(cx, Role::Button, "Error details");
        assert!(cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
    }
    click_control(cx, Role::Button, "Error details");
    keypress(cx, "tab");
    keypress(cx, "enter");
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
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
fn a_repeated_click_cannot_confirm_the_restore_under_the_pointer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-h");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Cancel");
    repeated_click(cx, Role::Button, "Confirm restore");
    assert_eq!(store.display_appearance().unwrap().revision(), before.revision());
    focused(cx, Role::Button, "Cancel");
    click_control(cx, Role::Button, "Confirm restore");
    assert_eq!(store.display_appearance().unwrap().revision(), before.revision() + 1);
}

#[gpui::test]
fn theme_search_keeps_the_first_match_and_empty_result_with_the_query(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 209., 27.);
    click_control(cx, Role::Button, "Full screen");
    resize(cx, 213., 133.);
    for draft in [false, true] {
        if draft {
            keypress(cx, "right");
        }
        for key in ["ctrl-l", "end", "home", "escape", "ctrl-f"] {
            keypress(cx, key);
        }
        for (query, role, label) in [
            ("warm", Role::RadioButton, "Theme: Warm Paper"),
            ("zzz", Role::Status, "No themes match your search"),
        ] {
            cx.simulate_input(query);
            cx.run_until_parked();
            focused(cx, Role::TextInput, "Search themes");
            let tree = assert_window_tree(cx);
            let field = tree.find(Role::TextInput, "Search themes").unwrap().bounds.unwrap();
            let result = tree
                .find(role, label)
                .and_then(|control| control.bounds)
                .unwrap_or_else(|| panic!("no visible {label} for draft {draft}"));
            let scale = cx.update(|w, _| f64::from(w.scale_factor()));
            let viewport = cx.read(|cx| {
                let page = &view.read(cx).pages.appearance;
                assert_eq!(page.state.has_unsaved_edits(), draft);
                page.scroll.bounds()
            });
            assert!(
                field.y0 >= f64::from(f32::from(viewport.top())) * scale
                    && result.y0 >= field.y1
                    && result.height() >= 20. * scale
                    && result.y1 <= f64::from(f32::from(viewport.bottom())) * scale,
                "{label} draft {draft} {field:?} {result:?} {viewport:?} at {scale}×"
            );
        }
        keypress(cx, "escape");
    }
}

#[gpui::test]
fn the_search_result_in_view_is_the_one_enter_will_try(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Theme: Nullkeel Light");
    keypress(cx, "ctrl-f");
    cx.simulate_input("nullkeel");
    cx.run_until_parked();
    focused(cx, Role::TextInput, "Search themes");
    visible(cx, Role::RadioButton, "Theme: Nullkeel Dark");
    assert!(cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Theme: Nullkeel Dark");
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
}

#[gpui::test]
fn a_pointer_can_review_then_cancel_a_restore_after_scrolling(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-h");
    for (width, height) in [(213., 133.), (316., 94.)] {
        resize(cx, width, height);
        wheel(cx, -40.);
        let tree = assert_window_tree(cx);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let review = tree.find(Role::Button, "Review restore…").unwrap();
        assert!(
            review.bounds.is_some_and(|b| b.height() >= 24. * scale),
            "{width}×{height} {:?}",
            review.bounds
        );
        click_control(cx, Role::Button, "Review restore…");
        focused(cx, Role::Button, "Cancel");
        visible(cx, Role::Button, "Confirm restore");
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Review restore…").is_none());
        let question = tree
            .controls
            .iter()
            .find(|c| c.name.starts_with("Restore Harbor with"))
            .unwrap();
        let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
        assert!(
            question
                .bounds
                .is_some_and(|b| b.y1 <= cancel.y0 && b.height() >= 16. * scale)
        );
        click_control(cx, Role::Button, "Cancel");
        assert!(assert_window_tree(cx).find(Role::Button, "Confirm restore").is_none());
        assert_eq!(store.display_appearance().unwrap(), before);
    }
}

#[gpui::test]
fn trying_the_first_match_leaves_the_search_field_and_focus_ring_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 209., 27.);
    click_control(cx, Role::Button, "Full screen");
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-f");
    cx.simulate_input("warm");
    cx.run_until_parked();
    keypress(cx, "enter");
    let label = "Theme: Warm Paper";
    for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (213., 133.)] {
        resize(cx, width, height);
        focused(cx, Role::RadioButton, label);
        let field = cx.debug_bounds("Theme search field").unwrap();
        let viewport = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let tree = assert_window_tree(cx);
        let tile = tree.find(Role::RadioButton, label).unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(
            field.top() >= viewport.top()
                && f64::from(f32::from(field.bottom())) * scale <= tile.y0 - 4. * scale
                && tile.y1 + 4. * scale <= f64::from(f32::from(viewport.bottom())) * scale,
            "{width} {field:?} {tile:?} {viewport:?} at {scale}×"
        );
    }
}

#[gpui::test]
fn the_compact_scroll_thumb_clears_the_focused_theme(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    for (key, label) in [("right", "Theme: Nullkeel Light"), ("home", "Theme: Nullkeel Dark")] {
        keypress(cx, key);
        focused(cx, Role::RadioButton, label);
        let tile = assert_window_tree(cx)
            .find(Role::RadioButton, label)
            .unwrap()
            .bounds
            .unwrap();
        cx.update(|w, cx| {
            let page = &view.read(cx).pages.appearance;
            let scale = w.scale_factor();
            let right = f32::from(page.scroll.bounds().right()) * scale;
            let thumb = w
                .painted_quads()
                .into_iter()
                .find(|q| {
                    let b = q.bounds;
                    b.origin.x.0 >= right - 14. * scale
                        && b.right().0 <= right
                        && b.size.height.0 >= 23. * scale
                        && b.size.width.0 >= 4. * scale
                })
                .unwrap();
            assert!(
                f64::from(thumb.bounds.origin.x.0) > tile.x1 + 4. * f64::from(scale),
                "{label} {tile:?} {:?} at {scale}×",
                thumb.bounds
            );
            let canvas = page.active_palette().canvas;
            let ink = u32::from(gpui::rgb(canvas).blend(thumb.background.as_solid().unwrap().to_rgb())) >> 8;
            let contrast = crowbar_theme::contrast_ratio(canvas, ink);
            assert!(contrast >= 3., "{label}: {contrast:.2}");
        });
    }
}

#[gpui::test]
fn the_small_saved_notice_keeps_the_instruction_to_reopen_apps(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    keypress(cx, "ctrl-s");
    let short = "Saved. Reopen affected apps.";
    let full = "Nullkeel Light saved. Reopen affected apps to see the new colors.";
    visible(cx, Role::Status, short);
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let notice = report.find(Role::Status, short).unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == notice.id).unwrap();
    assert_eq!(node.description(), Some(full));
    resize(cx, 980., 720.);
    visible(cx, Role::Status, full);
}

#[gpui::test]
fn history_keeps_a_way_back_when_the_last_action_is_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height) in [(213., 133.), (316., 94.), (636., 294.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-h");
        keypress(cx, "right");
        wheel(cx, -40.);
        visible(cx, Role::Button, "Review restore…");
        visible(cx, Role::Button, "Back to Appearance");
        visible(cx, Role::Button, "Settings pages: History");
        let tree = assert_window_tree(cx);
        let back = tree.find(Role::Button, "Back to Appearance").unwrap().bounds.unwrap();
        let pages = tree
            .find(Role::Button, "Settings pages: History")
            .unwrap()
            .bounds
            .unwrap();
        let top = cx.update(|w, cx| {
            let viewport = view.read(cx).pages.appearance.scroll.bounds();
            f64::from(f32::from(viewport.top()) * w.scale_factor())
        });
        assert!(
            back.x1 <= pages.x0 && back.y1 <= top && pages.y1 <= top,
            "{back:?} {pages:?}"
        );
        click_control(cx, Role::Button, "Settings pages: History");
        focused(cx, Role::Tab, "Appearance");
        keypress(cx, "escape");
        focused(cx, Role::Button, "Settings pages: History");
        click_control(cx, Role::Button, "Back to Appearance");
        focused(cx, Role::Button, "Settings pages: Appearance");
        assert_eq!(cx.read(|cx| view.read(cx).pages.appearance.scroll.offset().y), px(0.));
        assert_eq!(store.display_appearance().unwrap(), before);
    }
}

#[gpui::test]
fn a_draft_leaves_the_theme_tools_fully_visible_below_the_sample_at_the_top(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Theme: Nullkeel Light");
    for (width, height) in [(213., 133.), (232., 145.), (256., 160.), (284., 177.)] {
        resize(cx, width, height);
        wheel(cx, 40.);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let tree = assert_window_tree(cx);
        let viewport = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let bottom = f64::from(f32::from(viewport.bottom())) * scale;
        let preview = tree
            .controls
            .iter()
            .find(|c| c.name.starts_with("Desktop preview: Nullkeel Light"))
            .unwrap();
        let sample = preview.bounds.unwrap();
        assert!(sample.height() >= 28. * scale && sample.y0 >= f64::from(f32::from(viewport.top())) * scale);
        for label in ["Accent & details", "History"] {
            let button = tree.find(Role::Button, label).unwrap();
            assert!(
                button
                    .bounds
                    .is_some_and(|b| b.y0 >= sample.y1 && b.height() >= 24. * scale && b.y1 + 4. * scale <= bottom),
                "{width}×{height} {label} {:?} with sample {sample:?} above footer at {bottom}",
                button.bounds
            );
        }
        visible(cx, Role::Status, "Settings preview");
        visible(cx, Role::Button, "Save changes");
    }
    click_control(cx, Role::Button, "Accent & details");
    focused(cx, Role::Button, "Accent & details");
    assert!(cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
}

#[test]
fn the_wallpaper_name_fits_beside_the_compact_preview() {
    use gpui::{TestDispatcher, TextRun, font};
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = super::add_harbor(&paths);
    let picture = "harbor-west.png";
    crowbar_actions::appearance::apply_theme(&paths, &harbor.id, Some(picture)).unwrap();
    let (_, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    wheel(cx, 40.);
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let status = report.find(Role::Status, "Active theme: Harbor").unwrap();
    let (_, node) = tree.nodes.iter().find(|(key, _)| *key == status.id).unwrap();
    let caption = node.description().unwrap();
    assert!(caption.contains(picture), "{caption}");
    let needed = cx.update(|w, _| {
        let run = TextRun {
            font: font(crowbar_ui::FONT_UI),
            len: caption.len(),
            ..Default::default()
        };
        let line = w
            .text_system()
            .shape_line(caption.to_owned().into(), px(13.), &[run], None);
        f64::from(f32::from(line.width()) * w.scale_factor())
    });
    let width = status.bounds.unwrap().width();
    assert!(width >= needed, "{caption} needs {needed}, has {width}");
}

#[gpui::test]
fn the_compact_inspector_has_room_to_read_the_picture_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = super::add_harbor(&paths);
    crowbar_actions::appearance::apply_theme(&paths, &harbor.id, Some("harbor-west.png")).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 420.);
    keypress(cx, "ctrl-i");
    for _ in 0..24 {
        keypress(cx, "tab");
        if focused_control(cx).1 == "Reset theme" {
            break;
        }
    }
    focused(cx, Role::Button, "Reset theme");
    let tree = assert_window_tree(cx);
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let variant = tree
        .find(Role::Status, "Variant: Dark · Personal · harbor")
        .unwrap()
        .bounds
        .unwrap();
    let picture = tree
        .find(Role::Status, "Wallpaper: harbor-west.png · Saved choice")
        .unwrap()
        .bounds
        .unwrap();
    let reset = tree.find(Role::Button, "Reset theme").unwrap().bounds.unwrap();
    assert!(
        variant.width() >= 160. * scale && picture.width() >= 160. * scale,
        "{variant:?} {picture:?}"
    );
    assert!(
        variant.y1 <= picture.y0 && picture.height() >= 30. * scale && picture.y1 <= reset.y0,
        "{variant:?} {picture:?} {reset:?}"
    );
}

#[gpui::test]
fn a_short_window_can_tab_from_the_page_menu_past_full_screen_to_the_theme_tools(cx: &mut TestAppContext) {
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
    focused(cx, Role::Button, "Accent & details");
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
    focused(cx, Role::Tab, "Displays");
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
    keypress(cx, "ctrl-f");
    cx.simulate_input("warm");
    cx.run_until_parked();
    keypress(cx, "enter");
    keypress(cx, "ctrl-q");
    focused(cx, Role::Button, "Keep editing");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Close");
    keypress(cx, "f11");
    resize(cx, 640., 400.);
    focused(cx, Role::Button, "Keep editing");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Save changes");
    keypress(cx, "f11");
    resize(cx, 209., crowbar_ui::TITLEBAR_HEIGHT + 27.);
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Close");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Full screen");
}

#[gpui::test]
fn resizing_past_the_theme_arrows_returns_focus_to_the_selected_theme(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for arrow in ["Previous themes", "Next themes"] {
        resize(cx, 213., 133.);
        keypress(cx, "ctrl-f");
        keypress(cx, "tab");
        if arrow == "Next themes" {
            keypress(cx, "tab");
        }
        focused(cx, Role::Button, arrow);
        resize(cx, 640., 400.);
        visible(cx, Role::ScrollBar, "Browse themes");
        focused(cx, Role::RadioButton, "Theme: Nullkeel Dark");
    }
}

#[gpui::test]
fn resizing_a_restore_question_moves_focus_off_hidden_history_controls(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-h");
    for back in [false, true] {
        keypress(cx, "enter");
        focused(cx, Role::Button, "Cancel");
        keypress(cx, "shift-tab");
        if back {
            keypress(cx, "shift-tab");
            focused(cx, Role::Button, "Back to Appearance");
        } else {
            focused(cx, Role::Group, "Compare appearances");
        }
        resize(cx, 213., 133.);
        focused(cx, Role::Button, "Cancel");
        keypress(cx, "escape");
        visible(cx, Role::Status, "Selected · Revision 2 · Harbor");
        resize(cx, 980., 720.);
    }
    assert_eq!(store.display_appearance().unwrap(), before);
}

#[gpui::test]
fn opening_an_empty_search_keeps_the_previewed_theme_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    super::add_harbor(&paths);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height) in [(1280., 800.), (213., 133.)] {
        resize(cx, width, height);
        keypress(cx, "end");
        focused(cx, Role::RadioButton, "Theme: Harbor");
        keypress(cx, "ctrl-f");
        focused(cx, Role::TextInput, "Search themes");
        visible(cx, Role::RadioButton, "Theme: Harbor");
        keypress(cx, "enter");
        focused(cx, Role::RadioButton, "Theme: Harbor");
        keypress(cx, "ctrl-f");
        cx.simulate_input("nullkeel");
        cx.run_until_parked();
        visible(cx, Role::RadioButton, "Theme: Nullkeel Dark");
        keypress(cx, "enter");
        focused(cx, Role::RadioButton, "Theme: Nullkeel Dark");
        keypress(cx, "escape");
    }
}

#[gpui::test]
fn read_a_stacked_history_comparison_by_keyboard_without_choosing_another_revision(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-h");
    let offset = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.appearance.scroll.offset().y);
    let initial = offset(cx);
    keypress(cx, "shift-pagedown");
    assert!(offset(cx) < initial);
    for _ in 0..15 {
        keypress(cx, "shift-pagedown");
    }
    visible(cx, Role::Button, "Review restore…");
    for _ in 0..15 {
        keypress(cx, "shift-pageup");
    }
    visible(cx, Role::Status, "Selected · Revision 2 · Harbor");
    keypress(cx, "right");
    visible(cx, Role::Status, "Selected · Revision 1 · Nullkeel Dark");
    assert_eq!(store.display_appearance().unwrap(), before);
}

fn focus_accent_lock(cx: &mut VisualTestContext) {
    keypress(cx, "ctrl-i");
    for _ in 0..24 {
        keypress(cx, "tab");
        if focused_control(cx).1 == "Lock across themes" {
            break;
        }
    }
    focused(cx, Role::Switch, "Lock across themes");
}

#[gpui::test]
fn read_theme_sources_by_keyboard_without_changing_the_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    super::add_harbor(&paths);
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Theme: Harbor");
    focus_accent_lock(cx);
    let scroll = cx.read(|cx| view.read(cx).pages.appearance.scroll.clone());
    let initial = scroll.offset().y;
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let viewport = scroll.bounds();
    let top = f64::from(f32::from(viewport.top())) * scale;
    let bottom = f64::from(f32::from(viewport.bottom())) * scale;
    let variant = "Variant: Dark · Personal · harbor";
    let wallpaper = "Wallpaper: harbor-east.png · Theme default";
    let mut read_variant = false;
    let mut read_wallpaper = false;
    for _ in 0..6 {
        keypress(cx, "shift-pagedown");
        assert!(scroll.offset().y < initial);
        let tree = assert_window_tree(cx);
        let in_view = |name| {
            let field = tree.find(Role::Status, name).unwrap();
            !field.hidden && field.bounds.is_some_and(|b| b.y0 >= top && b.y1 <= bottom)
        };
        read_variant |= in_view(variant);
        read_wallpaper |= in_view(wallpaper);
        if read_variant && read_wallpaper {
            break;
        }
    }
    assert!(
        read_variant && read_wallpaper,
        "variant {read_variant}, wallpaper {read_wallpaper}"
    );
    let offset = scroll.offset().y;
    keypress(cx, "enter");
    assert_eq!(scroll.offset().y, offset);
    keypress(cx, "shift-pageup");
    assert!(scroll.offset().y > offset);
    assert_eq!(focused_control(cx), (Role::Group, "Theme details".into()));
    keypress(cx, "tab");
    assert_eq!(focused_control(cx), (Role::Button, "Reset theme".into()));
    focused(cx, Role::Button, "Reset theme");
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::Switch, "Lock across themes").unwrap().toggled,
        Some(gpui::Toggled::False)
    );
    for name in ["Theme: Harbor", "Wallpaper: harbor-east.png", "Accent: Default"] {
        assert_eq!(
            tree.find(Role::RadioButton, name).unwrap().toggled,
            Some(gpui::Toggled::True),
            "{name}"
        );
    }
    keypress(cx, "shift-pageup");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Accent & details");
    assert!(cx.read(|cx| view.read(cx).pages.appearance.state.has_unsaved_edits()));
    assert_eq!(store.display_appearance().unwrap(), saved);
}

#[gpui::test]
fn keyboard_shortcuts_reveal_their_targets_after_scrolling_with_the_pointer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    keypress(cx, "ctrl-i");
    wheel(cx, -40.);
    visible(cx, Role::Switch, "Reduced motion preference");
    keypress(cx, "tab");
    focused(cx, Role::Button, "History");
    wheel(cx, -40.);
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Accent & details");
    wheel(cx, 40.);
    keypress(cx, "ctrl-f");
    focused(cx, Role::TextInput, "Search themes");
}

#[test]
fn the_accent_lock_and_its_focus_ring_clear_the_scrollbar() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (_, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "right");
    focus_accent_lock(cx);
    for state in [gpui::Toggled::False, gpui::Toggled::True] {
        for width in [209., 213., 232., 284.] {
            resize(cx, width, 133.);
            focused(cx, Role::Switch, "Lock across themes");
            let tree = assert_window_tree(cx);
            let lock = tree.find(Role::Switch, "Lock across themes").unwrap();
            assert_eq!(lock.toggled, Some(state));
            let b = lock.bounds.unwrap();
            let scale = cx.update(|w, _| f64::from(w.scale_factor()));
            assert!(b.x1 + 4. * scale <= f64::from(width - 16.) * scale, "{width} {b:?}");
        }
        keypress(cx, "space");
    }
}

#[test]
fn read_a_long_restore_question_without_losing_the_actions() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    let name = "Green islands in a quiet sea under the winter sun with the last of the morning mist above the harbour";
    let theme = store
        .save_custom_theme(
            name,
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            &[],
        )
        .unwrap();
    crowbar_actions::appearance::apply_theme(&paths, &theme.id, None).unwrap();
    crowbar_actions::appearance::reset(&paths).unwrap();
    let before = store.display_appearance().unwrap();
    let (_, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-h");
    let question = format!("Restore {name} with its saved artwork?");
    let bounds = |cx: &mut VisualTestContext| {
        let tree = assert_window_tree(cx);
        let title = cx.debug_bounds("History question").unwrap();
        let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
        let confirm = tree.find(Role::Button, "Confirm restore").unwrap().bounds.unwrap();
        (title, cancel, confirm)
    };
    for (width, height) in [(213., 133.), (316., 94.)] {
        resize(cx, width, height);
        keypress(cx, "enter");
        focused(cx, Role::Button, "Cancel");
        visible(cx, Role::Button, "Confirm restore");
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let (first, cancel, confirm) = bounds(cx);
        let actions = px((cancel.y0 / scale) as f32);
        assert!(
            first.top() >= px(crate::layout::Layout::PAGE_BAR) && first.top() < actions,
            "{first:?} at {width}×{height}"
        );
        let mut last = first;
        for _ in 0..16 {
            keypress(cx, "shift-pagedown");
            let (next, next_cancel, next_confirm) = bounds(cx);
            assert_eq!((next_cancel, next_confirm), (cancel, confirm));
            assert!(
                next.top() < last.top() && last.top() - next.top() < actions - first.top(),
                "{last:?} to {next:?}, Cancel at {cancel:?}"
            );
            last = next;
            if last.bottom() <= actions {
                break;
            }
        }
        assert!(last.bottom() <= actions);
        focused(cx, Role::Button, "Cancel");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Confirm restore");
        for _ in 0..16 {
            keypress(cx, "shift-pageup");
        }
        assert_eq!(bounds(cx), (first, cancel, confirm));
        focused(cx, Role::Button, "Confirm restore");
        wheel(cx, -20.);
        let (bottom, next_cancel, next_confirm) = bounds(cx);
        assert!(bottom.top() < first.top() && bottom.bottom() <= actions);
        assert_eq!((next_cancel, next_confirm), (cancel, confirm));
        keypress(cx, "home");
        assert_eq!(bounds(cx), (first, cancel, confirm));
        keypress(cx, "end");
        assert_eq!(bounds(cx), (bottom, cancel, confirm));
        keypress(cx, "escape");
        assert!(assert_window_tree(cx).find(Role::Status, &question).is_none());
        assert_eq!(store.display_appearance().unwrap(), before);
    }
    for (confirm, pointer) in [(true, false), (false, true), (true, true), (false, false)] {
        resize(cx, 213., 133.);
        keypress(cx, "enter");
        let action = if confirm {
            keypress(cx, "tab");
            "Confirm restore"
        } else {
            "Cancel"
        };
        if pointer {
            wheel(cx, -20.);
        } else {
            keypress(cx, "shift-pagedown");
        }
        focused(cx, Role::Button, action);
        resize(cx, 704., 460.);
        focused(cx, Role::Button, action);
        visible(cx, Role::Status, &question);
        keypress(cx, "escape");
        assert_eq!(store.display_appearance().unwrap(), before);
    }
}

#[gpui::test]
fn paging_an_inspector_that_fits_keeps_the_focused_switch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 1440.);
    focus_accent_lock(cx);
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.appearance.scroll.max_offset().y),
        px(0.)
    );
    for key in ["shift-pagedown", "shift-pageup"] {
        keypress(cx, key);
        focused(cx, Role::Switch, "Lock across themes");
    }
}

#[gpui::test]
fn a_short_sidebar_keeps_the_next_inspector_action_in_view_after_paging(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 704., 460.);
    keypress(cx, "right");
    focus_accent_lock(cx);
    keypress(cx, "shift-pagedown");
    assert_eq!(focused_control(cx), (Role::Group, "Theme details".into()));
    keypress(cx, "tab");
    focused(cx, Role::Button, "Reset theme");
    keypress(cx, "shift-tab");
    focused(cx, Role::Switch, "Lock across themes");
}

#[gpui::test]
fn a_short_sidebar_reveals_the_history_question_and_its_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 704., 460.);
    keypress(cx, "ctrl-h");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Cancel");
    visible(cx, Role::Status, "Restore Harbor with its saved artwork?");
    visible(cx, Role::Button, "Confirm restore");
    keypress(cx, "escape");
    visible(cx, Role::Status, "Selected · Revision 2 · Harbor");
}

#[gpui::test]
fn empty_search_reveals_the_selection_after_paging_away(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    super::add_harbor(&paths);
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height) in [(213., 133.), (704., 460.)] {
        resize(cx, width, height);
        keypress(cx, "home");
        let first = "Theme: Nullkeel Dark";
        focused(cx, Role::RadioButton, first);
        keypress(cx, "pagedown");
        assert!(assert_window_tree(cx).find(Role::RadioButton, first).is_none());
        keypress(cx, "ctrl-f");
        focused(cx, Role::TextInput, "Search themes");
        visible(cx, Role::RadioButton, first);
        keypress(cx, "enter");
        focused(cx, Role::RadioButton, first);
    }
}

#[gpui::test]
fn reviewing_with_the_pointer_in_a_short_sidebar_keeps_the_question_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 704., 460.);
    keypress(cx, "ctrl-h");
    for _ in 0..3 {
        keypress(cx, "shift-pagedown");
    }
    visible(cx, Role::Button, "Review restore…");
    click_control(cx, Role::Button, "Review restore…");
    focused(cx, Role::Button, "Cancel");
    visible(cx, Role::Status, "Restore Harbor with its saved artwork?");
    click_control(cx, Role::Button, "Cancel");
    visible(cx, Role::Status, "Selected · Revision 2 · Harbor");
    assert_eq!(store.display_appearance().unwrap(), saved);
}

#[gpui::test]
fn scrolling_a_confirmation_out_of_view_prevents_a_hidden_restore(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = super::history::setup(&dir);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 704., 460.);
    keypress(cx, "ctrl-h");
    for partial in [false, true] {
        keypress(cx, "enter");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Confirm restore");
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let delta = if partial {
            let tree = assert_window_tree(cx);
            let action = tree.find(Role::Button, "Confirm restore").unwrap().bounds.unwrap();
            let bottom = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds().bottom());
            ScrollDelta::Pixels(point(px(0.), bottom - px((action.y0 / scale) as f32) - px(5.)))
        } else {
            ScrollDelta::Lines(point(0., 24.))
        };
        cx.simulate_event(ScrollEvent {
            position: point(px(400.), px(185.)),
            delta,
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        let bounds = tree.find(Role::Button, "Confirm restore").unwrap().bounds;
        assert_eq!(bounds.is_some(), partial);
        assert!(bounds.is_none_or(|b| b.height() <= 8. * scale), "{bounds:?}");
        keypress(cx, "enter");
        assert!(store.display_appearance().unwrap() == before);
        keypress(cx, "tab");
        focused(cx, Role::Button, "Cancel");
        keypress(cx, "escape");
        assert!(store.display_appearance().unwrap() == before);
    }
}
