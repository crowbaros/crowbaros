// SPDX-License-Identifier: MIT

mod compact;
mod filters;
mod launcher;

use super::{LauncherClient, ThemeSwitcher, ThemeView, toggle};
use crate::{model::Model, tests::test_model, theme_catalog};
use crowbar_actions::appearance::{self, catalog_fingerprint};
use crowbar_ipc::line::{read_request_line, write_json_line};
use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
use crowbar_theme::builtin::{nord, nullkeel_dark, nullkeel_light};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reply {
    Ready,
    Warning,
    Refuse,
    Conflict,
    RefuseSecond,
    RefuseKeep,
    RefuseLaunch,
    Withhold,
    WithholdSecond,
    Unavailable,
}

struct Switcher {
    model: Entity<Model>,
    window: VisualTestContext,
    requests: Arc<Mutex<Vec<Value>>>,
    owners: Arc<Mutex<Vec<UnixStream>>>,
    worker: Option<std::thread::JoinHandle<()>>,
    home: tempfile::TempDir,
}

impl Switcher {
    fn open(pinned: bool, cx: &mut TestAppContext) -> Self {
        Self::fixture(pinned, Reply::Ready, cx)
    }

    fn fixture(pinned: bool, scenario: Reply, cx: &mut TestAppContext) -> Self {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("switcher.sock");
        let service = UnixListener::bind(&path).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let owners = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        let connected = owners.clone();
        let designs = vec![nullkeel_dark(), nullkeel_light(), nord()];
        let choices = designs
            .iter()
            .enumerate()
            .map(|(index, theme)| {
                json!({
                    "id":theme.id, "design":catalog_fingerprint(theme).unwrap(), "background":theme.backgrounds.first(),
                    "favorite":index == 2, "recent_rank":([2,1,3][index])
                })
            })
            .collect::<Vec<_>>();
        let paths = appearance::AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
        let mut saved = appearance::get(&paths).unwrap();
        saved.revision = 4;
        let worker = std::thread::spawn(move || {
            let mut sequence = 0u64;
            let mut revision = 3;
            let report = appearance::AppReport {
                revision: 4,
                foot: if scenario == Reply::Warning {
                    appearance::AppStatus::WriteFailed
                } else {
                    appearance::AppStatus::Unchanged
                },
                ..Default::default()
            };
            for stream in service.incoming() {
                let mut stream = stream.unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                let Ok(bytes) = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES) else {
                    continue;
                };
                let request: Value = serde_json::from_slice(&bytes).unwrap();
                if request["op"] == "stop" {
                    break;
                }
                received.lock().unwrap().push(request.clone());
                let command = &request["command"];
                let reply = match request["op"].as_str().unwrap() {
                    "browse_themes" if scenario == Reply::Unavailable => json!({"ok":false,"error":"No catalog"}),
                    "theme_trial" if scenario == Reply::Conflict => {
                        json!({"ok":false,"error":crowbar_actions::ActionError::conflict("Preview refused")})
                    }
                    "theme_trial"
                        if scenario == Reply::Refuse
                            || scenario == Reply::RefuseKeep && command["action"] == "apply"
                            || scenario == Reply::RefuseSecond && sequence == 1 && command["action"] == "browse" =>
                    {
                        json!({"ok":false,"error":"Preview refused"})
                    }
                    "browse_themes" => json!({"ok":true,"revision":revision,"choices":choices}),
                    "theme_thumbnail" => json!({
                        "ok":true,"design":request["design"],"background":request["background"],
                        "width":1,"height":1,"rgba":"AQID/w==","digest":([17u8;32].to_vec())
                    }),
                    "favorite_theme" => {
                        json!({"ok":true,"id":request["id"],"favorite":request["favorite"]})
                    }
                    "follow_theme_wallpaper" => {
                        revision = 4;
                        json!({"ok":true,"theme_id":"nullkeel-dark","revision":revision,"notice":report.warning()})
                    }
                    "theme_trial" if command["action"] == "browse" => {
                        sequence += 1;
                        connected.lock().unwrap().push(stream.try_clone().unwrap());
                        if matches!((scenario, sequence), (Reply::Withhold, 1) | (Reply::WithholdSecond, 2)) {
                            continue;
                        }
                        let background = command["background"].as_str().or_else(|| {
                            choices
                                .iter()
                                .find(|c| c["id"] == command["id"])?
                                .get("background")?
                                .as_str()
                        });
                        json!({"ok":true, "trial_id":format!("{sequence:032x}"), "sequence":sequence,
                            "theme_id":command["id"], "base_revision":3,"background":background,
                            "keeps_photo":pinned,"expires_in_seconds":120})
                    }
                    "theme_trial" if command["action"] == "apply" => {
                        revision = 4;
                        saved.theme_id = command["id"].as_str().unwrap().into();
                        saved.selected_background = command["background"].as_str().map(String::from);
                        json!({"ok":true,"appearance":saved,"applications":report})
                    }
                    "launch" if scenario == Reply::RefuseLaunch => json!({"ok":false,"error":"Launch refused"}),
                    "launch" => json!({"ok":true}),
                    _ => json!({"ok":false,"error":"Unexpected operation"}),
                };
                let _ = write_json_line(&mut stream, &reply);
            }
        });
        let model = test_model(LauncherClient::with_socket(path), cx);
        model.update(cx, |m, _| m.snapshot.connected = true);
        let mut current = theme_catalog::fallback(false, None);
        current.saved.revision = 3;
        current.saved.catalog.active_in_catalog = true;
        current.saved.catalog.themes = designs;
        current.saved.catalog.active.background = Some("signal-feather.png".into());
        if pinned {
            current.saved.catalog.active.wallpaper.keep = true;
            current.saved.wallpaper = Some(crowbar_theme::wallpaper::Info {
                revision: "ab".repeat(16),
                width: 1,
                height: 1,
                origin: crowbar_theme::wallpaper::Origin::Personal,
                reduced_from: None,
            });
        }
        cx.update(|cx| {
            crate::install_appearance(&model, theme_catalog::Recovery::default(), cx);
            crate::ui::bind_keys(cx);
            crowbar_ui::bind_text_input_keys(cx);
            crate::apply_appearance(&model, current, cx);
            toggle(model.clone(), cx);
        });
        cx.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        let window = VisualTestContext::from_window(*handle, cx);
        Self {
            model,
            window,
            requests,
            owners,
            worker: Some(worker),
            home,
        }
    }

    fn keys(&mut self, keys: &str) {
        self.window.simulate_keystrokes(keys);
        self.window.run_until_parked();
        self.window.executor().advance_clock(Duration::from_millis(100));
        self.window.run_until_parked();
    }

    fn click_button(&mut self, title: &str) {
        self.click(gpui::Role::Button, title);
    }

    fn click_radio(&mut self, title: &str) {
        self.click(gpui::Role::RadioButton, title);
    }

    fn click(&mut self, role: gpui::Role, title: &str) {
        let report = crowbar_ui::assert_window_tree(&mut self.window);
        let scale = self.window.update(|w, _| w.scale_factor());
        let at = report.find(role, title).unwrap().center_logical(scale).unwrap();
        self.window.simulate_click(at, gpui::Modifiers::none());
        self.window.run_until_parked();
    }

    fn prepare_preview(
        &mut self,
    ) -> impl FnOnce() -> anyhow::Result<appearance::ConnectedTrial> + Send + 'static + use<> {
        self.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            view.read(cx).prepare_preview(cx).unwrap()
        })
    }

    fn calls(&self, op: &str) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["op"] == op)
            .cloned()
            .collect()
    }

    fn assert_customized(&self, id: &str) {
        assert_eq!(
            self.calls("launch"),
            [json!({
                "op":"launch", "desktop":crowbar_protocol::launcher::THEME_STUDIO_DESKTOP,
                "args":[crowbar_protocol::launcher::theme_link(id)]
            })]
        );
    }

    fn trials(&self) -> Vec<Value> {
        self.calls("theme_trial")
            .into_iter()
            .map(|r| r["command"].clone())
            .collect()
    }

    fn observe(&mut self, sequence: u64) {
        let command = self.trials().last().unwrap().clone();
        self.window.update(|_, cx| {
            self.model.update(cx, |m, _| {
                m.trial_sequence = Some(sequence);
                let catalog = m.themes.as_mut().unwrap();
                let theme = catalog.themes.iter().find(|t| t.id == command["id"]).unwrap();
                catalog.active = crowbar_theme::ActiveTheme::from_theme(theme, command["background"].as_str());
            });
            cx.refresh_windows();
        });
        self.window.run_until_parked();
    }

    fn published(&mut self, revision: u64) {
        self.window.update(|_, cx| {
            self.model.update(cx, |model, _| {
                model.trial_sequence = None;
                model.appearance_revision = revision;
                model.wallpaper_info = None;
            });
            cx.refresh_windows();
        });
        self.window.run_until_parked();
    }

    fn wait_for_owners(&self, count: usize) {
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while self.owners.lock().unwrap().len() < count {
            assert!(std::time::Instant::now() < until, "fewer than {count} connections");
            std::thread::yield_now();
        }
    }

    fn assert_disconnected(&self) {
        let mut owners = self.owners.lock().unwrap();
        assert!(!owners.is_empty());
        for owner in &mut *owners {
            assert_eq!(owner.read(&mut [0]).unwrap(), 0);
        }
    }
}

fn cards(report: &crowbar_ui::TreeReport) -> Vec<&crowbar_ui::TreeControl> {
    let named = |c: &&crowbar_ui::TreeControl| c.name.starts_with("Theme: ") || c.name.starts_with("Wallpaper: ");
    report
        .controls
        .iter()
        .filter(|c| c.role == gpui::Role::RadioButton)
        .filter(named)
        .collect()
}

