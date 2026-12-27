// SPDX-License-Identifier: MIT
use super::{Background, Drawn, background_options, open_backgrounds};
use crate::{launcher_client::LauncherClient, lock, tests::test_model};
use crowbar_theme::{Appearance, builtin::nullkeel};
use gpui::{
    Bounds, DevicePixels, DisplayId, Size, TestAppContext, WindowHandle, WindowKind,
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    point, px, size,
};
use std::{collections::HashMap, time::Duration};

fn backgrounds(cx: &mut TestAppContext) -> HashMap<DisplayId, WindowHandle<Background>> {
    cx.update(|cx| {
        let mut layers = HashMap::new();
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Background>()) {
            let display = handle
                .update(cx, |background, window, cx| {
                    let target = window.display(cx).unwrap().id();
                    assert_eq!(target, background.display_id);
                    target
                })
                .unwrap();
            assert!(layers.insert(display, handle).is_none(), "duplicate on {display:?}");
        }
        layers
    })
}

fn pixels(width: i32, height: i32) -> Size<DevicePixels> {
    size(DevicePixels(width), DevicePixels(height))
}

#[test]
fn a_wallpaper_stretches_over_its_whole_output_without_taking_focus() {
    let output = DisplayId::new(43);
    let options = background_options(output);
    assert_eq!(options.display_id, Some(output));
    assert!(!options.focus);
    assert_eq!(options.window_bounds.unwrap().get_bounds().size, size(px(0.), px(0.)));
    let WindowKind::LayerShell(layer) = options.kind else {
        panic!("expected a wallpaper layer");
    };
    assert_eq!(layer.namespace, "crowbaros-wallpaper");
    assert_eq!(layer.layer, Layer::Background);
    assert_eq!(
        layer.anchor,
        Anchor::LEFT | Anchor::TOP | Anchor::RIGHT | Anchor::BOTTOM
    );
    assert_eq!(layer.exclusive_zone, Some(px(-1.)));
    assert_eq!(layer.keyboard_interactivity, KeyboardInteractivity::None);
}

#[gpui::test]
fn every_connected_display_starts_with_its_own_wallpaper(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    cx.simulate_display_added(DisplayId::new(17), None);
    cx.update(|cx| open_backgrounds(&model, cx));
    let layers = backgrounds(cx);
    assert_eq!(layers.len(), 2);
    assert!(layers.contains_key(&DisplayId::new(1)));
    assert!(layers.contains_key(&DisplayId::new(17)));
}

#[gpui::test]
fn hotplug_and_reconnect_replace_only_the_departed_wallpaper(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let first = DisplayId::new(1);
    let second = DisplayId::new(39);
    cx.update(|cx| open_backgrounds(&model, cx));
    let initial = backgrounds(cx);
    assert_eq!(initial.len(), 1);
    cx.simulate_display_added(second, None);
    let both = backgrounds(cx);
    assert_eq!(both.len(), 2);
    assert_eq!(both[&first], initial[&first]);
    cx.simulate_display_removed(second);
    assert_eq!(backgrounds(cx), initial);
    cx.simulate_display_added(second, None);
    let reconnected = backgrounds(cx);
    assert_eq!(reconnected.len(), 2);
    assert_ne!(reconnected[&second], both[&second]);
    cx.simulate_display_removed(first);
    assert_eq!(backgrounds(cx), HashMap::from([(second, reconnected[&second])]));
    cx.simulate_display_removed(second);
    assert!(backgrounds(cx).is_empty());
}

#[gpui::test]
fn a_layer_closed_before_disconnect_leaves_no_target_when_the_output_gets_a_new_id(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let first = DisplayId::new(1);
    let old = DisplayId::new(13);
    let new = DisplayId::new(14);
    cx.simulate_display_added(old, None);
    cx.update(|cx| open_backgrounds(&model, cx));
    let initial = backgrounds(cx);
    initial[&old].update(cx, |_, window, _| window.remove_window()).unwrap();
    cx.simulate_display_removed(old);
    assert_eq!(backgrounds(cx), HashMap::from([(first, initial[&first])]));
    cx.simulate_display_added(new, None);
    let current = backgrounds(cx);
    assert_eq!(current.len(), 2);
    assert_eq!(current[&first], initial[&first]);
    assert_ne!(current[&new], initial[&old]);
}

#[gpui::test]
fn no_untargeted_wallpaper_while_waiting_for_an_output(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    cx.simulate_display_removed(DisplayId::new(1));
    cx.update(|cx| open_backgrounds(&model, cx));
    assert!(cx.update(|cx| cx.windows().is_empty()));
    let connected = DisplayId::new(27);
    cx.simulate_display_added(connected, None);
    assert_eq!(backgrounds(cx).len(), 1);
    assert!(backgrounds(cx).contains_key(&connected));
}

#[gpui::test]
fn mixed_scales_keep_the_exact_mode_when_the_configured_viewport_rounds(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let normal = DisplayId::new(1);
    let hidpi = DisplayId::new(7);
    let fractional = DisplayId::new(8);
    cx.simulate_display_added(hidpi, None);
    cx.simulate_display_added(fractional, None);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
    cx.simulate_display_geometry_change(normal, bounds, Some(pixels(1920, 1080)));
    cx.simulate_display_geometry_change(hidpi, bounds, Some(pixels(3840, 2160)));
    cx.simulate_display_geometry_change(
        fractional,
        Bounds::new(point(px(-853.), px(0.)), size(px(1280.), px(720.))),
        Some(pixels(2560, 1440)),
    );
    cx.update(|cx| open_backgrounds(&model, cx));
    let layers = backgrounds(cx);
    let window = layers[&fractional];
    cx.simulate_window_resize(window.into(), size(px(1707.), px(960.)));
    cx.simulate_window_scale_factor_change(window.into(), 1.5);
    window
        .update(cx, |background, window, _| {
            assert_eq!(
                window.bounds().size.to_device_pixels(window.scale_factor()),
                pixels(2561, 1440)
            );
            assert_eq!(background.physical_size, pixels(2560, 1440));
            assert_eq!(
                window.viewport_size().to_device_pixels(window.scale_factor()),
                background.physical_size
            );
        })
        .unwrap();
    cx.read(|cx| {
        assert_eq!(layers[&normal].read(cx).unwrap().physical_size, pixels(1920, 1080));
        assert_eq!(layers[&hidpi].read(cx).unwrap().physical_size, pixels(3840, 2160));
    });
}

