// SPDX-License-Identifier: MIT

use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::{
    Settings,
    pages::{PageId, windows::DesktopSource},
};
use crowbar_actions::{
    ActionError, apps,
    fulcrum::SocketFulcrumBridge,
    windows::{
        Answer, CloseOutcome, PlacementState, WindowGeometry, WindowInfo, WindowList, WindowOp, WindowsPort,
        placement::{self, PlacementSetArgs, WindowsPaths},
    },
};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(super) struct Desktop {
    windows: Vec<WindowInfo>,
    guide_maximized: AtomicBool,
    no_shell_bands: AtomicBool,
}

fn window(app_id: &str, state: PlacementState) -> WindowInfo {
    WindowInfo {
        id: "0x2a".into(),
        app_id: app_id.into(),
        title: "Field notes".into(),
        workspace: 3,
        display: Some("Display".into()),
        focused: false,
        minimized: state == PlacementState::Minimized,
        geometry: Some(WindowGeometry {
            state,
            x: 200,
            y: 80,
            width: 600,
            height: 600,
            usable_width: 1000,
            usable_height: 800,
            x_bp: 2000,
            y_bp: 1000,
            width_bp: 6000,
            height_bp: 7500,
        }),
    }
}

impl WindowsPort for Desktop {
    fn list(&self) -> Result<Answer<WindowList>, ActionError> {
        Ok(Answer::Done(WindowList {
            workspace: 1,
            windows: self.windows.clone(),
        }))
    }
    fn perform(&self, _: &WindowOp) -> Result<Answer<()>, ActionError> {
        unreachable!()
    }
    fn close(&self, _: &str) -> Result<Answer<CloseOutcome>, ActionError> {
        unreachable!()
    }
}

impl DesktopSource for Desktop {
    fn installed(&self) -> Vec<apps::DesktopEntry> {
        [
            ("org.example.Writer", "Writer", "LegacyWriter"),
            (
                "com.crowbaros.LeverSettings",
                "Lever Settings",
                "com.crowbaros.LeverSettings",
            ),
        ]
        .into_iter()
        .map(|(id, name, class)| {
            let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=app\nStartupWMClass={class}\n");
            apps::parse_desktop_entry(format!("{id}.desktop"), id.into(), &text, "en").unwrap()
        })
        .collect()
    }
    fn own(&self, app_id: &str) -> Result<Option<WindowInfo>, String> {
        let state = if placement::is_guide(app_id) && self.guide_maximized.load(Ordering::Relaxed) {
            PlacementState::Maximized
        } else {
            PlacementState::Floating
        };
        let mut info = window(app_id, state);
        if self.no_shell_bands.load(Ordering::Relaxed) {
            info.geometry.as_mut().unwrap().usable_height = 900;
        }
        Ok(Some(info))
    }
}