impl Drop for Switcher {
    fn drop(&mut self) {
        let mut socket = UnixStream::connect(self.home.path().join("switcher.sock")).unwrap();
        write_json_line(&mut socket, &json!({"op":"stop"})).unwrap();
        self.worker.take().unwrap().join().unwrap();
    }
}

#[gpui::test]
fn arrows_try_themes_and_pictures_then_enter_keeps_only_the_displayed_choice(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    assert!(ui.trials().is_empty());
    ui.keys("right");
    let first = ui.trials();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["id"], "nullkeel-light");
    assert_eq!(first[0]["action"], "browse");
    assert_eq!(first[0]["review"]["base_revision"], 3);
    assert_eq!(
        first[0]["review"]["design"],
        json!(catalog_fingerprint(&nullkeel_light()).unwrap())
    );
    ui.observe(1);
    ui.keys("down right");
    let moved = ui.trials();
    assert_eq!(moved.len(), 2);
    assert_eq!(moved[1]["background"], "signal-feather.png");
    assert_eq!(moved[1]["review"]["wallpaper_only"], false);
    ui.keys("enter");
    assert_eq!(ui.trials().len(), 2);
    ui.observe(2);
    ui.keys("up enter");
    let kept = ui.trials();
    assert_eq!(kept.len(), 3);
    assert_eq!(
        kept[2],
        json!({"action":"apply","trial_id":format!("{:032x}",2),"id":"nullkeel-light","background":"signal-feather.png"})
    );
    ui.assert_disconnected();
}

#[gpui::test]
fn escape_drops_the_trial_even_when_the_search_has_no_results(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("down right");
    let first = ui.trials();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["review"]["wallpaper_only"], true);
    assert_eq!(first[0]["background"], "nightwatch.png");
    assert_eq!(first[0]["review"]["digest"], json!([17u8; 32].to_vec()));
    ui.observe(1);
    ui.keys("z z z enter");
    assert_eq!(ui.trials(), first);
    ui.keys("escape");
    ui.assert_disconnected();
    assert_eq!(ui.trials(), first);
}

#[gpui::test]
fn control_shortcuts_filter_without_writing_and_customize_ends_the_owned_trial(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    ui.keys("ctrl-2 right");
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["id"], "nord");
    assert!(ui.trials()[0]["background"].is_null());
    ui.observe(1);
    ui.keys("ctrl-d");
    let stars = ui.calls("favorite_theme");
    assert_eq!(stars.len(), 1);
    assert_eq!(stars[0]["id"], "nord");
    assert_eq!(stars[0]["favorite"], false);
    ui.keys("ctrl-3 home");
    assert_eq!(ui.trials().last().unwrap()["id"], "nullkeel-light");
    ui.observe(2);
    ui.keys("ctrl-e");
    ui.assert_customized("nullkeel-light");
    assert!(ui.calls("follow_theme_wallpaper").is_empty());
    assert_eq!(ui.trials().len(), 2);
    ui.assert_disconnected();
}

#[gpui::test]
fn the_existing_create_theme_gesture_still_launches_studio_without_starting_a_trial(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("shift-tab enter");
    assert_eq!(
        ui.calls("launch"),
        [json!({"op":"launch","desktop":crowbar_protocol::launcher::THEME_STUDIO_DESKTOP})]
    );
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn a_filtered_theme_only_offers_enter_to_preview_while_it_has_focus(cx: &mut TestAppContext) {
    use gpui::Role;
    let mut ui = Switcher::open(true, cx);
    ui.keys("ctrl-2");
    let preview = "Press Enter to preview Nord";
    assert!(
        crowbar_ui::assert_window_tree(&mut ui.window)
            .find(Role::Status, preview)
            .is_some()
    );
    ui.keys("down");
    let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(
        tree.focus,
        report.find(Role::Button, "Follow theme wallpaper").unwrap().id
    );
    assert!(report.find(Role::Status, preview).is_none());
    assert!(
        report
            .find(
                Role::Status,
                "Enter unpins this wallpaper and restores the saved theme’s own."
            )
            .is_some()
    );
    ui.keys("up");
    assert!(
        crowbar_ui::assert_window_tree(&mut ui.window)
            .find(Role::Status, preview)
            .is_some()
    );
    ui.keys("tab");
    assert!(
        crowbar_ui::assert_window_tree(&mut ui.window)
            .find(Role::Status, preview)
            .is_none()
    );
    ui.keys("escape");
    assert!(ui.calls("follow_theme_wallpaper").is_empty());
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn following_a_pin_names_the_picture_that_was_shown(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    ui.keys("down enter");
    assert_eq!(
        ui.calls("follow_theme_wallpaper"),
        [json!({
            "op":"follow_theme_wallpaper","id":"nullkeel-dark","appearance_revision":3,"wallpaper_revision":"ab".repeat(16)
        })]
    );
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn a_named_wallpaper_button_only_requests_a_background_change(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("down");
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let focus = view
            .read(cx)
            .controls
            .get(&super::SwitcherControl::Background("nightwatch.png".into()))
            .unwrap()
            .clone();
        w.focus(&focus, cx);
    });
    ui.keys("enter");
    let preview = ui.trials();
    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0]["action"], "browse");
    assert_eq!(preview[0]["id"], "nullkeel-dark");
    assert_eq!(preview[0]["background"], "nightwatch.png");
    assert_eq!(preview[0]["review"]["wallpaper_only"], true);
    assert!(ui.calls("apply_theme").is_empty());
}

#[gpui::test]
fn rapid_moves_only_stage_the_last_tile_and_dismissal_aborts_a_queued_preview(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right right");
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["id"], "nord");
    ui.observe(1);
    ui.window.simulate_keystrokes("left");
    cx.update(|cx| crate::model::close_active_popover(&ui.model, cx));
    ui.window.executor().advance_clock(Duration::from_secs(1));
    ui.window.run_until_parked();
    assert_eq!(ui.trials().len(), 1);
    ui.assert_disconnected();
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn empty_results_preserve_the_live_choice_and_clear_search_brings_it_back(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(1);
    ui.keys("z z z");
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let state = view.read(cx);
        assert!(state.browser.results().is_empty(), "query {:?}", state.browser.query);
        assert!(state.controls.get(&super::SwitcherControl::Clear).is_some());
        assert!(state.displayed(cx).is_some());
    });
    ui.keys("enter ctrl-l");
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let state = view.read(cx);
        assert_eq!(state.browser.index(), Some(1));
        assert!(state.browser.query.is_empty());
        assert!(
            state
                .controls
                .get(&super::SwitcherControl::Theme("nullkeel-light".into()))
                .unwrap()
                .is_focused(w)
        );
    });
    assert_eq!(ui.trials().len(), 1);
    ui.keys("escape");
    ui.assert_disconnected();
}

#[gpui::test]
fn typing_finds_a_theme_and_enter_previews_the_result_before_saving(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("n o r d");
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let state = view.read(cx);
        assert_eq!(state.browser.query, "nord");
        assert_eq!(state.browser.results(), [2]);
    });
    assert!(ui.trials().is_empty());
    ui.keys("enter");
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["id"], "nord");
    ui.observe(1);
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(
        report
            .find(gpui::Role::Status, "Cancel returns to Nullkeel Dark")
            .is_some()
    );
    ui.keys("enter");
    assert_eq!(ui.trials()[1]["action"], "apply");
    assert_eq!(ui.trials().len(), 2);
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn returning_to_the_saved_theme_cancels_without_saving(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(1);
    ui.keys("left");
    ui.assert_disconnected();
    ui.keys("enter");
    assert_eq!(ui.trials().len(), 1);
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn the_bottom_gallery_names_each_strip_and_an_outside_click_relinquishes_the_keyboard(cx: &mut TestAppContext) {
    use gpui::{Role, point, px, size};

    let mut ui = Switcher::open(false, cx);
    for (width, height, visible) in [(800., 640., 3), (640., 560., 2), (1440., 900., 3)] {
        ui.window.simulate_resize(size(px(width), px(height)));
        ui.window.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let panel = report
            .find(Role::Dialog, "Quick Theme Switcher")
            .unwrap()
            .bounds
            .unwrap();
        let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
        assert!((panel.x0 + panel.x1 - f64::from(width) * scale).abs() < 2., "{panel:?}");
        assert!(panel.y0 > 0. && panel.y1 <= f64::from(height) * scale, "{panel:?}");
        assert!(report.find(Role::RadioGroup, "Themes").is_some());
        assert!(report.find(Role::Tab, "Wallpapers").is_some());
        let mut count = 0;
        for item in cards(&report) {
            let bounds = item.bounds.unwrap();
            assert!(bounds.x0 >= panel.x0 && bounds.x1 <= panel.x1, "{item:?} in {panel:?}");
            assert!(bounds.y0 >= panel.y0 && bounds.y1 <= panel.y1, "{item:?} in {panel:?}");
            assert!(!item.hidden);
            if item.name.contains("Nullkeel Dark") {
                assert_eq!(tree.focus, item.id);
            }
            count += 1;
        }
        assert_eq!(count, visible);
        ui.keys("down");
        let wallpapers = crowbar_ui::assert_window_tree(&mut ui.window);
        assert!(wallpapers.find(Role::RadioGroup, "Wallpapers").is_some());
        let pictures = cards(&wallpapers);
        assert_eq!(pictures.len(), visible);
        for item in pictures {
            let bounds = item.bounds.unwrap();
            assert!(bounds.x0 >= panel.x0 && bounds.x1 <= panel.x1, "{item:?} in {panel:?}");
            assert!(bounds.y0 >= panel.y0 && bounds.y1 <= panel.y1, "{item:?} in {panel:?}");
            assert!(!item.hidden);
        }
        ui.keys("up");
        assert!(report.find(Role::Button, "Keep").is_none());
    }
    ui.keys("right");
    ui.observe(1);
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(!report.find(Role::Button, "Keep").unwrap().disabled);
    ui.window
        .simulate_mouse_down(point(px(5.), px(5.)), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.window.run_until_parked();
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    ui.assert_disconnected();
    assert_eq!(ui.trials().len(), 1);
}

#[gpui::test]
fn theme_cards_name_the_id_the_state_and_a_favorite(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_resize(gpui::size(gpui::px(800.), gpui::px(640.)));
    ui.window.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    for name in [
        "Theme: Nullkeel Dark · nullkeel-dark · Saved",
        "Theme: Nullkeel Light · nullkeel-light",
        "Theme: Nord · nord · Favorite",
    ] {
        assert!(report.find(gpui::Role::RadioButton, name).is_some(), "{name}");
    }
}

#[gpui::test]
fn an_edited_theme_can_be_previewed_and_kept_over_its_applied_colors(cx: &mut TestAppContext) {
    previews_and_keeps_an_edited_theme(|applied| applied.colors.accent = 0x7ec8e3, cx);
}

#[gpui::test]
fn a_theme_that_lost_the_picture_on_screen_can_be_previewed_and_kept(cx: &mut TestAppContext) {
    previews_and_keeps_an_edited_theme(|applied| applied.background = Some("removed.png".into()), cx);
}

fn previews_and_keeps_an_edited_theme(edited_since: fn(&mut crowbar_theme::ActiveTheme), cx: &mut TestAppContext) {
    use gpui::Role;
    let mut ui = Switcher::open(false, cx);
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            edited_since(&mut m.themes.as_mut().unwrap().active);
        });
        toggle(ui.model.clone(), cx);
        toggle(ui.model.clone(), cx);
    });
    cx.run_until_parked();
    let handle = ui.model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
    ui.window = VisualTestContext::from_window(*handle, cx);
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    let card = report
        .find(Role::RadioButton, "Theme: Nullkeel Dark · nullkeel-dark · Edited")
        .unwrap();
    assert_eq!(card.toggled, Some(gpui::Toggled::True));
    let hint = "Edited. Press Enter to preview the changes.";
    assert!(report.find(Role::Status, hint).is_some());
    ui.keys("enter");
    let trials = ui.trials();
    assert_eq!(trials.len(), 1);
    assert_eq!(trials[0]["id"], "nullkeel-dark");
    assert_eq!(trials[0]["review"]["wallpaper_only"], false);
    ui.observe(1);
    ui.keys("enter");
    assert_eq!(ui.trials()[1]["action"], "apply");
}

