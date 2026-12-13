// SPDX-License-Identifier: MIT
use super::{Background, background_options, open_backgrounds};
use crate::{launcher_client::LauncherClient, lock, tests::test_model};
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
                window.viewport_size().to_device_pixels(window.scale_factor()),
                pixels(2561, 1440)
            );
            assert_eq!(background.physical_size, pixels(2560, 1440));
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
    model.update(cx, |m, _| m.preferences.studio = true);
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