#[gpui::test]
fn windows_has_a_keyboard_path_to_capture_toggle_and_reset_on_a_compact_display(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    backends.windows = Arc::new(Desktop {
        windows: vec![
            window("org.example.Writer", PlacementState::Snapped),
            window(placement::GUIDE_ID, PlacementState::Floating),
            window("hidden", PlacementState::Minimized),
            window("full", PlacementState::Fullscreen),
            window("max", PlacementState::Maximized),
        ],
        ..Default::default()
    });
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 423., 214.);
    let guide = "Set with guide window…";
    let pick = "Use an open window…";
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, guide).is_some());
    assert!(tree.find(Role::Button, pick).is_some());
    keypress(cx, "tab");
    focused(cx, Role::Button, guide);
    visible(cx, Role::Button, guide);
    keypress(cx, "right");
    focused(cx, Role::Button, pick);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Add app override…");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, pick);
    keypress(cx, "enter");
    let window = "Field notes · Writer · Workspace 3";
    focused(cx, Role::Button, window);
    let picker = assert_window_tree(cx);
    assert_eq!(
        picker
            .controls
            .iter()
            .filter(|c| c.name.contains("Workspace 3"))
            .count(),
        1
    );
    keypress(cx, "space");
    focused(cx, Role::Button, pick);
    let settings = placement::load_saved(&storage).unwrap().unwrap();
    assert_eq!(settings.global.unwrap().width_bp, 6000);
    keypress(cx, "down");
    focused(cx, Role::Switch, "Apply default size");
    visible(cx, Role::Switch, "Apply default size");
    keypress(cx, "space");
    assert!(
        !placement::load_saved(&storage)
            .unwrap()
            .unwrap()
            .global
            .unwrap()
            .apply_size
    );
    keypress(cx, "right");
    focused(cx, Role::Button, "Reset to default");
    keypress(cx, "enter");
    assert!(placement::load_saved(&storage).unwrap().unwrap().global.is_none());
    focused(cx, Role::Button, guide);
    keypress(cx, "ctrl-l");
    keypress(cx, "escape");
    keypress(cx, "f5");
    visible(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn a_display_change_refreshes_the_usable_area_even_at_the_same_resolution(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let desktop = Arc::new(Desktop::default());
    backends.windows = desktop.clone();
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    let rect = placement::captured(&window("org.example.Writer", PlacementState::Floating)).unwrap();
    placement::set_with(
        &storage,
        &PlacementSetArgs::custom(None, rect),
        &SocketFulcrumBridge::disabled(),
    )
    .unwrap();
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    visible(cx, Role::Label, "Left 200 · Top 80 · 600 × 600 px");
    desktop.no_shell_bands.store(true, Ordering::Relaxed);
    let id = cx.update(|window, cx| window.display(cx).unwrap().id());
    cx.simulate_display_refresh_interval_change(id, Some(std::time::Duration::from_millis(8)));
    cx.run_until_parked();
    visible(cx, Role::Label, "Left 200 · Top 90 · 600 × 675 px");
}

#[gpui::test]
fn installed_apps_use_the_observed_wayland_id_once_with_its_exact_spelling(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    for id in ["org.example.Writer", "LegacyWriter", "legacywriter"] {
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut backends) = fake_backends(&dir);
        let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
        backends.windows = Arc::new(Desktop {
            windows: vec![window(id, PlacementState::Floating)],
            ..Default::default()
        });
        let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
        resize(cx, 980., 720.);
        click_control(cx, Role::Button, "Add app override…");
        focused(cx, Role::Button, "Lever · com.crowbaros.Agent");
        keypress(cx, "down");
        focused(cx, Role::Button, &format!("Writer · {id}"));
        keypress(cx, "down");
        focused(cx, Role::Button, "Cancel");
        keypress(cx, "up");
        keypress(cx, "enter");
        keypress(cx, "right");
        keypress(cx, "enter");
        focused(cx, Role::Button, "Field notes · Writer · Workspace 3");
        keypress(cx, "enter");
        let saved = placement::load_saved(&storage).unwrap().unwrap();
        assert_eq!(saved.apps.keys().collect::<Vec<_>>(), [id]);
    }
}

#[gpui::test]
fn a_saved_wayland_alias_keeps_its_installed_name_without_an_open_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    for app in ["legacywriter", "com.crowbaros.Agent"] {
        placement::set_with(
            &storage,
            &PlacementSetArgs {
                app_id: Some(app.into()),
                mode: Some("app_default".into()),
                ..Default::default()
            },
            &SocketFulcrumBridge::disabled(),
        )
        .unwrap();
    }
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Remove override for Writer")
            .is_some()
    );
    click_control(cx, Role::Button, "Add app override…");
    visible(cx, Role::Status, "No more apps to add. Open an app, then refresh.");
}

#[gpui::test]
fn add_opt_out_and_remove_an_app_without_changing_the_global_default(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    let rect = placement::captured(&window("org.example.Writer", PlacementState::Floating)).unwrap();
    placement::set_with(
        &storage,
        &PlacementSetArgs::custom(None, rect),
        &SocketFulcrumBridge::disabled(),
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let add = "Add app override…";
    click_control(cx, Role::Button, add);
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Lever Settings · com.crowbaros.LeverSettings")
            .is_none()
    );
    keypress(cx, "down");
    focused(cx, Role::Button, "Writer · org.example.Writer");
    keypress(cx, "escape");
    focused(cx, Role::Button, add);
    keypress(cx, "enter");
    keypress(cx, "down");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Set with guide window… for Writer");
    keypress(cx, "end");
    keypress(cx, "up");
    focused(cx, Role::Switch, "Let app choose its own size & place for Writer");
    keypress(cx, "space");
    let settings = placement::load_saved(&storage).unwrap().unwrap();
    assert_eq!(settings.apps["org.example.Writer"], placement::AppRule::AppDefault {});
    assert_eq!(settings.global, Some(rect));
    keypress(cx, "space");
    focused(cx, Role::Button, "Set with guide window… for Writer");
    assert!(placement::load_saved(&storage).unwrap().unwrap().apps.is_empty());
    keypress(cx, "end");
    keypress(cx, "up");
    keypress(cx, "space");
    keypress(cx, "end");
    focused(cx, Role::Button, "Remove override for Writer");
    keypress(cx, "enter");
    focused(cx, Role::Button, add);
    assert!(placement::load_saved(&storage).unwrap().unwrap().apps.is_empty());
}

