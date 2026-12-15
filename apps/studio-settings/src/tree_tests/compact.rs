use super::tests::{click_control, fake_backends, keypress};
use crate::{Settings, pages::PageId};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
}

fn visible(cx: &mut VisualTestContext, role: Role, name: &str) {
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

fn focused(cx: &mut VisualTestContext, role: Role, name: &str) {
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
        assert!(assert_window_tree(cx).find(Role::Tab, "Displays").is_none());
        click_control(cx, Role::Button, "Settings pages: Appearance");
        focused(cx, Role::Tab, "Appearance");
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
    for (width, height) in [(213., 133.), (316., 94.), (636., 294.)] {
        resize(cx, width, height);
        visible(cx, Role::Button, "Undo");
        visible(cx, Role::Button, "Save changes");
        visible(cx, Role::Status, "Settings preview");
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