#[gpui::test]
fn a_search_result_leaves_the_live_preview_ready_to_keep(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(1);
    ui.keys("d a r k");
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(
        report
            .find(gpui::Role::Status, "Press Enter to preview Nullkeel Dark")
            .is_some()
    );
    assert!(report.find(gpui::Role::Button, "Keep").is_some());
    assert_eq!(ui.trials().len(), 1);
}

#[gpui::test]
fn a_preview_under_a_pinned_picture_loads_no_theme_art(cx: &mut TestAppContext) {
    use gpui::Role;
    let mut ui = Switcher::open(true, cx);
    ui.keys("right");
    ui.observe(1);
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(report.find(Role::Button, "Follow theme wallpaper").unwrap().disabled);
    assert!(report.find(Role::RadioGroup, "Wallpapers").is_none());
    assert!(ui.calls("theme_thumbnail").is_empty());
    assert!(ui.calls("follow_theme_wallpaper").is_empty());
    ui.keys("escape");
    ui.assert_disconnected();
}

#[gpui::test]
fn a_switcher_opened_during_another_preview_recovers_the_saved_wallpaper_row(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let saved = ui.model.read_with(cx, |m, _| m.themes.clone());
    cx.update(|cx| {
        toggle(ui.model.clone(), cx);
        ui.model.update(cx, |m, _| {
            m.trial_sequence = Some(71);
            m.themes.as_mut().unwrap().active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
        });
        super::open_backgrounds(ui.model.clone(), cx);
    });
    cx.run_until_parked();
    let handle = ui.model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
    ui.window = VisualTestContext::from_window(*handle, cx);
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(report.find(gpui::Role::RadioGroup, "Wallpapers").is_none());
    assert!(!report.controls.iter().any(|c| c.name.ends_with("· Saved")));
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            m.trial_sequence = None;
            m.themes = saved;
        });
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert!(report.find(gpui::Role::RadioGroup, "Wallpapers").is_some());
    assert_eq!(
        tree.focus,
        report
            .find(gpui::Role::RadioButton, "Wallpaper: Signal Feather")
            .unwrap()
            .id
    );
    ui.keys("right");
    assert_eq!(ui.trials()[0]["review"]["wallpaper_only"], true);
    assert_eq!(ui.trials()[0]["id"], "nullkeel-dark");
    assert_eq!(ui.trials()[0]["background"], "nightwatch.png");
}

#[gpui::test]
fn expiring_a_wallpaper_preview_restores_keyboard_focus_and_cannot_keep_the_old_choice(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let saved = ui.model.read_with(cx, |m, _| m.themes.clone());
    ui.keys("right");
    ui.observe(1);
    ui.keys("down right");
    ui.observe(2);
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            m.trial_sequence = None;
            m.themes = saved;
        });
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert!(report.find(gpui::Role::Button, "Keep").is_none());
    let wallpaper = report
        .find(gpui::Role::RadioButton, "Wallpaper: Signal Feather")
        .unwrap();
    assert_eq!(tree.focus, wallpaper.id);
    ui.keys("enter");
    ui.assert_disconnected();
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    assert_eq!(ui.trials().len(), 2);
}

#[gpui::test]
fn choosing_favorites_while_the_catalog_loads_keeps_the_row_navigable(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let handle = cx.update(|cx| {
        toggle(ui.model.clone(), cx);
        toggle(ui.model.clone(), cx);
        let handle = ui.model.read(cx).popover::<ThemeSwitcher>().unwrap();
        handle
            .update(cx, |view, w, cx| {
                view.activate(super::SwitcherControl::Filter(super::Filter::Favorites), w, cx);
            })
            .unwrap();
        handle
    });
    cx.run_until_parked();
    ui.window = VisualTestContext::from_window(*handle, cx);
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(report.controls.iter().any(|item| item.name.contains("Nord")));
    ui.keys("right");
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["id"], "nord");
}

#[gpui::test]
fn the_saved_choice_uses_its_committed_pixels(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let handle = cx.update(|cx| {
        toggle(ui.model.clone(), cx);
        ui.requests.lock().unwrap().clear();
        ui.model.update(cx, |m, _| {
            let picture = crate::wallpaper::CustomWallpaper {
                info: crowbar_theme::wallpaper::Info {
                    revision: "ab".repeat(16),
                    width: 1,
                    height: 1,
                    origin: crowbar_theme::wallpaper::Origin::Bundled,
                    reduced_from: None,
                },
                original: None,
                rgba: vec![38, 56, 12, 255],
            }
            .into_render_image()
            .unwrap();
            m.themes.as_mut().unwrap().active.background_revision = Some(picture.info.revision.clone());
            m.wallpaper_info = Some(picture.info.clone());
            m.wallpaper = Some(picture);
        });
        toggle(ui.model.clone(), cx);
        ui.model.read(cx).popover::<ThemeSwitcher>().unwrap()
    });
    cx.run_until_parked();
    ui.window = VisualTestContext::from_window(*handle, cx);
    ui.window.simulate_resize(gpui::size(gpui::px(800.), gpui::px(640.)));
    ui.window.run_until_parked();
    let authored = |request: &Value| request["id"] == "nullkeel-dark" && request["background"] == "signal-feather.png";
    assert!(!ui.calls("theme_thumbnail").iter().any(authored));
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn an_unapplied_copy_of_the_same_design_retires_the_saved_wallpaper_controls(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("down");
    assert!(
        crowbar_ui::assert_window_tree(&mut ui.window)
            .find(gpui::Role::RadioGroup, "Wallpapers")
            .is_some()
    );
    ui.window.update(|_, cx| {
        ui.model
            .update(cx, |m, _| m.themes.as_mut().unwrap().active_in_catalog = false);
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(report.find(gpui::Role::RadioGroup, "Wallpapers").is_none());
    assert!(!report.controls.iter().any(|c| c.name.ends_with("· Saved")));
    ui.keys("escape");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn enter_on_the_resolved_wallpaper_keeps_the_displayed_theme_once(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(1);
    ui.keys("down enter");
    let commands = ui.trials();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0]["action"], "browse");
    assert!(commands[0]["background"].is_null());
    assert_eq!(commands[1]["action"], "apply");
    assert_eq!(commands[1]["trial_id"], format!("{:032x}", 1));
    assert_eq!(commands[1]["background"], nullkeel_light().backgrounds[0]);
    ui.assert_disconnected();
}

#[gpui::test]
fn an_unseen_receipt_cannot_leave_the_switcher_waiting_after_disconnect(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.owners.lock().unwrap().clear();
    ui.window.executor().advance_clock(Duration::from_secs(11));
    ui.window.run_until_parked();
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert!(view.read(cx).browser.live.is_none());
        assert_eq!(view.read(cx).browser.index(), Some(0));
    });
    ui.keys("right");
    assert_eq!(ui.trials().len(), 2);
    ui.observe(2);
    ui.keys("enter");
    assert_eq!(ui.trials()[2]["action"], "apply");
}

#[gpui::test]
fn a_newer_preview_retires_a_receipt_that_was_never_displayed(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(2);
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert!(view.read(cx).browser.live.is_none());
    });
    ui.assert_disconnected();
    assert_eq!(ui.trials().len(), 1);
}