#[gpui::test]
fn a_guide_resumes_measuring_after_a_refused_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    let desktop = Arc::new(Desktop::default());
    desktop.guide_maximized.store(true, Ordering::Relaxed);
    backends.windows = desktop.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let parent = cx.windows()[0];
    click_control(cx, Role::Button, "Set with guide window…");
    let handle = cx.windows().into_iter().find(|w| *w != parent).unwrap();
    let mut guide = VisualTestContext::from_window(handle, cx);
    resize(&mut guide, 760., 580.);
    keypress(&mut guide, "enter");
    visible(
        &mut guide,
        Role::Status,
        "Float or snap the window first, then save its placement.",
    );
    assert!(placement::load_saved(&storage).unwrap().is_none());
    desktop.guide_maximized.store(false, Ordering::Relaxed);
    guide.executor().advance_clock(std::time::Duration::from_millis(500));
    guide.run_until_parked();
    visible(
        &mut guide,
        Role::Status,
        "Left 20% · Top 10% · 60% × 75%\nLeft 200 · Top 80 · 600 × 600 px",
    );
    guide.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(placement::load_saved(&storage).unwrap().unwrap().global.is_some());
}

#[gpui::test]
fn saving_closes_only_the_guide_when_settings_redraws_during_the_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let parent = cx.windows()[0];
    let open = "Set with guide window…";
    click_control(cx, Role::Button, open);
    let guide = cx.windows().into_iter().find(|w| *w != parent).unwrap();
    cx.dispatch_keystroke(guide, gpui::Keystroke::parse("enter").unwrap());
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.run_until_parked();
    assert_eq!(cx.windows(), vec![parent]);
    assert!(placement::load_saved(&storage).unwrap().unwrap().global.is_some());
    focused(cx, Role::Button, open);
}

#[gpui::test]
fn leaving_windows_or_closing_settings_cancels_an_idle_guide(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let parent = cx.windows()[0];
    for close in [false, true] {
        click_control(cx, Role::Button, "Set with guide window…");
        assert_eq!(cx.windows().len(), 2);
        if close {
            assert!(cx.update(|w, cx| view.update(cx, |settings, cx| settings.request_window_close(w, cx))));
        } else {
            click_control(cx, Role::Tab, "Input");
            assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Input);
            assert!(!cx.read(|cx| view.read(cx).pages.any_save_busy()));
            click_control(cx, Role::Tab, "Windows");
        }
        cx.run_until_parked();
        assert_eq!(cx.windows(), vec![parent]);
        assert!(placement::load_saved(&storage).unwrap().is_none());
    }
}

#[gpui::test]
fn guide_reports_its_frame_and_returns_focus_after_cancel_or_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let parent = cx.windows()[0];
    let open = "Set with guide window…";
    for (key, width, height) in [("escape", 760., 580.), ("enter", 248., 140.)] {
        click_control(cx, Role::Button, open);
        let handle = cx.windows().into_iter().find(|w| *w != parent).expect("guide");
        let mut guide = VisualTestContext::from_window(handle, cx);
        resize(&mut guide, width, height);
        visible(&mut guide, Role::Heading, "Set default window placement");
        visible(
            &mut guide,
            Role::Status,
            "Left 20% · Top 10% · 60% × 75%\nLeft 200 · Top 80 · 600 × 600 px",
        );
        focused(&mut guide, Role::Button, "Save as default");
        keypress(&mut guide, "end");
        focused(&mut guide, Role::Button, "Cancel");
        keypress(&mut guide, "home");
        guide.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_eq!(cx.windows(), vec![parent]);
        focused(cx, Role::Button, open);
        assert_eq!(placement::load_saved(&storage).unwrap().is_some(), key == "enter");
    }
    let saved = placement::load_saved(&storage).unwrap().unwrap();
    assert_eq!(
        saved.global.unwrap(),
        placement::captured(&window(placement::GUIDE_ID, PlacementState::Floating)).unwrap()
    );
    visible(cx, Role::Label, "Left 200 · Top 80 · 600 × 600 px");
    click_control(cx, Role::Switch, "Apply default size");
    click_control(cx, Role::Button, open);
    let handle = cx.windows().into_iter().find(|w| *w != parent).unwrap();
    let mut guide = VisualTestContext::from_window(handle, cx);
    guide.simulate_keystrokes("enter");
    cx.run_until_parked();
    let updated = placement::load_saved(&storage).unwrap().unwrap();
    assert!(!updated.global.unwrap().apply_size);
    visible(cx, Role::Label, "Position only · Left 20% · Top 10%");
    visible(cx, Role::Label, "Left 200 · Top 80 px");
    focused(cx, Role::Button, open);
}

