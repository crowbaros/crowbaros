// SPDX-License-Identifier: MIT

use super::{LauncherClient, SwitcherControl, ThemeSwitcher, toggle};
use crate::{tests::test_model, theme::ThemeCatalog, theme_catalog};
use gpui::TestAppContext;

fn open_switcher(
    client: LauncherClient,
    pin: Option<crowbar_theme::wallpaper::Origin>,
    cx: &mut TestAppContext,
) -> gpui::VisualTestContext {
    let model = test_model(client, cx);
    let design = crowbar_theme::builtin::nullkeel_dark();
    let saved = crate::theme::Appearance {
        trial_sequence: None,
        requires_receipt: false,
        revision: 3,
        preferences: Default::default(),
        catalog: ThemeCatalog {
            active: {
                let mut active = crowbar_theme::ActiveTheme::fallback();
                active.wallpaper.keep = pin.is_some();
                active
            },
            active_in_catalog: true,
            themes: vec![design],
            shipped_backgrounds: vec![],
            original_family: None,
            lock_original_family: None,
        },
        wallpaper: pin.map(|origin| crowbar_theme::wallpaper::Info {
            revision: "ab".repeat(16),
            width: 3,
            height: 1,
            origin,
            reduced_from: None,
        }),
        lock_wallpaper: None,
    };
    cx.update(|cx| {
        crate::apply_appearance(
            &model,
            theme_catalog::Update {
                saved,
                image: None,
                lock_image: None,
            },
            cx,
        );
        toggle(model.clone(), cx);
    });
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
    gpui::VisualTestContext::from_window(*handle, cx)
}

#[gpui::test]
fn quick_themes_replaces_the_dock_until_dismissal(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let (dock, window) = cx.add_window_view(|_, _| crate::chrome::Dock::new(model.clone(), crate::ui::DOCK_WIDTH));
    window.run_until_parked();
    let at = window.update(|w, _| gpui::point(w.viewport_size().width / 2., w.viewport_size().height - gpui::px(24.)));
    window.simulate_mouse_move(at, None, Default::default());
    window.run_until_parked();
    window.update(|w, cx| {
        assert!(!w.painted_quads().is_empty());
        assert!(dock.read(cx).hovered.is_some());
        toggle(model.clone(), cx);
    });
    window.run_until_parked();
    window.update(|w, cx| {
        assert!(w.painted_quads().is_empty());
        assert!(dock.read(cx).hovered.is_none());
    });
    window.update(|_, cx| toggle(model, cx));
    window.run_until_parked();
    window.update(|w, _| assert!(!w.painted_quads().is_empty()));
}

#[gpui::test]
fn background_shortcut_focuses_the_saved_picture_or_the_pinned_choice(cx: &mut TestAppContext) {
    use crowbar_theme::wallpaper::Origin;

    for (pin, control) in [
        (None, SwitcherControl::Background("nightwatch.png".into())),
        (Some(Origin::Personal), SwitcherControl::Follow),
        (Some(Origin::Ambiguous), SwitcherControl::Follow),
    ] {
        let model = test_model(LauncherClient::default(), cx);
        let mut current = theme_catalog::fallback(false, None);
        current.saved.catalog.active_in_catalog = true;
        current.saved.catalog.themes = vec![crowbar_theme::builtin::nullkeel_dark()];
        current.saved.catalog.active.background = Some("nightwatch.png".into());
        current.saved.catalog.active.builtin_wallpaper = crate::theme::Wallpaper::Nightwatch;
        current.saved.catalog.shipped_backgrounds = vec!["nightwatch.png".into()];
        current.saved.catalog.active.wallpaper.keep = pin.is_some();
        current.saved.wallpaper = pin.map(|origin| crowbar_theme::wallpaper::Info {
            revision: "ab".repeat(16),
            width: 3,
            height: 1,
            origin,
            reduced_from: None,
        });
        cx.update(|cx| {
            crate::apply_appearance(&model, current, cx);
            crate::handle_events(&model, vec![crate::Event::BackgroundSwitcher], cx);
        });
        cx.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        cx.update(|cx| {
            handle
                .update(cx, |view, window, _| {
                    assert!(view.controls.get(&control).unwrap().is_focused(window));
                })
                .unwrap();
            crate::handle_events(&model, vec![crate::Event::ThemeSwitcher], cx);
            assert!(model.read(cx).popover::<ThemeSwitcher>().is_none());
        });
    }
}