#[gpui::test]
fn movement_and_repeated_events_leave_the_wallpaper_still_but_mode_changes_update_it(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let id = DisplayId::new(1);
    let other = DisplayId::new(4);
    cx.simulate_display_added(other, None);
    let bounds = Bounds::new(point(px(-1920.), px(0.)), size(px(1920.), px(1080.)));
    cx.simulate_display_geometry_change(id, bounds, Some(pixels(1920, 1080)));
    cx.update(|cx| open_backgrounds(&model, cx));
    let original = backgrounds(cx);
    let wallpaper = original[&id];
    cx.run_until_parked();
    let wakes = cx.frame_wake_count(wallpaper.into());
    let other_wakes = cx.frame_wake_count(original[&other].into());
    let moved = Bounds::new(point(px(700.), px(-300.)), bounds.size);
    cx.simulate_display_geometry_change(id, moved, Some(pixels(1920, 1080)));
    cx.simulate_display_refresh_interval_change(id, Some(Duration::from_millis(10)));
    cx.simulate_display_geometry_change(id, moved, Some(pixels(1920, 1080)));
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(wallpaper.into()), wakes);
    cx.simulate_display_geometry_change(id, moved, Some(pixels(3840, 2160)));
    assert_eq!(cx.frame_wake_count(wallpaper.into()), wakes + 1);
    assert_eq!(
        wallpaper.read_with(cx, |bg, _| bg.physical_size).unwrap(),
        pixels(3840, 2160)
    );
    let portrait = Bounds::new(moved.origin, size(px(1080.), px(1920.)));
    cx.simulate_display_geometry_change(id, portrait, Some(pixels(2160, 3840)));
    assert_eq!(cx.frame_wake_count(wallpaper.into()), wakes + 2);
    assert_eq!(cx.frame_wake_count(original[&other].into()), other_wakes);
    assert_eq!(
        wallpaper.read_with(cx, |bg, _| bg.physical_size).unwrap(),
        pixels(2160, 3840)
    );
    assert_eq!(backgrounds(cx), original);
}

#[gpui::test]
fn duplicate_and_invalid_outputs_never_get_extra_layers_or_disturb_the_lock(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let first = DisplayId::new(1);
    let second = DisplayId::new(11);
    cx.simulate_display_added(first, None);
    cx.simulate_display_added(second, None);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(800.)));
    cx.simulate_display_geometry_change(second, bounds, None);
    cx.update(|cx| {
        open_backgrounds(&model, cx);
        lock::set_lock_screen(&model, true, cx);
    });
    let lock = model.read_with(cx, |m, _| m.lock.unwrap());
    let initial = backgrounds(cx);
    assert_eq!(initial.len(), 1);
    assert!(initial.contains_key(&first));
    for invalid in [pixels(0, 800), pixels(1280, -1)] {
        cx.simulate_display_geometry_change(second, bounds, Some(invalid));
        assert_eq!(backgrounds(cx), initial);
    }
    cx.simulate_display_geometry_change(second, bounds, Some(pixels(1280, 800)));
    assert_eq!(backgrounds(cx).len(), 2);
    cx.simulate_display_geometry_change(second, bounds, None);
    assert_eq!(backgrounds(cx), initial);
    assert!(cx.read(|cx| cx.windows().contains(&lock)));
}

fn ember(file: &str, revision: &str) -> crate::theme_catalog::Update {
    use crate::{theme::ThemeCatalog, wallpaper::CustomWallpaper};
    use crowbar_protocol::launcher::OriginalArtwork;
    use crowbar_theme::{
        ActiveTheme,
        wallpaper::{Info, Origin},
    };
    let mut active = ActiveTheme::fallback();
    active.theme_id = "ember".into();
    active.background = Some(file.into());
    active.background_revision = Some(revision.into());
    let picture = CustomWallpaper {
        info: Info {
            revision: revision.into(),
            width: 1,
            height: 1,
            origin: Origin::Bundled,
            reduced_from: None,
        },
        original: Some(OriginalArtwork {
            family: "ember".into(),
            theme_id: "ember".into(),
            file: file.into(),
        }),
        rgba: vec![10, 15, 30, 255],
    };
    crate::theme_catalog::Update {
        saved: crate::theme::Appearance {
            trial_sequence: None,
            requires_receipt: false,
            revision: 1,
            preferences: crate::theme::Preferences::default(),
            catalog: ThemeCatalog {
                active_in_catalog: false,
                active,
                themes: Vec::new(),
                shipped_backgrounds: Vec::new(),
                original_family: Some("ember".into()),
            },
            wallpaper: Some(picture.info.clone()),
            lock_wallpaper: None,
        },
        image: picture.into_render_image(),
    }
}

#[gpui::test]
fn the_wallpaper_layers_wait_for_matching_data_then_paint_once_per_native_size(cx: &mut TestAppContext) {
    use crate::{apply_appearance, wallpaper::native::Native};
    use gpui::AppContext;
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.native = Native::default());
    let first = DisplayId::new(1);
    let second = DisplayId::new(12);
    let wide = pixels(112, 48);
    let tall = pixels(45, 80);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(64.), px(36.)));
    cx.simulate_display_added(second, None);
    cx.simulate_display_geometry_change(first, bounds, Some(wide));
    cx.simulate_display_geometry_change(second, bounds, Some(tall));
    cx.update(|cx| open_backgrounds(&model, cx));
    let layers = backgrounds(cx);
    for layer in layers.values() {
        cx.simulate_window_resize((*layer).into(), bounds.size);
    }
    let mut choice = ember("lava-glass.webp", &"a1".repeat(16));
    let mut unverified = choice.clone();
    unverified.saved.catalog.original_family = None;
    cx.update(|cx| apply_appearance(&model, unverified, cx));
    cx.run_until_parked();
    let fallback = model.read_with(cx, |m, _| m.wallpaper.as_ref().unwrap().image.clone());
    assert_eq!(fallback.size(0), pixels(256, 256));
    assert!(model.read_with(cx, |m, _| m.native.image(wide).is_none()));
    cx.update(|cx| apply_appearance(&model, choice.clone(), cx));
    assert!(model.read_with(cx, |m, _| m.native.image(wide).is_none()));
    cx.run_until_parked();
    let image = |cx: &TestAppContext, size| model.read_with(cx, |m, _| m.native.image(size));
    let landscape = image(cx, wide).unwrap();
    let portrait = image(cx, tall).unwrap();
    for (display, expected) in [(first, &landscape), (second, &portrait)] {
        cx.update_window(layers[&display].into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            assert!(window.has_image_atlas_entry(expected));
        })
        .unwrap();
    }
    cx.run_until_parked();
    let wakes = cx.frame_wake_count(layers[&first].into());
    cx.simulate_display_geometry_change(second, bounds, Some(wide));
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(layers[&first].into()), wakes);
    assert!(image(cx, tall).is_none());
    assert!(std::sync::Arc::ptr_eq(&image(cx, wide).unwrap(), &landscape));
    let mut plain = choice.clone();
    plain.saved.catalog.original_family = None;
    cx.update(|cx| apply_appearance(&model, plain, cx));
    assert!(image(cx, wide).is_none());
    cx.update_window(layers[&first].into(), |_, window, _| {
        assert!(!window.has_image_atlas_entry(&landscape));
    })
    .unwrap();
    cx.update(|cx| apply_appearance(&model, choice.clone(), cx));
    cx.run_until_parked();
    assert!(image(cx, wide).is_some());
    let next = ember("open-vein.webp", &"b2".repeat(16));
    choice.saved.catalog = next.saved.catalog.clone();
    cx.update(|cx| apply_appearance(&model, choice, cx));
    cx.run_until_parked();
    assert!(image(cx, wide).is_none());
    cx.update(|cx| apply_appearance(&model, next, cx));
    cx.simulate_display_removed(first);
    cx.simulate_display_removed(second);
    cx.run_until_parked();
    assert!(image(cx, wide).is_none());
    cx.simulate_display_added(second, None);
    cx.simulate_display_geometry_change(second, bounds, Some(tall));
    cx.run_until_parked();
    assert_eq!(image(cx, tall).unwrap().size(0), tall);
}