#[gpui::test]
fn empty_window_picker_explains_eligibility_and_escape_returns_to_the_picker_button(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let pick = "Use an open window…";
    click_control(cx, Role::Button, pick);
    visible(
        cx,
        Role::Status,
        "No matching windows. Float or snap a window first, then refresh.",
    );
    focused(cx, Role::Button, "Cancel");
    keypress(cx, "escape");
    focused(cx, Role::Button, pick);
}

#[gpui::test]
fn a_compact_guide_edits_only_the_named_override_and_the_row_stays_reachable(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 423., 214.);
    let parent = cx.windows()[0];
    keypress(cx, "tab");
    keypress(cx, "end");
    keypress(cx, "enter");
    keypress(cx, "down");
    keypress(cx, "enter");
    let open = "Set with guide window… for Writer";
    focused(cx, Role::Button, open);
    keypress(cx, "enter");
    let handle = cx.windows().into_iter().find(|w| *w != parent).unwrap();
    let mut guide = VisualTestContext::from_window(handle, cx);
    resize(&mut guide, 252., 140.);
    visible(&mut guide, Role::Heading, "Set opening default for Writer");
    focused(&mut guide, Role::Button, "Save as default");
    guide.simulate_keystrokes("enter");
    cx.run_until_parked();
    focused(cx, Role::Button, open);
    let saved = placement::load_saved(&storage).unwrap().unwrap();
    assert!(saved.global.is_none());
    assert_eq!(saved.placement(Some("org.example.Writer")).unwrap().width_bp, 6000);
    keypress(cx, "end");
    keypress(cx, "up");
    keypress(cx, "space");
    keypress(cx, "space");
    assert_eq!(placement::load_saved(&storage).unwrap().unwrap(), saved);
    for (width, height) in [(423., 214.), (316., 152.), (213., 133.)] {
        resize(cx, width, height);
        keypress(cx, "end");
        focused(cx, Role::Button, "Remove override for Writer");
        keypress(cx, "up");
        focused(cx, Role::Switch, "Let app choose its own size & place for Writer");
        visible(cx, Role::Status, "Writer");
        keypress(cx, "up");
        focused(cx, Role::Switch, "Apply default size for Writer");
        keypress(cx, "up");
        focused(cx, Role::Button, "Use an open window… for Writer");
        keypress(cx, "up");
        focused(cx, Role::Button, open);
    }
}

#[gpui::test]
fn lever_takes_an_override_from_the_guide_without_being_installed_or_listed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let storage = WindowsPaths::in_dir(paths.config_dir().to_owned());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Windows, w, cx));
    resize(cx, 980., 720.);
    let parent = cx.windows()[0];
    click_control(cx, Role::Button, "Add app override…");
    click_control(cx, Role::Button, "Lever · com.crowbaros.Agent");
    let guide = "Set with guide window… for Lever";
    focused(cx, Role::Button, guide);
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Use an open window… for Lever")
            .is_none()
    );
    keypress(cx, "enter");
    let handle = cx.windows().into_iter().find(|w| *w != parent).unwrap();
    let mut placed = VisualTestContext::from_window(handle, cx);
    visible(&mut placed, Role::Heading, "Set opening default for Lever");
    placed.simulate_keystrokes("enter");
    cx.run_until_parked();
    let saved = placement::load_saved(&storage).unwrap().unwrap();
    assert_eq!(saved.apps.keys().collect::<Vec<_>>(), ["com.crowbaros.Agent"]);
    assert!(saved.global.is_none());
    focused(cx, Role::Button, guide);
    keypress(cx, "right");
    focused(cx, Role::Switch, "Apply default size for Lever");
}