#[gpui::test]
fn keep_and_follow_preserve_the_app_warning_when_the_saved_revision_arrives(cx: &mut TestAppContext) {
    use gpui::Role;
    let warning = "Foot settings could not be written. Run crowbar appearance sync to retry.";
    for pinned in [false, true] {
        let mut ui = Switcher::fixture(pinned, Reply::Warning, cx);
        if pinned {
            ui.keys("down enter");
            assert_eq!(ui.calls("follow_theme_wallpaper").len(), 1);
        } else {
            ui.keys("right");
            ui.observe(1);
            ui.keys("enter");
            assert_eq!(ui.trials()[1]["action"], "apply");
        }
        assert!(
            crowbar_ui::assert_window_tree(&mut ui.window)
                .find(Role::Status, warning)
                .is_some()
        );
        ui.published(4);
        assert!(
            crowbar_ui::assert_window_tree(&mut ui.window)
                .find(Role::Status, warning)
                .is_some()
        );
        ui.published(5);
        assert!(
            crowbar_ui::assert_window_tree(&mut ui.window)
                .find(Role::Status, warning)
                .is_none()
        );
        ui.keys("escape");
    }
}

#[gpui::test]
fn wallpaper_choices_keep_the_theme_search_on_its_own_tab(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let mut ui = Switcher::open(false, cx);
    ui.keys("n o r d enter");
    ui.observe(1);
    ui.keys("down");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(gpui::Role::RadioGroup, "Wallpapers").is_some());
    assert!(tree.find(gpui::Role::TextInput, "Search themes").is_none());
    ui.keys("ctrl-f");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(gpui::Role::TextInput, "Search themes").is_some());
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let state = view.read(cx);
        assert_eq!(state.browser.query, "nord");
        assert!(state.input.focus_handle(cx).is_focused(w));
    });
    ui.keys("escape");
}

#[gpui::test]
fn a_ready_preview_never_puts_keep_under_the_pointer_that_was_over_cancel(cx: &mut TestAppContext) {
    use gpui::{Role, px, size};
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_resize(size(px(1024.), px(768.)));
    ui.window.run_until_parked();
    let before = crowbar_ui::assert_window_tree(&mut ui.window);
    let cancel = before.find(Role::Button, "Close").unwrap().bounds.unwrap();
    ui.keys("right");
    ui.observe(1);
    let after = crowbar_ui::assert_window_tree(&mut ui.window);
    assert_eq!(after.find(Role::Button, "Cancel").unwrap().bounds, Some(cancel));
    assert!(after.find(Role::Button, "Keep").unwrap().bounds.unwrap().x1 < cancel.x0);
    ui.keys("escape");
}

#[gpui::test]
fn trials_keep_navigation_visible_and_only_offer_enter_on_the_previewed_tile(cx: &mut TestAppContext) {
    use gpui::{Role, px, size};
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_resize(size(px(1440.), px(900.)));
    ui.window.run_until_parked();
    ui.keys("right");
    ui.observe(1);
    let hints = |ui: &mut Switcher, expected: &str| {
        let report = crowbar_ui::assert_window_tree(&mut ui.window);
        let shortcuts = report.find(Role::Status, expected).unwrap().bounds.unwrap();
        let notice = report
            .find(Role::Status, "Some apps may need reopening.")
            .unwrap()
            .bounds
            .unwrap();
        let keep = report.find(Role::Button, "Keep").unwrap().bounds.unwrap();
        assert!(shortcuts.x1 < notice.x0 && notice.x1 < keep.x0);
        assert!(notice.y0 >= keep.y0 && notice.y1 <= keep.y1);
    };
    hints(&mut ui, "← → Try themes   ↓ Wallpapers   Enter Keep   Esc Cancel");
    ui.keys("down");
    hints(&mut ui, "← → Try wallpapers   ↑ Themes   Enter Keep   Esc Cancel");
    ui.keys("ctrl-f");
    assert!(
        crowbar_ui::assert_window_tree(&mut ui.window)
            .controls
            .iter()
            .all(|c| c.role != Role::Status || !c.name.contains("Enter Keep"))
    );
    ui.keys("escape");
    assert!(ui.calls("apply_theme").is_empty());
}

#[gpui::test]
fn an_empty_theme_search_offers_recovery_in_place_of_cursor_directions(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_resize(gpui::size(gpui::px(1024.), gpui::px(768.)));
    ui.window.run_until_parked();
    ui.keys("ctrl-f");
    let position = crowbar_ui::assert_window_tree(&mut ui.window)
        .find(gpui::Role::TextInput, "Search themes")
        .unwrap()
        .bounds
        .unwrap();
    ui.window.simulate_input("zzzz");
    ui.window.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(gpui::Role::Status, "No themes match “zzzz”").is_some());
    assert!(tree.find(gpui::Role::Status, "Enter Show all themes").is_some());
    assert!(tree.find(gpui::Role::Tab, "Wallpapers").unwrap().disabled);
    let clear = tree.find(gpui::Role::Button, "Clear search").unwrap().bounds.unwrap();
    assert!(clear.y0 < position.y1 && clear.x1 <= position.x1);
    assert_eq!(
        tree.find(gpui::Role::TextInput, "Search themes")
            .unwrap()
            .bounds
            .unwrap()
            .x0,
        position.x0
    );
    ui.keys("ctrl-l");
    assert!(
        !crowbar_ui::assert_window_tree(&mut ui.window)
            .controls
            .iter()
            .any(|c| c.name.starts_with("No themes match"))
    );
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn editing_matching_and_empty_search_results_keeps_the_caret_in_search(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("ctrl-f");
    for (query, expected) in [("nord", "norx"), ("zzzz", "zzzx")] {
        ui.keys("ctrl-a");
        ui.window.simulate_input(query);
        ui.keys("home right end left shift-right");
        ui.window.simulate_input("x");
        ui.window.run_until_parked();
        ui.window.update(|w, cx| {
            use gpui::Focusable;
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            let state = view.read(cx);
            assert!(state.input.focus_handle(cx).is_focused(w));
            assert_eq!(state.browser.query, expected);
        });
        assert!(ui.trials().is_empty());
    }
}

#[gpui::test]
fn reverse_tab_reaches_search_after_the_create_theme_shortcut(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let mut ui = Switcher::open(false, cx);
    for _ in 0..24 {
        ui.keys("shift-tab");
        if ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            view.read(cx).input.focus_handle(cx).is_focused(w)
        }) {
            assert!(ui.trials().is_empty());
            return;
        }
    }
    panic!("Reverse Tab did not reach search");
}

#[gpui::test]
fn the_display_deadline_follows_the_current_request_and_stops_once_seen(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.window.executor().advance_clock(Duration::from_secs(8));
    ui.keys("right");
    ui.window.executor().advance_clock(Duration::from_secs(3));
    ui.window.run_until_parked();
    ui.observe(2);
    ui.window.executor().advance_clock(Duration::from_secs(9));
    ui.window.run_until_parked();
    ui.keys("enter");
    let requests = ui.trials();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["action"], "apply");
    assert_eq!(requests[2]["trial_id"], format!("{:032x}", 2));
    ui.assert_disconnected();
}

#[gpui::test]
fn a_preview_conflict_explains_how_to_try_again_without_dismissing_another_app(cx: &mut TestAppContext) {
    for (sequence, reason) in [
        (Some(71), "Finish the other desktop preview, then try again."),
        (None, "Reopen Themes to review the latest choices."),
    ] {
        let mut ui = Switcher::fixture(false, Reply::Conflict, cx);
        ui.model.update(cx, |model, _| model.trial_sequence = sequence);
        ui.keys("right");
        assert_eq!(ui.trials().len(), 1);
        let report = crowbar_ui::assert_window_tree(&mut ui.window);
        assert!(report.find(gpui::Role::Status, reason).is_some());
        assert!(report.find(gpui::Role::Button, "Keep").is_none());
        ui.keys("escape");
        assert_eq!(ui.model.read_with(cx, |model, _| model.trial_sequence), sequence);
    }
}

#[gpui::test]
fn a_refused_preview_keeps_the_theme_keyboard_reachable_when_its_wallpaper_row_disappears(cx: &mut TestAppContext) {
    for reply in [Reply::Refuse, Reply::Unavailable] {
        let mut ui = Switcher::fixture(false, reply, cx);
        ui.window.simulate_keystrokes("right down");
        ui.window.run_until_parked();
        let focus = |ui: &mut Switcher| {
            let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            report.controls.into_iter().find(|c| c.id == tree.focus).map(|c| c.name)
        };
        assert!(focus(&mut ui).is_some_and(|name| name.starts_with("Wallpaper:")));
        ui.window.executor().advance_clock(Duration::from_millis(100));
        ui.window.run_until_parked();
        assert_eq!(ui.trials().len(), usize::from(reply == Reply::Refuse));
        let report = crowbar_ui::assert_window_tree(&mut ui.window);
        assert!(report.find(gpui::Role::RadioGroup, "Wallpapers").is_none());
        assert!(report.find(gpui::Role::Button, "Keep").is_none());
        let reason = match reply {
            Reply::Refuse => "Could not preview this choice. Check the design and its artwork.",
            _ => "This design is unavailable. Reopen Themes and try again.",
        };
        assert!(report.find(gpui::Role::Status, reason).is_some());
        assert!(focus(&mut ui).is_some_and(|name| name.contains("Nullkeel Light")));
        ui.keys("escape");
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    }
}

#[gpui::test]
fn a_refused_preview_respects_focus_moved_to_search(cx: &mut TestAppContext) {
    use gpui::Focusable;
    for reply in [Reply::Refuse, Reply::Unavailable] {
        let mut ui = Switcher::fixture(false, reply, cx);
        ui.keys("right down ctrl-f");
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
        });
        ui.keys("escape");
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    }
}