#[gpui::test]
fn a_same_id_override_drops_the_original_frame_and_keeps_its_picture(cx: &mut TestAppContext) {
    use crate::{apply_appearance, wallpaper::native::Native};
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.native = Native::default());
    let screen = pixels(64, 36);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(64.), px(36.)));
    cx.simulate_display_geometry_change(DisplayId::new(1), bounds, Some(screen));
    cx.update(|cx| open_backgrounds(&model, cx));
    let mut choice = ember("lava-glass.webp", &"a1".repeat(16));
    cx.update(|cx| apply_appearance(&model, choice.clone(), cx));
    cx.run_until_parked();
    let has_frame = |cx: &TestAppContext| model.read_with(cx, |m, _| m.native.image(screen).is_some());
    assert!(has_frame(cx));
    choice.saved.catalog.original_family = None;
    cx.update(|cx| apply_appearance(&model, choice, cx));
    cx.run_until_parked();
    assert!(!has_frame(cx));
    assert!(model.read_with(cx, |m, _| m.wallpaper.is_some()));
}

fn connected_model(cx: &mut TestAppContext) -> gpui::Entity<crate::model::Model> {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.snapshot.connected = true);
    model
}

fn picture(n: u8, tone: Appearance) -> crate::theme_catalog::Update {
    use crowbar_theme::ActiveTheme;
    let mut update = ember("open-vein.webp", &format!("{n:02x}").repeat(16));
    update.saved.catalog.original_family = None;
    update.saved.catalog.active = ActiveTheme::from_theme(&nullkeel(tone), None);
    update.saved.revision = u64::from(n);
    update.saved.preferences.reduced_motion = false;
    update
}

fn draw(layer: WindowHandle<Background>, cx: &mut TestAppContext) -> usize {
    use gpui::AppContext;
    cx.update_window(layer.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx)
    })
    .unwrap()
}

fn displayed(layer: WindowHandle<Background>, image: &gpui::RenderImage, cx: &mut TestAppContext) -> bool {
    use gpui::AppContext;
    cx.update_window(layer.into(), |_, window, _| window.has_image_atlas_entry(image))
        .unwrap()
}