#[gpui::test]
fn a_kept_wallpaper_is_on_every_card_whether_it_has_saved_pixels_or_not(cx: &mut TestAppContext) {
    use crate::{theme::Wallpaper, ui::asset};
    use crowbar_theme::wallpaper::{Plain, PlainWallpaper};
    for (plain, builtin) in [
        (None, Wallpaper::Nightwatch),
        (None, Wallpaper::SignalFeather),
        (Some(Plain::Solid), Wallpaper::Nightwatch),
    ] {
        let model = test_model(LauncherClient::default(), cx);
        let mut current = theme_catalog::fallback(false, None);
        current.saved.revision = 3;
        current.saved.catalog.active_in_catalog = true;
        current.saved.catalog.themes = vec![
            crowbar_theme::builtin::nullkeel_dark(),
            crowbar_theme::builtin::nullkeel_light(),
            crowbar_theme::builtin::nord(),
        ];
        let active = &mut current.saved.catalog.active;
        active.builtin_wallpaper = builtin;
        active.wallpaper.keep = true;
        active.wallpaper.plain = plain.map(|kind| PlainWallpaper { kind, kept: None });
        cx.update(|cx| {
            crate::apply_appearance(&model, current, cx);
            toggle(model.clone(), cx);
        });
        cx.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        let source = asset(builtin.asset_name()).into();
        let art = cx.update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&source));
        let shown = handle.read_with(cx, |view, _| view.pictures.saved.clone()).unwrap();
        if plain.is_none() {
            assert_eq!(shown.unwrap().id, art.unwrap().unwrap().id, "{builtin:?}");
        } else {
            assert!(shown.is_none());
        }
        let mut window = gpui::VisualTestContext::from_window(*handle, cx);
        window.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        window.run_until_parked();
        assert_eq!(window.debug_bounds("Sample picture").is_some(), plain.is_none());
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn pinned_pictures_hide_replacement_controls_even_when_the_pixels_are_unavailable(cx: &mut TestAppContext) {
    use crowbar_theme::wallpaper::Origin;
    for origin in [Origin::Personal, Origin::Ambiguous] {
        let mut window = open_switcher(LauncherClient::default(), Some(origin), cx);
        window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            let controls = &view.read(cx).controls;
            assert!(controls.get(&SwitcherControl::Theme("nullkeel-dark".into())).is_some());
            assert!(
                controls
                    .get(&SwitcherControl::Background("nightwatch.png".into()))
                    .is_none()
            );
            assert!(controls.get(&SwitcherControl::NextBackground).is_none());
            assert!(controls.get(&SwitcherControl::Follow).is_some());
            w.remove_window();
        });
    }
}

#[gpui::test]
fn recovery_switcher_only_offers_backgrounds_for_a_verified_design(cx: &mut TestAppContext) {
    for (verified, local) in [(true, false), (false, false), (true, true)] {
        let model = test_model(LauncherClient::default(), cx);
        let catalog: ThemeCatalog = serde_json::from_value(serde_json::json!({
            "active": crowbar_theme::ActiveTheme::fallback(),
            "themes":[crowbar_theme::builtin::nullkeel_dark()],
            "active_in_catalog": verified
        }))
        .unwrap();
        model.update(cx, |m, _| {
            m.themes = Some(if local {
                theme_catalog::fallback(true, Some(&catalog)).saved.catalog
            } else {
                catalog
            });
        });
        cx.update(|cx| toggle(model.clone(), cx));
        cx.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        cx.update(|cx| {
            handle
                .update(cx, |view, _, _| {
                    assert!(
                        view.controls
                            .get(&SwitcherControl::Theme("nullkeel-dark".into()))
                            .is_some()
                    );
                    assert_eq!(
                        view.controls.get(&SwitcherControl::Wallpapers).is_some(),
                        verified && !local
                    );
                })
                .unwrap();
        });
        cx.update(|cx| toggle(model.clone(), cx));
    }
}