#[gpui::test]
fn held_space_and_shifted_arrows_do_not_start_search_or_move_a_tile(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    let mut space = gpui::Keystroke::parse("space").unwrap();
    space.key_char = Some(" ".into());
    ui.window.simulate_event(gpui::KeyDownEvent {
        keystroke: space,
        is_held: true,
        prefer_character_input: false,
    });
    for key in ["shift-left", "shift-right", "shift-down", "down shift-up"] {
        ui.keys(key);
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            let state = view.read(cx);
            assert_eq!(state.browser.query, "");
            assert_eq!(state.browser.wallpapers, key == "down shift-up");
            assert_eq!(state.browser.index(), Some(0));
        });
        assert!(ui.trials().is_empty());
    }
}

#[gpui::test]
fn the_display_deadline_accepts_a_matching_desktop_before_the_next_draw(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            m.trial_sequence = Some(1);
            m.themes.as_mut().unwrap().active = crowbar_theme::ActiveTheme::from_theme(&nullkeel_light(), None);
        });
    });
    ui.window.executor().advance_clock(Duration::from_secs(11));
    ui.window.run_until_parked();
    ui.window.update(|_, cx| cx.refresh_windows());
    ui.window.run_until_parked();
    ui.keys("enter");
    let commands = ui.trials();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[1]["action"], "apply");
    ui.assert_disconnected();
}

#[gpui::test]
fn an_empty_gallery_never_focuses_follow_or_strands_escape_with_a_pin(cx: &mut TestAppContext) {
    use gpui::Focusable;
    for pinned in [true, false] {
        for move_to_filters in ["tab", "shift-tab"] {
            let mut ui = Switcher::open(pinned, cx);
            ui.keys("z z z");
            ui.keys(move_to_filters);
            ui.keys("down");
            ui.window.update(|w, cx| {
                let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
                let state = view.read(cx);
                assert!(state.browser.results().is_empty());
                assert!(state.input.focus_handle(cx).is_focused(w));
            });
            ui.keys("escape");
            assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
            assert!(ui.trials().is_empty());
            assert!(ui.calls("follow_theme_wallpaper").is_empty());
        }
    }
}

#[gpui::test]
fn a_narrower_gallery_keeps_focus_on_a_visible_choice(cx: &mut TestAppContext) {
    use gpui::{px, size};
    for keys in ["tab tab", "down tab tab"] {
        let mut ui = Switcher::open(false, cx);
        ui.window.simulate_resize(size(px(800.), px(640.)));
        ui.keys(keys);
        let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let focused = report.controls.iter().find(|c| c.id == tree.focus).unwrap();
        assert!(
            focused.name.contains("Nord") || focused.name.contains("Quiet Signal"),
            "{focused:?}"
        );
        ui.window.simulate_resize(size(px(640.), px(560.)));
        ui.window.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert!(
            report
                .controls
                .iter()
                .any(|c| c.id == tree.focus && !c.hidden && c.role == gpui::Role::RadioButton)
        );
        ui.keys("escape");
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
        assert!(ui.trials().is_empty());
    }
}

#[gpui::test]
fn a_keep_warning_leaves_escape_reachable_before_the_save_notification(cx: &mut TestAppContext) {
    dismiss_keep_warning("escape", cx);
}

#[gpui::test]
fn a_keep_warning_preserves_the_choice_if_another_arrow_is_cancelled_before_the_save_notification(
    cx: &mut TestAppContext,
) {
    dismiss_keep_warning("right escape", cx);
}

fn dismiss_keep_warning(keys: &str, cx: &mut TestAppContext) {
    let mut ui = Switcher::fixture(false, Reply::Warning, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let kept = first_arrow_picture(&ui, cx);
    cx.update(|cx| {
        assert!(crate::apply_appearance(&ui.model, kept.clone(), cx));
        cx.refresh_windows();
    });
    cx.run_until_parked();
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        let focus = view
            .read(cx)
            .controls
            .get(&super::SwitcherControl::Keep)
            .unwrap()
            .clone();
        w.focus(&focus, cx);
    });
    ui.keys("enter");
    assert_eq!(ui.trials()[1]["action"], "apply");
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_some()));
    ui.keys(keys);
    ui.model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert_eq!(m.themes.as_ref(), Some(&kept.saved.catalog));
        assert_eq!(
            m.wallpaper.as_ref().unwrap().image.id,
            kept.image.as_ref().unwrap().image.id
        );
    });
    let mut saved = kept;
    saved.saved.trial_sequence = None;
    saved.saved.requires_receipt = false;
    saved.saved.revision = 4;
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, saved, cx)));
    assert!(
        ui.model
            .read_with(cx, |m, _| m.appearance_revision == 4 && m.trial_sequence.is_none())
    );
}

#[gpui::test]
fn a_preview_ending_never_turns_cancel_into_releasing_a_pin(cx: &mut TestAppContext) {
    use gpui::Role;
    for shown in [true, false] {
        for on_cancel in [true, false] {
            let mut ui = Switcher::open(true, cx);
            let saved = ui.model.read_with(cx, |m, _| m.themes.clone());
            ui.keys("right");
            if shown {
                ui.observe(1);
            }
            ui.keys("down");
            if on_cancel {
                for _ in 0..12 {
                    let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
                    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
                    if tree.focus == report.find(Role::Button, "Cancel").unwrap().id {
                        break;
                    }
                    ui.keys("tab");
                }
                let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
                assert_eq!(
                    tree.focus,
                    crowbar_ui::audit_tree(Some(&tree))
                        .unwrap()
                        .find(Role::Button, "Cancel")
                        .unwrap()
                        .id
                );
            }
            if shown {
                ui.window.update(|_, cx| {
                    ui.model.update(cx, |m, _| {
                        m.trial_sequence = None;
                        m.themes = saved;
                    });
                    cx.refresh_windows();
                });
            } else {
                ui.window.executor().advance_clock(Duration::from_secs(11));
            }
            ui.window.run_until_parked();
            let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            assert!(!report.find(Role::Button, "Follow theme wallpaper").unwrap().disabled);
            ui.keys("enter");
            assert!(ui.calls("follow_theme_wallpaper").is_empty());
            assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
            assert_eq!(ui.trials().len(), 1);
            if on_cancel {
                assert_eq!(tree.focus, report.find(Role::Button, "Close").unwrap().id);
            } else {
                assert!(
                    report
                        .controls
                        .iter()
                        .any(|item| item.id == tree.focus && item.name.contains("Nullkeel Dark"))
                );
            }
            ui.assert_disconnected();
        }
    }
}

#[gpui::test]
fn an_external_pin_cannot_replace_wallpaper_focus_with_follow(cx: &mut TestAppContext) {
    for pinned in [false, true] {
        let mut ui = Switcher::open(pinned, cx);
        ui.keys("down");
        ui.window.update(|_, cx| {
            ui.model.update(cx, |m, _| {
                m.appearance_revision += 1;
                m.themes.as_mut().unwrap().active.wallpaper.keep = true;
                m.wallpaper_info = Some(crowbar_theme::wallpaper::Info {
                    revision: "cd".repeat(16),
                    width: 1,
                    height: 1,
                    origin: crowbar_theme::wallpaper::Origin::Personal,
                    reduced_from: None,
                });
            });
            cx.refresh_windows();
        });
        ui.window.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(&mut ui.window).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert!(
            !report
                .find(gpui::Role::Button, "Follow theme wallpaper")
                .unwrap()
                .disabled
        );
        ui.keys("enter");
        assert!(ui.calls("follow_theme_wallpaper").is_empty());
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
        assert!(ui.trials().is_empty());
    }
}

fn wallpaper_layer(cx: &TestAppContext) -> gpui::AnyWindowHandle {
    cx.read(|cx| {
        cx.windows()
            .into_iter()
            .find(|w| w.downcast::<ThemeSwitcher>().is_none())
            .unwrap()
    })
}

fn ready_picture(picture: crate::theme::Wallpaper, cx: &mut TestAppContext) -> Arc<gpui::RenderImage> {
    let resource = crate::ui::asset(picture.asset_name()).into();
    cx.update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&resource))
        .unwrap()
        .unwrap()
}

fn open_ready_backgrounds(ui: &Switcher, cx: &mut TestAppContext) {
    let resource = crate::ui::asset(crate::theme::Wallpaper::Nightwatch.asset_name()).into();
    cx.update(|cx| {
        crate::chrome::open_backgrounds(&ui.model, cx);
        cx.fetch_asset::<gpui::ImgResourceLoader>(&resource);
    });
    cx.run_until_parked();
    let saved = ui.model.read_with(cx, |m, _| m.builtin_wallpaper());
    ready_picture(saved, cx);
    ready_picture(crate::theme::Wallpaper::Nightwatch, cx);
}

#[gpui::test]
fn a_cancelled_arrow_burst_cannot_suppress_a_later_preview_elsewhere(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right right escape");
    assert!(ui.trials().is_empty());
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn a_refused_arrow_burst_cannot_suppress_a_later_preview_elsewhere(cx: &mut TestAppContext) {
    let mut ui = Switcher::fixture(false, Reply::Refuse, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right right");
    assert_eq!(ui.trials().len(), 1);
    expect_settled_preview(&ui, cx);
}

fn expect_settled_preview(ui: &Switcher, cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_secs(2));
    let mut elsewhere = theme_catalog::fallback(false, None);
    elsewhere.saved.revision = 3;
    elsewhere.saved.trial_sequence = Some(4);
    elsewhere.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
    cx.update(|cx| crate::apply_appearance(&ui.model, elsewhere, cx));
    assert!(ui.model.read_with(cx, |m, _| m.motion.fading.is_some()));
}

#[gpui::test]
fn coalesced_arrows_skip_motion_even_when_the_last_picture_takes_time(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right right");
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["id"], "nord");
    cx.executor().advance_clock(Duration::from_secs(1));
    let mut last = theme_catalog::fallback(false, None);
    last.saved.revision = 3;
    last.saved.trial_sequence = Some(1);
    last.saved.requires_receipt = true;
    last.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
    last.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
    cx.update(|cx| crate::apply_appearance(&ui.model, last, cx));
    ui.model.read_with(cx, |m, _| {
        assert!(m.motion.fading.is_none());
        assert_eq!(m.trial_sequence, Some(1));
        assert_eq!(m.builtin_wallpaper(), crate::theme::Wallpaper::Nightwatch);
        assert_eq!(m.themes.as_ref().unwrap().active.theme_id, "nord");
    });
}