#[gpui::test]
fn settled_choices_fade_the_picture_with_one_readable_palette_and_then_sleep(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme::Palette};
    let model = connected_model(cx);
    let first = picture(1, Appearance::Dark);
    let before = first.image.as_ref().unwrap().image.clone();
    cx.update(|cx| {
        apply_appearance(&model, first, cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &before, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    let next = picture(2, Appearance::Light);
    let after = next.image.as_ref().unwrap().image.clone();
    let light = Palette::from_colors(&next.saved.catalog.active.colors);
    cx.update(|cx| apply_appearance(&model, next, cx));
    for _ in 0..5 {
        cx.executor().advance_clock(Duration::from_millis(40));
        assert_eq!(draw(layer, cx), 1);
        assert!(displayed(layer, &before, cx));
        assert!(displayed(layer, &after, cx));
        assert_eq!(model.read_with(cx, |m, _| m.palette().ui), light.ui);
        assert!(crowbar_theme::contrast_ratio(light.text, light.surface) >= 4.5);
    }
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(!displayed(layer, &before, cx));
    assert!(draw(layer, cx) <= 1);
    assert_eq!(draw(layer, cx), 0);
    assert!(!displayed(layer, &before, cx));
    assert!(displayed(layer, &after, cx));
    cx.run_until_parked();
    let wakes = cx.frame_wake_count(layer.into());
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(layer.into()), wakes);
}

fn moving_desktop(cx: &mut TestAppContext) -> (gpui::Entity<crate::model::Model>, WindowHandle<Background>) {
    let model = connected_model(cx);
    cx.update(|cx| {
        crate::apply_appearance(&model, picture(1, Appearance::Dark), cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
    assert_eq!(draw(layer, cx), 0);
    cx.executor().advance_clock(Duration::from_secs(1));
    (model, layer)
}

#[gpui::test]
fn a_palette_only_choice_during_a_fade_keeps_just_the_latest_picture(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    let (model, layer) = moving_desktop(cx);
    let old = model.read_with(cx, |m, _| m.wallpaper.as_ref().unwrap().image.clone());
    let mut next = picture(2, Appearance::Light);
    let image = next.image.as_ref().unwrap().image.clone();
    cx.update(|cx| apply_appearance(&model, next.clone(), cx));
    cx.executor().advance_clock(Duration::from_millis(170));
    assert_eq!(draw(layer, cx), 1);
    assert!(displayed(layer, &old, cx));
    next.saved.revision = 3;
    next.saved.catalog.active = crowbar_theme::ActiveTheme::from_theme(&nullkeel(Appearance::Dark), None);
    cx.update(|cx| apply_appearance(&model, next, cx));
    assert!(!displayed(layer, &old, cx));
    assert!(model.read_with(cx, |m, _| m.palette().is_dark()));
    assert!(draw(layer, cx) <= 1);
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &image, cx));
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.update(|cx| apply_appearance(&model, picture(4, Appearance::Light), cx));
    assert_eq!(draw(layer, cx), 0);
    assert!(!displayed(layer, &image, cx));
}

#[gpui::test]
fn a_display_joining_during_a_fade_starts_with_only_the_current_picture(cx: &mut TestAppContext) {
    let (model, first) = moving_desktop(cx);
    let next = picture(2, Appearance::Light);
    let current = next.image.as_ref().unwrap().image.clone();
    cx.update(|cx| crate::apply_appearance(&model, next, cx));
    assert_eq!(draw(first, cx), 1);
    let id = DisplayId::new(28);
    cx.simulate_display_added(id, None);
    let second = backgrounds(cx)[&id];
    cx.simulate_window_resize(second.into(), size(px(80.), px(60.)));
    assert_eq!(draw(second, cx), 0);
    assert!(displayed(second, &current, cx));
    assert_eq!(draw(first, cx), 1);
    let wakes = cx.frame_wake_count(second.into());
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(second.into()), wakes);
}

#[gpui::test]
fn locking_releases_the_outgoing_picture_even_if_unlocked_immediately(cx: &mut TestAppContext) {
    let (model, layer) = moving_desktop(cx);
    let old = model.read_with(cx, |m, _| m.wallpaper.as_ref().unwrap().image.clone());
    cx.update(|cx| crate::apply_appearance(&model, picture(2, Appearance::Light), cx));
    assert_eq!(draw(layer, cx), 1);
    cx.update(|cx| {
        crate::handle_events(&model, vec![crate::Event::Lock(true), crate::Event::Lock(false)], cx);
    });
    assert!(!displayed(layer, &old, cx));
    assert!(draw(layer, cx) <= 1);
    assert_eq!(draw(layer, cx), 0);
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
}

#[gpui::test]
fn the_platform_motion_switch_ends_an_in_progress_fade_permanently(cx: &mut TestAppContext) {
    let (model, layer) = moving_desktop(cx);
    let old = model.read_with(cx, |m, _| m.wallpaper.as_ref().unwrap().image.clone());
    cx.update(|cx| crate::apply_appearance(&model, picture(2, Appearance::Light), cx));
    assert_eq!(draw(layer, cx), 1);
    cx.update(|cx| cx.set_reduce_motion(true));
    draw(layer, cx);
    cx.run_until_parked();
    assert!(!displayed(layer, &old, cx));
    cx.update(|cx| cx.set_reduce_motion(false));
    assert_eq!(draw(layer, cx), 0);
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
}

#[gpui::test]
fn unsupported_layers_never_join_or_restart_an_existing_fade(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    let (model, first) = moving_desktop(cx);
    let second_id = DisplayId::new(84);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(80.), px(60.)));
    let unavailable = pixels(100_000, 60);
    let normal = first.read_with(cx, |bg, _| bg.physical_size).unwrap();
    cx.simulate_display_added(second_id, None);
    cx.simulate_display_geometry_change(second_id, bounds, Some(unavailable));
    let second = backgrounds(cx)[&second_id];
    cx.simulate_window_resize(second.into(), bounds.size);
    let next = picture(2, Appearance::Light);
    let visible = next.image.as_ref().unwrap().image.clone();
    cx.update(|cx| apply_appearance(&model, next, cx));
    assert_eq!(draw(first, cx), 1);
    assert_eq!(draw(second, cx), 0);
    assert!(displayed(second, &visible, cx));
    cx.simulate_display_geometry_change(DisplayId::new(1), bounds, Some(unavailable));
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
    assert!(draw(first, cx) <= 1);
    cx.simulate_display_geometry_change(DisplayId::new(1), bounds, Some(normal));
    assert_eq!(draw(first, cx), 0);
    assert!(displayed(first, &visible, cx));
    cx.simulate_display_removed(DisplayId::new(1));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|cx| apply_appearance(&model, picture(3, Appearance::Dark), cx));
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
    assert_eq!(draw(second, cx), 0);
}

#[gpui::test]
fn rapid_choices_and_cancel_drop_every_previous_picture_without_a_late_wake(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    let (model, layer) = moving_desktop(cx);
    let saved = picture(1, Appearance::Dark);
    let mut previous: Vec<std::sync::Arc<gpui::RenderImage>> = Vec::new();
    for (n, theme) in [(2, Appearance::Light), (3, Appearance::Dark), (4, Appearance::Light)] {
        let mut trial = picture(n, theme);
        trial.saved.revision = 1;
        trial.saved.trial_sequence = Some(u64::from(n));
        let latest = trial.image.as_ref().unwrap().image.clone();
        cx.update(|cx| apply_appearance(&model, trial, cx));
        draw(layer, cx);
        assert!(displayed(layer, &latest, cx));
        assert_eq!(model.read_with(cx, |m, _| m.motion.fading.is_some()), n == 2);
        if n > 2 {
            assert_eq!(draw(layer, cx), 0);
            for old in &previous {
                assert!(!displayed(layer, old, cx));
            }
        }
        previous.push(latest);
        cx.executor().advance_clock(Duration::from_millis(50));
    }
    cx.executor().advance_clock(Duration::from_millis(300));
    let mut final_trial = picture(5, Appearance::Light);
    final_trial.saved.revision = 1;
    final_trial.saved.trial_sequence = Some(5);
    previous.push(final_trial.image.as_ref().unwrap().image.clone());
    cx.update(|cx| apply_appearance(&model, final_trial, cx));
    assert_eq!(draw(layer, cx), 1);
    cx.executor().advance_clock(Duration::from_millis(60));
    let restored = saved.image.as_ref().unwrap().image.clone();
    cx.update(|cx| apply_appearance(&model, saved, cx));
    draw(layer, cx);
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &restored, cx));
    for old in &previous {
        assert!(!displayed(layer, old, cx));
    }
    assert!(model.read_with(cx, |m, _| m.trial_sequence.is_none() && m.palette().is_dark()));
    cx.run_until_parked();
    let wakes = cx.frame_wake_count(layer.into());
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(layer.into()), wakes);
}