#[gpui::test]
fn neither_focus_nor_a_matching_filename_marks_an_unverified_selection(cx: &mut TestAppContext) {
    for (verified, pixels) in [(false, false), (true, false), (true, true)] {
        let model = test_model(LauncherClient::default(), cx);
        let mut current = theme_catalog::fallback(false, None);
        current.saved.catalog.active_in_catalog = verified;
        current.saved.catalog.themes = vec![crowbar_theme::builtin::nullkeel_dark()];
        current.saved.catalog.active.background = Some("signal-feather.png".into());
        current.saved.catalog.shipped_backgrounds.clear();
        if pixels {
            current.saved.catalog.active.background_revision = Some("cc".repeat(16));
            current.saved.wallpaper = Some(crowbar_theme::wallpaper::Info {
                revision: "ab".repeat(16),
                width: 1,
                height: 1,
                origin: crowbar_theme::wallpaper::Origin::Bundled,
                reduced_from: None,
            });
        }
        cx.update(|cx| {
            crate::apply_appearance(&model, current, cx);
            toggle(model.clone(), cx);
        });
        cx.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        let mut window = gpui::VisualTestContext::from_window(*handle, cx);
        let report = crowbar_ui::assert_window_tree(&mut window);
        let selected = report
            .controls
            .iter()
            .filter(|c| c.role == gpui::Role::RadioButton && c.toggled == Some(gpui::Toggled::True) && c.name != "All")
            .collect::<Vec<_>>();
        assert_eq!(selected.len(), usize::from(verified), "{selected:?}");
        assert!(selected.iter().all(|c| c.name.starts_with("Theme:")));
        cx.update(|cx| toggle(model, cx));
    }
}

#[gpui::test]
fn a_palette_only_switch_shows_kept_pixels_on_the_saved_card_without_selecting_catalog_art(cx: &mut TestAppContext) {
    use crowbar_theme::wallpaper::{Info, Origin};
    let model = test_model(LauncherClient::default(), cx);
    let mut current = theme_catalog::fallback(false, None);
    current.saved.revision = 7;
    current.saved.catalog.active_in_catalog = true;
    current.saved.catalog.themes = vec![crowbar_theme::builtin::nullkeel_dark()];
    let retained = crate::wallpaper::CustomWallpaper {
        info: Info {
            revision: "bc".repeat(16),
            width: 1,
            height: 1,
            origin: Origin::Bundled,
            reduced_from: None,
        },
        original: None,
        rgba: vec![200, 100, 10, 255],
    };
    current.saved.wallpaper = Some(retained.info.clone());
    current.image = retained.into_render_image();
    let kept = current.image.as_ref().unwrap().image.clone();
    cx.update(|cx| {
        crate::apply_appearance(&model, current, cx);
        toggle(model.clone(), cx);
    });
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
    let mut window = gpui::VisualTestContext::from_window(*handle, cx);
    window.simulate_resize(gpui::size(gpui::px(800.), gpui::px(640.)));
    let report = crowbar_ui::assert_window_tree(&mut window);
    let choices = report
        .controls
        .iter()
        .filter(|c| c.role == gpui::Role::RadioButton)
        .collect::<Vec<_>>();
    assert!(
        choices
            .iter()
            .any(|c| c.name.ends_with("· Saved") && c.toggled == Some(gpui::Toggled::True))
    );
    window.simulate_keystrokes("down");
    window.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut window);
    let choices = report
        .controls
        .iter()
        .filter(|c| c.role == gpui::Role::RadioButton)
        .collect::<Vec<_>>();
    assert!(choices.iter().any(|c| c.name.starts_with("Wallpaper:")));
    assert!(
        choices
            .iter()
            .filter(|c| c.name.starts_with("Wallpaper:"))
            .all(|c| c.toggled == Some(gpui::Toggled::False))
    );
    window.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        assert!(w.has_image_atlas_entry(&kept));
    });
}