fn first_arrow_picture(ui: &Switcher, cx: &mut TestAppContext) -> theme_catalog::Update {
    use crowbar_theme::wallpaper::{Info, Origin};
    let design = nullkeel_light();
    assert_eq!(ui.trials()[0]["id"], design.id);
    let background = design.backgrounds.first().map(String::as_str);
    let mut first = theme_catalog::fallback(false, None);
    first.saved.revision = 3;
    first.saved.trial_sequence = Some(1);
    first.saved.requires_receipt = true;
    first.saved.catalog = ui.model.read_with(cx, |m, _| m.themes.clone().unwrap());
    first.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&design, background);
    let pixels = crate::wallpaper::CustomWallpaper {
        info: Info {
            revision: "ab".repeat(16),
            width: 1,
            height: 1,
            origin: Origin::Bundled,
            reduced_from: None,
        },
        original: None,
        rgba: vec![10, 15, 30, 255],
    };
    first.saved.wallpaper = Some(pixels.info.clone());
    first.image = pixels.into_render_image();
    first
}

#[gpui::test]
fn an_arrow_burst_skips_the_live_picture_fade_while_the_next_tile_is_pending(cx: &mut TestAppContext) {
    deliver_earlier_picture(false, cx);
}

#[gpui::test]
fn an_arrow_burst_rejects_the_earlier_picture_after_the_next_receipt(cx: &mut TestAppContext) {
    deliver_earlier_picture(true, cx);
}

fn deliver_earlier_picture(accepted: bool, cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    assert_eq!(ui.trials().len(), 1);
    if accepted {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            assert_eq!(view.read(cx).browser.live.as_ref().unwrap().owner.info().sequence, 2);
        });
        assert_saved_after_queued_picture(&ui, first, cx);
    } else {
        assert!(cx.update(|cx| crate::apply_appearance(&ui.model, first.clone(), cx)));
        ui.model.read_with(cx, |m, _| {
            assert_eq!(m.trial_sequence, Some(1));
            assert_eq!(m.themes.as_ref(), Some(&first.saved.catalog));
            assert_eq!(
                m.wallpaper.as_ref().unwrap().image.id,
                first.image.as_ref().unwrap().image.id
            );
            assert!(m.motion.fading.is_none());
        });
    }
    cx.executor().advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(ui.trials()[1]["id"], "nord");
}

#[gpui::test]
fn an_arrow_burst_ends_an_existing_fade_before_the_next_picture_arrives(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    cx.update(|cx| {
        crate::apply_appearance(&ui.model, first, cx);
        cx.refresh_windows();
    });
    cx.run_until_parked();
    assert!(ui.model.read_with(cx, |m, _| m.motion.fading.is_some()));
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    assert_eq!(ui.trials().len(), 1);
    assert!(ui.model.read_with(cx, |m, _| m.motion.fading.is_none()));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(ui.trials()[1]["id"], "nord");
    let mut next = theme_catalog::fallback(false, None);
    next.saved.revision = 3;
    next.saved.trial_sequence = Some(2);
    next.saved.requires_receipt = true;
    next.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
    next.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
    cx.update(|cx| crate::apply_appearance(&ui.model, next, cx));
    ui.model.read_with(cx, |m, _| {
        assert_eq!(m.trial_sequence, Some(2));
        assert!(m.motion.fading.is_none());
    });
}

#[gpui::test]
fn a_later_trial_from_elsewhere_can_fade_after_an_accepted_arrow_burst(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    ui.keys("right");
    assert_eq!(ui.trials().len(), 2);
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn returning_to_saved_during_an_arrow_burst_rejects_a_queued_trial(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    ui.keys("right");
    let earlier = first_arrow_picture(&ui, cx);
    ui.keys("left");
    assert_eq!(ui.trials().len(), 1);
    ui.assert_disconnected();
    assert_saved_after_queued_picture(&ui, earlier, cx);
    expect_settled_preview(&ui, cx);
}

fn assert_saved_after_queued_picture(ui: &Switcher, earlier: theme_catalog::Update, cx: &mut TestAppContext) {
    use gpui::AppContext;
    let late = earlier.image.as_ref().unwrap().image.clone();
    let (catalog, preferences) = ui.model.read_with(cx, |m, _| {
        assert!(m.trial_sequence.is_none());
        assert!(m.wallpaper_info.is_none());
        (m.themes.clone(), m.preferences)
    });
    let original = ready_picture(ui.model.read_with(cx, |m, _| m.builtin_wallpaper()), cx);
    let changed = cx.update(|cx| {
        let changed = crate::apply_appearance(&ui.model, earlier, cx);
        cx.refresh_windows();
        changed
    });
    cx.run_until_parked();
    let layer = wallpaper_layer(cx);
    cx.update_window(layer, |_, w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        assert!(!w.has_image_atlas_entry(&late));
        assert!(w.has_image_atlas_entry(&original));
    })
    .unwrap();
    ui.model.read_with(cx, |m, _| {
        assert!(m.trial_sequence.is_none());
        assert_eq!(m.themes, catalog);
        assert_eq!(m.preferences, preferences);
        assert!(m.wallpaper_info.is_none());
        assert!(m.wallpaper.is_none());
        assert!(m.motion.fading.is_none());
    });
    assert!(!changed);
}

#[gpui::test]
fn closing_the_switcher_after_an_arrow_burst_rejects_a_late_trial(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    ui.keys("escape");
    ui.assert_disconnected();
    assert_saved_after_queued_picture(&ui, first, cx);
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn an_unseen_arrow_burst_picture_cannot_arrive_after_the_deadline(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();
    ui.assert_disconnected();
    assert_saved_after_queued_picture(&ui, first, cx);
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn reversing_an_arrow_burst_to_the_live_tile_skips_its_delayed_fade(cx: &mut TestAppContext) {
    reverse_to_live(false, cx);
}

#[gpui::test]
fn reversing_an_arrow_burst_to_the_live_tile_interrupts_its_existing_fade(cx: &mut TestAppContext) {
    reverse_to_live(true, cx);
}

fn reverse_to_live(already_fading: bool, cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    if already_fading {
        cx.update(|cx| {
            assert!(crate::apply_appearance(&ui.model, first.clone(), cx));
            cx.refresh_windows();
        });
        cx.run_until_parked();
        assert!(ui.model.read_with(cx, |m, _| m.motion.fading.is_some()));
    }
    ui.window.simulate_keystrokes("right left");
    ui.window.run_until_parked();
    if !already_fading {
        cx.update(|cx| {
            assert!(crate::apply_appearance(&ui.model, first.clone(), cx));
            cx.refresh_windows();
        });
        cx.run_until_parked();
    }
    ui.model.read_with(cx, |m, _| {
        assert_eq!(m.trial_sequence, Some(1));
        assert_eq!(m.themes.as_ref(), Some(&first.saved.catalog));
        assert_eq!(
            m.wallpaper.as_ref().unwrap().image.id,
            first.image.as_ref().unwrap().image.id
        );
        assert!(m.motion.fading.is_none());
    });
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
    assert_eq!(ui.trials().len(), 1);
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert!(view.read(cx).displayed(cx).is_some());
    });
}

#[gpui::test]
fn an_arrow_burst_cancelled_after_the_worker_receives_a_trial_never_paints_it(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    let start = ui.prepare_preview();
    let owner = std::thread::spawn(start).join().unwrap().unwrap();
    let first = first_arrow_picture(&ui, cx);
    ui.keys("escape");
    ui.assert_disconnected();
    assert_saved_after_queued_picture(&ui, first, cx);
    drop(owner);
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn an_arrow_burst_cannot_suppress_a_reused_sequence_on_a_new_watch(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right right");
    assert_eq!(ui.trials().len(), 1);
    cx.executor().advance_clock(Duration::from_secs(1));
    let mut fresh = theme_catalog::fallback(false, None);
    fresh.saved.revision = 3;
    fresh.saved.trial_sequence = Some(1);
    fresh.saved.catalog = ui.model.read_with(cx, |m, _| m.themes.clone().unwrap());
    fresh.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
    fresh.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
    cx.update(|cx| {
        cx.set_global(theme_catalog::Recovery::default());
        assert!(crate::apply_appearance(&ui.model, fresh, cx));
        cx.refresh_windows();
    });
    cx.run_until_parked();
    assert!(ui.model.read_with(cx, |m, _| m.motion.fading.is_some()));
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert!(view.read(cx).browser.live.is_none());
    });
    ui.assert_disconnected();
}