#[gpui::test]
fn reduced_motion_and_missing_pixels_apply_immediately(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    let (model, layer) = moving_desktop(cx);
    let mut trial = picture(2, Appearance::Light);
    cx.update(|cx| apply_appearance(&model, trial.clone(), cx));
    assert_eq!(draw(layer, cx), 1);
    trial.saved.preferences.reduced_motion = true;
    cx.update(|cx| apply_appearance(&model, trial, cx));
    draw(layer, cx);
    assert_eq!(draw(layer, cx), 0);
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
    let immediate = |next, cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update(|cx| apply_appearance(&model, next, cx));
        assert_eq!(draw(layer, cx), 0);
        assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
    };
    let mut reduced = picture(3, Appearance::Dark);
    reduced.saved.preferences.reduced_motion = true;
    immediate(reduced, cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    immediate(picture(4, Appearance::Light), cx);
    cx.update(|cx| cx.set_reduce_motion(false));
    let mut missing = picture(8, Appearance::Light);
    missing.image = None;
    immediate(missing, cx);
    immediate(picture(9, Appearance::Light), cx);
    immediate(crate::theme_catalog::fallback(false, None), cx);
}

#[gpui::test]
fn native_artwork_releases_the_previous_frame_before_resuming_at_output_size(cx: &mut TestAppContext) {
    use crate::{apply_appearance, wallpaper::native::Native};
    let model = connected_model(cx);
    model.update(cx, |m, _| m.native = Native::default());
    let id = DisplayId::new(1);
    let size = pixels(144, 90);
    let bounds = Bounds::new(point(px(0.), px(0.)), gpui::size(px(144.), px(90.)));
    cx.simulate_display_geometry_change(id, bounds, Some(size));
    let mut first = ember("lava-glass.webp", &"a1".repeat(16));
    first.saved.preferences.reduced_motion = false;
    cx.update(|cx| {
        apply_appearance(&model, first, cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&id];
    cx.simulate_window_resize(layer.into(), bounds.size);
    cx.run_until_parked();
    let native = |cx: &TestAppContext| model.read_with(cx, |m, _| m.native.image(size));
    let original = native(cx).unwrap();
    assert!(
        original
            .as_bytes(0)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == u8::MAX)
    );
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &original, cx));
    let mut next = ember("open-vein.webp", &"b2".repeat(16));
    next.saved.preferences.reduced_motion = false;
    next.saved.revision = 2;
    let ordinary = next.image.as_ref().unwrap().image.clone();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|cx| apply_appearance(&model, next, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(120));
    assert_eq!(draw(layer, cx), 1);
    assert!(native(cx).is_none());
    assert!(displayed(layer, &original, cx));
    assert!(displayed(layer, &ordinary, cx));
    cx.executor().advance_clock(Duration::from_millis(120));
    cx.run_until_parked();
    assert!(!displayed(layer, &original, cx));
    let finished = native(cx).unwrap();
    assert_ne!(finished.as_bytes(0), original.as_bytes(0));
    draw(layer, cx);
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &finished, cx));
    assert!(!displayed(layer, &original, cx));
}

#[gpui::test]
fn nightwatch_fades_the_exposed_ground_only_to_the_left_of_its_artwork(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme::Wallpaper, theme_catalog};
    let model = connected_model(cx);
    let id = DisplayId::new(1);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(320.), px(90.)));
    cx.simulate_display_geometry_change(id, bounds, Some(pixels(320, 90)));
    let mut night = theme_catalog::fallback(false, None);
    night.saved.revision = 1;
    night.saved.catalog.active.builtin_wallpaper = Wallpaper::Nightwatch;
    cx.update(|cx| {
        apply_appearance(&model, night, cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&id];
    cx.simulate_window_resize(layer.into(), bounds.size);
    cx.run_until_parked();
    assert_eq!(draw(layer, cx), 0);
    let ready = cx.update(|cx| super::builtin(Wallpaper::Nightwatch, cx)).unwrap();
    assert!(displayed(layer, &ready, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|cx| apply_appearance(&model, picture(2, Appearance::Light), cx));
    cx.executor().advance_clock(Duration::from_millis(120));
    assert_eq!(draw(layer, cx), 1);
    layer
        .update(cx, |_, w, _| {
            let ground = gpui::Hsla::from(gpui::rgb(lock::LOCK_GROUND)).opacity(0.5);
            let quads = w.painted_quads();
            let edge = quads.iter().find(|q| q.background.as_solid() == Some(ground)).unwrap();
            assert_eq!(edge.bounds.origin.x.0, 0.);
            assert_eq!(edge.bounds.size.height.0, 90.);
            assert_eq!(edge.bounds.size.width.0, 160.);
        })
        .unwrap();
}

#[gpui::test]
fn unavailable_art_ends_a_fade_even_when_the_fallback_picture_is_already_current(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme_catalog};
    let (model, layer) = moving_desktop(cx);
    let old = model.read_with(cx, |m, _| m.wallpaper.as_ref().unwrap().image.clone());
    let mut builtin = theme_catalog::fallback(false, None);
    builtin.saved.revision = 2;
    let wallpaper = builtin.saved.catalog.active.builtin_wallpaper;
    cx.update(|cx| super::builtin(wallpaper, cx));
    cx.run_until_parked();
    let ready = cx.update(|cx| super::builtin(wallpaper, cx)).unwrap();
    cx.update(|cx| apply_appearance(&model, builtin.clone(), cx));
    assert_eq!(draw(layer, cx), 1);
    assert!(displayed(layer, &ready, cx));
    builtin.saved.revision = 3;
    builtin.saved.wallpaper = picture(3, Appearance::Dark).saved.wallpaper;
    cx.update(|cx| apply_appearance(&model, builtin, cx));
    assert!(!displayed(layer, &old, cx));
    draw(layer, cx);
    assert_eq!(draw(layer, cx), 0);
}

#[gpui::test]
fn the_last_picture_is_released_on_a_disconnected_or_locked_snapshot(cx: &mut TestAppContext) {
    use crate::{Event, compositor::Snapshot, handle_events};
    for snapshot in [
        Snapshot::default(),
        Snapshot {
            connected: true,
            locked: true,
            ..Snapshot::default()
        },
    ] {
        let (model, layer) = moving_desktop(cx);
        cx.update(|cx| crate::apply_appearance(&model, picture(2, Appearance::Light), cx));
        assert_eq!(draw(layer, cx), 1);
        cx.update(|cx| {
            handle_events(&model, vec![Event::Snapshot(snapshot)], cx);
        });
        assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update(|cx| crate::apply_appearance(&model, picture(3, Appearance::Dark), cx));
        assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
        draw(layer, cx);
        assert_eq!(draw(layer, cx), 0);
        let reconnected = Snapshot {
            connected: true,
            ..Snapshot::default()
        };
        cx.update(|cx| handle_events(&model, vec![Event::Snapshot(reconnected)], cx));
        assert_eq!(draw(layer, cx), 0);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update(|cx| crate::apply_appearance(&model, picture(4, Appearance::Light), cx));
        assert_eq!(draw(layer, cx), 1);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        layer.update(cx, |_, w, _| w.remove_window()).unwrap();
    }
}

#[gpui::test]
fn a_transparent_png_cannot_reveal_the_next_picture_through_a_fade(cx: &mut TestAppContext) {
    use crate::{apply_appearance, wallpaper::CustomWallpaper};
    use crowbar_theme::{images, wallpaper::Origin};
    let (model, layer) = moving_desktop(cx);
    for (n, alpha) in [(2, 0), (4, 128), (6, 254), (8, 255)] {
        let mut source = image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]));
        source.get_pixel_mut(1, 0)[3] = alpha;
        let mut png = std::io::Cursor::new(Vec::new());
        source.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let rgba = images::wallpaper_pixels(png.into_inner()).unwrap();
        assert_eq!(rgba, source);
        let mut photo = picture(n, Appearance::Dark);
        let info = photo.saved.wallpaper.as_mut().unwrap();
        info.width = 2;
        info.origin = Origin::Personal;
        photo.image = CustomWallpaper {
            info: info.clone(),
            original: None,
            rgba: rgba.into_raw(),
        }
        .into_render_image();
        let old = photo.image.as_ref().unwrap().image.clone();
        cx.update(|cx| apply_appearance(&model, photo, cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        draw(layer, cx);
        assert!(displayed(layer, &old, cx));
        let next = picture(n + 1, Appearance::Light);
        let current = next.image.as_ref().unwrap().image.clone();
        cx.update(|cx| apply_appearance(&model, next, cx));
        let opaque = alpha == 255;
        assert_eq!(model.read_with(cx, |m, _| m.motion.fading.is_some()), opaque);
        assert_eq!(draw(layer, cx), usize::from(opaque));
        assert_eq!(displayed(layer, &old, cx), opaque);
        assert!(displayed(layer, &current, cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn decoding_an_earlier_builtin_after_replacement_never_paints_it_over_the_new_picture(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme_catalog, ui::asset};
    let model = connected_model(cx);
    let mut first = theme_catalog::fallback(false, None);
    first.saved.revision = 1;
    let resource = asset(first.saved.catalog.active.builtin_wallpaper.asset_name()).into();
    cx.update(|cx| apply_appearance(&model, first, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|cx| open_backgrounds(&model, cx));
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
    draw(layer, cx);
    assert!(
        cx.update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&resource))
            .is_none()
    );
    let next = picture(2, Appearance::Light);
    let latest = next.image.as_ref().unwrap().image.clone();
    cx.update(|cx| apply_appearance(&model, next, cx));
    cx.run_until_parked();
    let late = cx
        .update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&resource))
        .unwrap()
        .unwrap();
    let requested = draw(layer, cx);
    assert!(displayed(layer, &latest, cx));
    assert!(!displayed(layer, &late, cx));
    assert_eq!(requested, 0);
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
}

#[gpui::test]
fn a_cold_builtin_target_never_fades_toward_a_blank_layer(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme_catalog, ui::asset};
    let (model, layer) = moving_desktop(cx);
    let mut next = theme_catalog::fallback(false, None);
    next.saved.revision = 2;
    let resource = asset(next.saved.catalog.active.builtin_wallpaper.asset_name()).into();
    assert!(!cx.read(|cx| cx.has_asset::<gpui::ImgResourceLoader>(&resource)));
    cx.update(|cx| apply_appearance(&model, next, cx));
    assert_eq!(draw(layer, cx), 0);
    cx.run_until_parked();
    let ready = cx
        .update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&resource))
        .unwrap()
        .unwrap();
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &ready, cx));
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
}

#[gpui::test]
fn a_builtin_ready_between_draws_cannot_first_appear_during_a_fade(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme_catalog, ui::asset};
    let (model, layer) = moving_desktop(cx);
    let mut first = theme_catalog::fallback(true, None);
    first.saved.revision = 2;
    let resource = asset(first.saved.catalog.active.builtin_wallpaper.asset_name()).into();
    cx.update(|cx| {
        apply_appearance(&model, first, cx);
        assert!(cx.fetch_asset::<gpui::ImgResourceLoader>(&resource).is_none());
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let ready = cx
        .update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&resource))
        .unwrap()
        .unwrap();
    assert!(!displayed(layer, &ready, cx), "no draw between the two updates");
    cx.update(|cx| apply_appearance(&model, picture(3, Appearance::Light), cx));
    let requested = draw(layer, cx);
    assert!(!displayed(layer, &ready, cx), "the fade introduced an unseen picture");
    assert_eq!(requested, 0);
}