#[gpui::test]
fn an_arrow_burst_queued_on_an_old_watch_cannot_launch_on_reconnect(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.window.simulate_keystrokes("right right");
    ui.window.run_until_parked();
    cx.update(|cx| cx.set_global(theme_catalog::Recovery::default()));
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
    assert!(ui.trials().is_empty());
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn reversing_an_arrow_burst_after_a_replacement_receipt_requests_a_fresh_trial(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    let start = ui.prepare_preview();
    let second = std::thread::spawn(start).join().unwrap().unwrap();
    assert_eq!(second.info().sequence, 2);
    ui.keys("left");
    drop(second);
    assert_saved_after_queued_picture(&ui, first, cx);
    let commands = ui.trials();
    assert_eq!(commands.len(), 3);
    assert_eq!(commands[2]["id"], commands[0]["id"]);
    ui.observe(3);
    ui.keys("enter");
    assert_eq!(ui.trials().last().unwrap()["trial_id"], format!("{:032x}", 3));
}

#[gpui::test]
fn cancelling_an_installed_arrow_burst_trial_before_its_first_draw_keeps_the_saved_desktop(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let trial = first_arrow_picture(&ui, cx);
    cancel_before_draw(&mut ui, trial, cx, |ui| ui.keys("escape"));
}

fn cancel_before_draw(
    ui: &mut Switcher,
    trial: theme_catalog::Update,
    cx: &mut TestAppContext,
    cancel: impl FnOnce(&mut Switcher),
) {
    use gpui::AppContext;
    let image = trial.image.as_ref().unwrap().image.clone();
    let initial = ui.model.read_with(cx, |m, _| (m.preferences, m.themes.clone()));
    let layer = wallpaper_layer(cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, trial.clone(), cx)));
    assert!(ui.model.read_with(cx, |m, _| m.trial_sequence == Some(1)));
    cx.update_window(layer, |_, w, _| assert!(!w.has_image_atlas_entry(&image)))
        .unwrap();
    cancel(ui);
    ui.assert_disconnected();
    cx.update_window(layer, |_, w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        assert!(!w.has_image_atlas_entry(&image));
    })
    .unwrap();
    ui.model.read_with(cx, |m, _| {
        assert_eq!((&m.preferences, &m.themes), (&initial.0, &initial.1));
        assert!(m.trial_sequence.is_none());
        assert!(m.wallpaper.is_none());
        assert!(m.motion.fading.is_none());
    });
    assert_saved_after_queued_picture(ui, trial, cx);
}

#[gpui::test]
fn an_arrow_burst_display_deadline_retires_the_picture_even_while_busy(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let trial = first_arrow_picture(&ui, cx);
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |s, _| s.browser.busy = true);
    });
    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();
    assert_saved_after_queued_picture(&ui, trial, cx);
    ui.assert_disconnected();
}

#[gpui::test]
fn an_arrow_burst_worker_prepared_before_reconnect_cannot_contact_the_new_launcher(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    let start = ui.prepare_preview();
    cx.update(|cx| cx.set_global(theme_catalog::Recovery::default()));
    let result = std::thread::spawn(start).join().unwrap();
    assert!(ui.trials().is_empty());
    assert!(result.is_err());
}

#[gpui::test]
fn an_arrow_burst_publication_before_the_worker_reply_cannot_paint_after_escape(cx: &mut TestAppContext) {
    let mut ui = Switcher::fixture(false, Reply::Withhold, cx);
    open_ready_backgrounds(&ui, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    let start = ui.prepare_preview();
    let worker = std::thread::spawn(start);
    ui.wait_for_owners(1);
    let first = first_arrow_picture(&ui, cx);
    assert_saved_after_queued_picture(&ui, first.clone(), cx);
    ui.keys("escape");
    assert!(worker.join().unwrap().is_err());
    ui.assert_disconnected();
    assert_saved_after_queued_picture(&ui, first, cx);
    expect_settled_preview(&ui, cx);
}

#[gpui::test]
fn an_arrow_burst_reversal_while_the_next_reply_is_withheld_requests_a_new_receipt(cx: &mut TestAppContext) {
    let mut ui = Switcher::fixture(false, Reply::WithholdSecond, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    let start = ui.prepare_preview();
    let worker = std::thread::spawn(start);
    ui.wait_for_owners(2);
    ui.keys("left");
    assert!(worker.join().unwrap().is_err());
    let commands = ui.trials();
    assert_eq!(commands.len(), 3);
    assert_eq!(commands[2]["id"], commands[0]["id"]);
    assert_saved_after_queued_picture(&ui, first, cx);
    ui.observe(3);
    ui.keys("enter");
    assert_eq!(ui.trials().last().unwrap()["trial_id"], format!("{:032x}", 3));
}

#[gpui::test]
fn an_arrow_burst_must_not_restore_an_older_commit_if_the_saved_revision_has_advanced(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let mut trial = first_arrow_picture(&ui, cx);
    trial.saved.revision = 4;
    trial.saved.preferences.reduced_motion = true;
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, trial, cx)));
    ui.keys("escape");
    ui.assert_disconnected();
    ui.model.read_with(cx, |m, _| {
        assert_eq!(m.appearance_revision, 4);
        assert!(m.preferences.reduced_motion);
        assert!(m.trial_sequence.is_none());
        assert!(m.wallpaper.is_none());
        assert!(m.motion.fading.is_none());
    });
}

#[gpui::test]
fn keeping_an_arrow_burst_leaves_the_installed_choice_until_the_launcher_follows_up(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, first.clone(), cx)));
    ui.keys("enter");
    ui.assert_disconnected();
    assert_eq!(ui.trials()[1]["action"], "apply");
    ui.model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert_eq!(m.trial_sequence, Some(1));
        assert_eq!(m.themes.as_ref(), Some(&first.saved.catalog));
        assert_eq!(
            m.wallpaper.as_ref().unwrap().image.id,
            first.image.as_ref().unwrap().image.id
        );
    });
}

#[gpui::test]
fn cancelling_an_arrow_burst_cannot_replace_a_newer_commit_or_an_external_trial(cx: &mut TestAppContext) {
    for sequence in [None, Some(2)] {
        let mut ui = Switcher::open(false, cx);
        ui.keys("right");
        let first = first_arrow_picture(&ui, cx);
        assert!(cx.update(|cx| crate::apply_appearance(&ui.model, first.clone(), cx)));
        let mut current = theme_catalog::fallback(true, Some(&first.saved.catalog));
        current.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
        current.saved.trial_sequence = sequence;
        current.saved.revision = if sequence.is_none() { 4 } else { 3 };
        current.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
        assert!(cx.update(|cx| crate::apply_appearance(&ui.model, current.clone(), cx)));
        ui.keys("escape");
        ui.assert_disconnected();
        ui.model.read_with(cx, |m, _| {
            assert_eq!(m.appearance_revision, current.saved.revision);
            assert_eq!(m.trial_sequence, sequence);
            assert_eq!(m.themes.as_ref(), Some(&current.saved.catalog));
            assert_eq!(m.preferences, current.saved.preferences);
        });
    }
}

#[gpui::test]
fn returning_to_saved_after_an_arrow_burst_reinstates_the_original_pixels(cx: &mut TestAppContext) {
    use crowbar_theme::wallpaper::{Info, Origin};
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    let mut saved = theme_catalog::fallback(false, None);
    saved.saved.revision = 3;
    saved.saved.catalog = ui.model.read_with(cx, |m, _| m.themes.clone().unwrap());
    let custom = crate::wallpaper::CustomWallpaper {
        info: Info {
            revision: "cd".repeat(16),
            width: 1,
            height: 1,
            origin: Origin::Bundled,
            reduced_from: None,
        },
        original: None,
        rgba: vec![220, 190, 70, 255],
    };
    saved.saved.wallpaper = Some(custom.info.clone());
    saved.image = custom.into_render_image();
    let original = saved.image.as_ref().unwrap().image.clone();
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, saved.clone(), cx)));
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, first, cx)));
    ui.keys("left");
    ui.assert_disconnected();
    ui.model.read_with(cx, |m, _| {
        assert!(m.trial_sequence.is_none());
        assert_eq!(m.themes.as_ref(), Some(&saved.saved.catalog));
        assert_eq!(m.wallpaper.as_ref().unwrap().image.id, original.id);
        assert!(m.motion.fading.is_none());
    });
}

#[gpui::test]
fn selecting_the_live_tile_during_an_arrow_burst_cancels_the_queued_choice(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(1);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            this.activate(super::SwitcherControl::Theme(nullkeel_light().id), w, cx);
        });
    });
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(ui.trials().len(), 1);
    ui.keys("enter");
    assert_eq!(ui.trials()[1]["trial_id"], format!("{:032x}", 1));
}

#[gpui::test]
fn an_external_preview_of_the_queued_tile_does_not_inherit_an_arrow_burst(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    ui.window.simulate_keystrokes("right right");
    ui.window.run_until_parked();
    assert!(ui.trials().is_empty());
    let mut external = theme_catalog::fallback(false, None);
    external.saved.revision = 3;
    external.saved.trial_sequence = Some(1);
    external.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
    external.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, external, cx)));
    assert!(ui.model.read_with(cx, |m, _| m.motion.fading.is_some()));
}

#[gpui::test]
fn a_refused_replacement_in_an_arrow_burst_leaves_the_last_visible_receipt_usable(cx: &mut TestAppContext) {
    let mut ui = Switcher::fixture(false, Reply::RefuseSecond, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, first.clone(), cx)));
    ui.keys("right");
    assert_eq!(ui.trials().len(), 2);
    ui.model.read_with(cx, |m, _| {
        assert_eq!(m.trial_sequence, Some(1));
        assert_eq!(m.themes.as_ref(), Some(&first.saved.catalog));
        assert_eq!(
            m.wallpaper.as_ref().unwrap().image.id,
            first.image.as_ref().unwrap().image.id
        );
    });
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert!(view.read(cx).displayed(cx).is_some());
        view.update(cx, |this, cx| this.activate(super::SwitcherControl::Keep, w, cx));
    });
    cx.run_until_parked();
    assert_eq!(ui.trials()[2]["trial_id"], format!("{:032x}", 1));
    ui.assert_disconnected();
}

#[gpui::test]
fn cancelling_an_arrow_burst_uses_a_newer_commit_waiting_in_the_delivery_queue(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    let first = first_arrow_picture(&ui, cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, first.clone(), cx)));
    let mut current = theme_catalog::fallback(true, Some(&first.saved.catalog));
    current.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nord(), None);
    current.saved.revision = 4;
    current.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
    cx.update(|cx| cx.global::<theme_catalog::Recovery>().remember(&current));
    ui.keys("escape");
    ui.assert_disconnected();
    ui.model.read_with(cx, |m, _| {
        assert_eq!(m.appearance_revision, 4);
        assert!(m.trial_sequence.is_none());
        assert_eq!(m.themes.as_ref(), Some(&current.saved.catalog));
        assert_eq!(m.preferences, current.saved.preferences);
    });
    assert!(!cx.update(|cx| crate::apply_appearance(&ui.model, current, cx)));
}