#[gpui::test]
fn only_the_display_that_drew_the_decoded_picture_fades_it_out(cx: &mut TestAppContext) {
    use crate::{apply_appearance, theme_catalog, ui::asset};
    let (model, first) = moving_desktop(cx);
    let id = DisplayId::new(28);
    cx.simulate_display_added(id, None);
    let second = backgrounds(cx)[&id];
    cx.simulate_window_resize(second.into(), size(px(80.), px(60.)));
    assert_eq!(draw(second, cx), 0);
    let mut builtin = theme_catalog::fallback(true, None);
    builtin.saved.revision = 2;
    let resource = asset(builtin.saved.catalog.active.builtin_wallpaper.asset_name()).into();
    cx.update(|cx| {
        apply_appearance(&model, builtin, cx);
        assert!(cx.fetch_asset::<gpui::ImgResourceLoader>(&resource).is_none());
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let ready = cx
        .update(|cx| cx.fetch_asset::<gpui::ImgResourceLoader>(&resource))
        .unwrap()
        .unwrap();
    assert_eq!(draw(first, cx), 0);
    assert!(displayed(first, &ready, cx));
    assert!(!displayed(second, &ready, cx));
    let next = picture(3, Appearance::Light);
    let current = next.image.as_ref().unwrap().image.clone();
    cx.update(|cx| apply_appearance(&model, next, cx));
    assert_eq!(draw(first, cx), 1);
    assert_eq!(draw(second, cx), 0);
    assert!(displayed(first, &current, cx));
    assert!(displayed(second, &current, cx));
    assert!(!displayed(second, &ready, cx));
}

#[gpui::test]
fn a_replaced_preview_only_stays_on_the_display_that_already_drew_it(cx: &mut TestAppContext) {
    use crate::{apply_appearance, install_appearance, theme_catalog::Recovery};
    let model = connected_model(cx);
    let gate = Recovery::default();
    let original = picture(1, Appearance::Dark);
    let saved = original.image.as_ref().unwrap().image.clone();
    let extra = DisplayId::new(29);
    cx.simulate_display_added(extra, None);
    cx.update(|cx| {
        install_appearance(&model, gate.clone(), cx);
        apply_appearance(&model, original, cx);
        open_backgrounds(&model, cx);
    });
    let layers = backgrounds(cx);
    let first = layers[&DisplayId::new(1)];
    let second = layers[&extra];
    for layer in [first, second] {
        cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
        assert_eq!(draw(layer, cx), 0);
    }
    let preview = |sequence: u8| {
        let mut update = picture(sequence + 1, Appearance::Light);
        update.saved.revision = 1;
        update.saved.trial_sequence = Some(u64::from(sequence));
        update.saved.requires_receipt = true;
        update.saved.preferences.reduced_motion = true;
        update
    };
    let live = gate.preview();
    live.recorder().record(1);
    let earlier = preview(1);
    let old = earlier.image.as_ref().unwrap().image.clone();
    assert!(cx.update(|cx| apply_appearance(&model, earlier, cx)));
    assert_eq!(draw(first, cx), 0);
    assert!(displayed(first, &old, cx));
    assert!(!displayed(second, &old, cx));

    let replacement = gate.preview();
    replacement.recorder().record(2);
    assert!(!live.current());
    for layer in [first, second] {
        assert_eq!(draw(layer, cx), 0);
    }
    assert_eq!(
        first.read_with(cx, |layer, _| layer.shown).unwrap(),
        Some(Drawn::Image(old.id))
    );
    assert_eq!(
        second.read_with(cx, |layer, _| layer.shown).unwrap(),
        Some(Drawn::Image(saved.id))
    );
    assert!(!displayed(second, &old, cx));
    assert!(displayed(second, &saved, cx));

    let next = preview(2);
    let current = next.image.as_ref().unwrap().image.clone();
    assert!(cx.update(|cx| apply_appearance(&model, next, cx)));
    for layer in [first, second] {
        assert_eq!(draw(layer, cx), 0);
        assert!(displayed(layer, &current, cx));
        assert!(!displayed(layer, &old, cx));
        assert!(!displayed(layer, &saved, cx));
    }
}

#[gpui::test]
fn a_replaced_preview_cannot_animate_an_undrawn_builtin_after_decoding(cx: &mut TestAppContext) {
    use crate::{apply_appearance, install_appearance, theme_catalog};
    let model = connected_model(cx);
    let gate = theme_catalog::Recovery::default();
    let original = picture(1, Appearance::Dark);
    let saved = original.image.as_ref().unwrap().image.clone();
    let mut earlier = theme_catalog::fallback(false, None);
    let wallpaper = earlier.saved.catalog.active.builtin_wallpaper;
    earlier.saved.revision = 1;
    earlier.saved.trial_sequence = Some(1);
    earlier.saved.requires_receipt = true;
    cx.update(|cx| {
        install_appearance(&model, gate.clone(), cx);
        apply_appearance(&model, original, cx);
        open_backgrounds(&model, cx);
        super::builtin(wallpaper, cx);
    });
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let decoded = cx.update(|cx| super::builtin(wallpaper, cx)).unwrap();
    assert_eq!(draw(layer, cx), 0);
    let live = gate.preview();
    live.recorder().record(1);
    assert!(cx.update(|cx| apply_appearance(&model, earlier, cx)));
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_some()));
    let replacement = gate.preview();
    replacement.recorder().record(2);
    cx.executor().advance_clock(Duration::from_millis(120));
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &saved, cx));
    assert!(!displayed(layer, &decoded, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &saved, cx));
    assert!(!displayed(layer, &decoded, cx));
}

#[gpui::test]
fn a_replaced_preview_cannot_swap_in_a_late_native_frame(cx: &mut TestAppContext) {
    use crate::{apply_appearance, install_appearance, theme_catalog::Recovery, wallpaper::native::Native};
    let model = connected_model(cx);
    model.update(cx, |m, _| m.native = Native::default());
    let gate = Recovery::default();
    let id = DisplayId::new(1);
    let screen = pixels(144, 90);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(144.), px(90.)));
    cx.simulate_display_geometry_change(id, bounds, Some(screen));
    cx.update(|cx| {
        install_appearance(&model, gate.clone(), cx);
        apply_appearance(&model, picture(1, Appearance::Dark), cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&id];
    cx.simulate_window_resize(layer.into(), bounds.size);
    assert_eq!(draw(layer, cx), 0);
    let live = gate.preview();
    live.recorder().record(1);
    let mut earlier = ember("lava-glass.webp", &"a1".repeat(16));
    earlier.saved.trial_sequence = Some(1);
    earlier.saved.requires_receipt = true;
    earlier.saved.preferences.reduced_motion = true;
    let ordinary = earlier.image.as_ref().unwrap().image.clone();
    assert!(cx.update(|cx| apply_appearance(&model, earlier, cx)));
    assert_eq!(draw(layer, cx), 0);
    assert!(displayed(layer, &ordinary, cx));
    let replacement = gate.preview();
    replacement.recorder().record(2);
    cx.run_until_parked();
    let late = model.read_with(cx, |m, _| m.native.image(screen)).unwrap();
    assert_eq!(draw(layer, cx), 0);
    assert_eq!(
        layer.read_with(cx, |bg, _| bg.shown).unwrap(),
        Some(Drawn::Image(ordinary.id))
    );
    assert!(!displayed(layer, &late, cx));
}

#[gpui::test]
fn reduced_motion_ends_a_fade_and_the_next_choice_can_fade_once_it_is_off(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    let (model, layer) = moving_desktop(cx);
    let mut current = picture(2, Appearance::Light);
    cx.update(|cx| apply_appearance(&model, current.clone(), cx));
    assert_eq!(draw(layer, cx), 1);
    current.saved.preferences.reduced_motion = true;
    cx.update(|cx| apply_appearance(&model, current, cx));
    draw(layer, cx);
    assert_eq!(draw(layer, cx), 0);
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
    cx.executor().advance_clock(Duration::from_secs(1));
    let mut next = picture(3, Appearance::Dark);
    next.saved.preferences.reduced_motion = true;
    cx.update(|cx| apply_appearance(&model, next, cx));
    assert_eq!(draw(layer, cx), 0);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|cx| apply_appearance(&model, picture(4, Appearance::Light), cx));
    assert_eq!(draw(layer, cx), 1);
}

#[gpui::test]
fn a_large_picture_in_the_center_is_as_large_as_the_picture_it_was_made_from(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    use crowbar_theme::wallpaper::Fit;
    let model = connected_model(cx);
    let screen = pixels(80, 60);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(80.), px(60.)));
    cx.simulate_display_geometry_change(DisplayId::new(1), bounds, Some(screen));
    cx.update(|cx| open_backgrounds(&model, cx));
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), bounds.size);
    for (revision, own, width) in [(1, None, 1.), (2, Some((40, 30)), 40.), (3, Some((160, 120)), 160.)] {
        let mut choice = picture(revision, Appearance::Dark);
        choice.saved.catalog.active.wallpaper.adjustments.fit = Fit::Center;
        choice.saved.wallpaper.as_mut().unwrap().reduced_from = own;
        choice.image.as_mut().unwrap().info.reduced_from = own;
        cx.update(|cx| apply_appearance(&model, choice, cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        draw(layer, cx);
        let mut window = gpui::VisualTestContext::from_window(layer.into(), cx);
        let placed = window.debug_bounds("Placed picture").unwrap();
        let screen = window.update(|w, _| w.viewport_size());
        assert_eq!((placed.size.width / screen.width * 80.).round(), width);
        assert!((placed.center().x - screen.width / 2.).abs() < px(0.5));
    }
}

fn full_quads(layer: WindowHandle<Background>, cx: &mut TestAppContext) -> Vec<gpui::Quad> {
    use gpui::AppContext;
    cx.update_window(layer.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let whole = window.viewport_size().scale(window.scale_factor());
        let mut quads = window.painted_quads();
        quads.retain(|quad| quad.bounds.size == whole);
        quads
    })
    .unwrap()
}

#[gpui::test]
fn a_plain_wallpaper_is_drawn_from_the_theme_and_follows_it_unless_it_is_kept(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    use crowbar_theme::{
        ActiveTheme,
        wallpaper::{Plain, PlainWallpaper},
    };
    let model = connected_model(cx);
    let plain = |tone, revision, kept| {
        let mut update = picture(revision, tone);
        let active = &mut update.saved.catalog.active;
        *active = ActiveTheme::from_theme(&nullkeel(tone), None);
        active.wallpaper.plain = Some(PlainWallpaper {
            kind: Plain::Gradient,
            kept,
        });
        update.saved.wallpaper = None;
        update.image = None;
        update
    };
    let dark = Plain::Gradient.ground(&nullkeel(Appearance::Dark).colors);
    let light = Plain::Gradient.ground(&nullkeel(Appearance::Light).colors);
    cx.update(|cx| {
        apply_appearance(&model, plain(Appearance::Dark, 1, None), cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
    let fills =
        |cx: &mut TestAppContext| -> Vec<_> { full_quads(layer, cx).iter().map(|quad| quad.background).collect() };
    assert!(fills(cx).contains(&crowbar_ui::ground_fill(dark)));
    assert_eq!(layer.read_with(cx, |bg, _| bg.shown).unwrap(), Some(Drawn::Plain(dark)));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|cx| apply_appearance(&model, plain(Appearance::Light, 2, None), cx));
    assert!(
        model.read_with(cx, |m, _| m.motion.fading.is_some()),
        "a new theme fades in"
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let shown = fills(cx);
    assert!(shown.contains(&crowbar_ui::ground_fill(light)) && !shown.contains(&crowbar_ui::ground_fill(dark)));
    cx.update(|cx| apply_appearance(&model, plain(Appearance::Dark, 3, Some(light)), cx));
    cx.run_until_parked();
    assert!(fills(cx).contains(&crowbar_ui::ground_fill(light)));
}

#[gpui::test]
fn a_tint_or_dimming_is_one_layer_over_the_same_picture_and_never_fades_or_loads_again(cx: &mut TestAppContext) {
    use crate::apply_appearance;
    use crowbar_theme::wallpaper::Dim;
    let model = connected_model(cx);
    let first = picture(1, Appearance::Dark);
    let shown = first.image.as_ref().unwrap().image.clone();
    cx.update(|cx| {
        apply_appearance(&model, first.clone(), cx);
        open_backgrounds(&model, cx);
    });
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), size(px(80.), px(60.)));
    let before = full_quads(layer, cx).len();
    cx.executor().advance_clock(Duration::from_secs(1));
    let mut dimmed = first;
    dimmed.saved.revision = 2;
    let adjustments = &mut dimmed.saved.catalog.active.wallpaper.adjustments;
    adjustments.dim = Dim::new(35).unwrap();
    adjustments.tint = true;
    let veil = dimmed.saved.catalog.active.veil().unwrap();
    cx.update(|cx| apply_appearance(&model, dimmed, cx));
    assert!(model.read_with(cx, |m, _| m.motion.fading.is_none()));
    let quads = full_quads(layer, cx);
    assert_eq!(quads.len(), before + 1);
    let fill = quads.last().unwrap().background.as_solid().unwrap();
    assert!((fill.a - veil.opacity).abs() < 0.005);
    assert!(displayed(layer, &shown, cx));
}

#[gpui::test]
fn a_whole_picture_stands_on_the_canvas_and_native_artwork_only_fills(cx: &mut TestAppContext) {
    use crate::{apply_appearance, wallpaper::native::Native};
    use crowbar_theme::wallpaper::Fit;
    let model = connected_model(cx);
    model.update(cx, |m, _| m.native = Native::default());
    let screen = pixels(64, 36);
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(64.), px(36.)));
    cx.simulate_display_geometry_change(DisplayId::new(1), bounds, Some(screen));
    cx.update(|cx| open_backgrounds(&model, cx));
    let layer = backgrounds(cx)[&DisplayId::new(1)];
    cx.simulate_window_resize(layer.into(), bounds.size);
    let mut choice = ember("lava-glass.webp", &"a1".repeat(16));
    for (revision, fit) in [(2, Fit::Fit), (3, Fit::Center), (4, Fit::Fill)] {
        choice.saved.revision = revision;
        choice.saved.catalog.active.wallpaper.adjustments.fit = fit;
        let canvas = choice.saved.catalog.active.colors.canvas;
        cx.update(|cx| apply_appearance(&model, choice.clone(), cx));
        cx.run_until_parked();
        let native = model.read_with(cx, |m, _| m.native.image(screen).is_some());
        assert_eq!(native, fit == Fit::Fill, "{fit:?}");
        let ground = |quad: &gpui::Quad| quad.background.as_solid() == Some(gpui::rgb(canvas).into());
        let grounds = full_quads(layer, cx).iter().filter(|quad| ground(quad)).count();
        assert_eq!(grounds, 2, "{fit:?}");
    }
}