#[gpui::test]
fn replacing_an_arrow_burst_after_the_worker_reply_before_the_ui_callback_skips_its_first_draw(
    cx: &mut TestAppContext,
) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.window.simulate_keystrokes("right");
    ui.window.run_until_parked();
    let start = ui.prepare_preview();
    let owner = std::thread::spawn(start).join().unwrap().unwrap();
    let earlier = first_arrow_picture(&ui, cx);
    cancel_before_draw(&mut ui, earlier, cx, |ui| {
        ui.window.simulate_keystrokes("right");
        ui.window.run_until_parked();
    });
    drop(owner);
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
    assert_eq!(ui.trials()[1]["id"], "nord");
}

#[gpui::test]
fn dismissing_the_switcher_while_keep_runs_does_not_restore_the_previous_choice(cx: &mut TestAppContext) {
    dismiss_during_keep(Reply::Ready, cx);
}

#[gpui::test]
fn dismissing_the_switcher_while_keep_runs_restores_the_saved_choice_on_refusal(cx: &mut TestAppContext) {
    dismiss_during_keep(Reply::RefuseKeep, cx);
}

fn dismiss_during_keep(scenario: Reply, cx: &mut TestAppContext) {
    use crate::model::Popover;
    let mut ui = Switcher::fixture(false, scenario, cx);
    let original = ui.model.read_with(cx, |m, _| m.themes.clone());
    ui.keys("right");
    let kept = first_arrow_picture(&ui, cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, kept.clone(), cx)));
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        view.update(cx, |this, cx| {
            this.activate(super::SwitcherControl::Keep, w, cx);
            assert!(this.browser.busy);
            this.close(w, cx);
        });
    });
    assert_eq!(ui.model.read_with(cx, |m, _| m.trial_sequence), Some(1));
    cx.run_until_parked();
    assert_eq!(ui.trials()[1]["action"], "apply");
    ui.model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        if scenario == Reply::RefuseKeep {
            assert!(m.trial_sequence.is_none());
            assert_eq!(m.themes, original);
            assert!(m.wallpaper.is_none());
            return;
        }
        assert_eq!(m.trial_sequence, Some(1));
        assert_eq!(
            m.wallpaper.as_ref().unwrap().image.id,
            kept.image.as_ref().unwrap().image.id
        );
        assert_eq!(m.themes.as_ref(), Some(&kept.saved.catalog));
    });
}

#[gpui::test]
fn customize_ends_the_preview_before_theme_studio_opens_and_says_when_it_could_not(cx: &mut TestAppContext) {
    use gpui::Role;
    for reply in [Reply::Ready, Reply::RefuseLaunch] {
        let mut ui = Switcher::fixture(false, reply, cx);
        ui.keys("right");
        let trial = first_arrow_picture(&ui, cx);
        assert!(cx.update(|cx| crate::apply_appearance(&ui.model, trial, cx)));
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            view.update(cx, |this, cx| this.activate(super::SwitcherControl::Customize, w, cx));
        });
        ui.assert_disconnected();
        assert!(ui.model.read_with(cx, |m, _| m.trial_sequence.is_none()));
        cx.run_until_parked();
        ui.assert_customized("nullkeel-light");
        ui.model.read_with(cx, |m, _| {
            assert_eq!(m.themes.as_ref().unwrap().active.theme_id, "nullkeel-dark");
            assert_eq!(m.active_popover.is_none(), reply == Reply::Ready);
        });
        if reply == Reply::RefuseLaunch {
            let report = crowbar_ui::assert_window_tree(&mut ui.window);
            let failure = "Could not open Theme Studio. Try again.";
            assert!(report.find(Role::Status, failure).is_some());
            ui.keys("escape");
        }
    }
}

#[gpui::test]
fn a_catalog_refresh_ending_an_arrow_burst_restores_the_saved_choice_before_another_draw(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let mut trial = first_arrow_picture(&ui, cx);
    trial.saved.catalog.themes.pop();
    cancel_before_draw(&mut ui, trial, cx, |ui| {
        ui.window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            view.update(cx, |this, cx| this.sync(w, cx));
        });
    });
}

#[gpui::test]
fn an_arrow_burst_replacing_a_live_trial_before_its_first_draw_never_paints_its_pixels(cx: &mut TestAppContext) {
    use gpui::AppContext;
    let mut ui = Switcher::open(false, cx);
    open_ready_backgrounds(&ui, cx);
    ui.keys("right");
    let mut earlier = first_arrow_picture(&ui, cx);
    earlier.saved.preferences.reduced_motion = true;
    let image = earlier.image.as_ref().unwrap().image.clone();
    let layer = wallpaper_layer(cx);
    let saved = ui.model.read_with(cx, |m, _| m.builtin_wallpaper());
    let original = ready_picture(saved, cx);
    assert!(cx.update(|cx| crate::apply_appearance(&ui.model, earlier.clone(), cx)));
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert!(view.read(cx).displayed(cx).is_some());
    });
    cx.update_window(layer, |_, w, _| assert!(!w.has_image_atlas_entry(&image)))
        .unwrap();
    ui.keys("right");
    ui.window.update(|w, cx| {
        let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
        assert_eq!(view.read(cx).browser.live.as_ref().unwrap().owner.info().sequence, 2);
    });
    cx.update_window(layer, |_, w, cx| {
        assert!(!w.has_image_atlas_entry(&image));
        w.refresh();
        w.draw(cx).clear(cx);
        assert!(!w.has_image_atlas_entry(&image));
        assert!(w.has_image_atlas_entry(&original));
    })
    .unwrap();
    assert!(!cx.update(|cx| crate::apply_appearance(&ui.model, earlier, cx)));
}

#[gpui::test]
fn scrolling_the_artwork_tries_the_visible_strip_without_saving(cx: &mut TestAppContext) {
    use gpui::{Role, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_resize(gpui::size(gpui::px(1024.), gpui::px(768.)));
    ui.window.run_until_parked();
    let scroll = |ui: &mut Switcher, group, delta, control| {
        let report = crowbar_ui::assert_window_tree(&mut ui.window);
        let scale = ui.window.update(|w, _| w.scale_factor());
        assert!(report.find(Role::RadioGroup, group).is_some());
        let position = cards(&report)[0].center_logical(scale).unwrap();
        ui.window.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., delta)),
            modifiers: gpui::Modifiers {
                control,
                ..Default::default()
            },
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        ui.window.run_until_parked();
        ui.window.executor().advance_clock(Duration::from_millis(100));
        ui.window.run_until_parked();
    };
    scroll(&mut ui, "Themes", -0.5, false);
    scroll(&mut ui, "Themes", -1., true);
    scroll(&mut ui, "Themes", -0.5, false);
    assert!(ui.trials().is_empty());
    scroll(&mut ui, "Themes", -0.5, false);
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["id"], "nullkeel-light");
    ui.observe(1);
    ui.keys("down");
    scroll(&mut ui, "Wallpapers", -1., false);
    assert_eq!(ui.trials().len(), 2);
    assert_eq!(ui.trials()[1]["background"], nullkeel_light().backgrounds[1]);
    ui.keys("escape");
    assert!(ui.calls("apply_theme").is_empty());
}

#[gpui::test]
fn the_switcher_leaves_the_desktop_visible_and_only_offers_relevant_actions(cx: &mut TestAppContext) {
    use gpui::{Role, px, size};
    let mut ui = Switcher::open(false, cx);
    ui.window.simulate_resize(size(px(1440.), px(900.)));
    ui.window.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    let panel = report
        .find(Role::Dialog, "Quick Theme Switcher")
        .unwrap()
        .bounds
        .unwrap();
    let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
    assert!(panel.y0 > 540. * scale, "{panel:?}");
    assert!(panel.y1 <= 888. * scale, "{panel:?}");
    let first = cards(&report)[0].bounds.unwrap();
    assert!((first.x0 - panel.x0) < 60. * scale, "{first:?} {panel:?}");
    for hidden in ["Keep", "Create theme…", "Favorite", "Next theme", "Next wallpaper"] {
        assert!(report.find(Role::Button, hidden).is_none(), "{hidden}");
    }
    assert!(report.find(Role::RadioGroup, "Wallpapers").is_none());
    ui.keys("down");
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(report.find(Role::RadioGroup, "Wallpapers").is_some());
    assert!(report.find(Role::RadioGroup, "Themes").is_none());
    ui.keys("up");
    ui.click_button("Theme options");
    let report = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(report.find(Role::Button, "Create theme…").is_some());
    ui.keys("escape");
    assert!(
        crowbar_ui::assert_window_tree(&mut ui.window)
            .find(Role::Button, "Create theme…")
            .is_none()
    );
    ui.keys("escape");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn theme_cards_show_the_saved_desktop_style(cx: &mut TestAppContext) {
    use crowbar_theme::style::Style;
    use gpui::{px, size};

    let mut ui = Switcher::open(false, cx);
    ui.model.update(&mut ui.window, |model, cx| {
        model.themes.as_mut().unwrap().active.visuals.style = Style::Soft;
        cx.refresh_windows();
    });
    ui.window.simulate_resize(size(px(800.), px(640.)));
    ui.window.run_until_parked();
    ui.window.update(|w, _| {
        let scale = w.scale_factor();
        let samples = w
            .painted_quads()
            .into_iter()
            .filter(|q| {
                q.bounds.size == size(px(78.), px(42.)).scale(scale)
                    && (q.corner_radii.top_left.0 - 7. * scale).abs() < 0.01
            })
            .map(|q| q.bounds.left().0.to_bits())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(samples.len(), 3);
    });
    assert!(ui.trials().is_empty());
}
