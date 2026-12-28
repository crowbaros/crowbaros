// SPDX-License-Identifier: MIT
use super::{screens, set_lock_screen, sign_in_screen};
use crate::{
    apply_appearance,
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
    theme::Wallpaper,
    theme_catalog::{Recovery, Update, fallback},
    ui::asset,
    wallpaper::{CustomWallpaper, RenderedWallpaper, native::Native},
};
use crowbar_protocol::launcher::OriginalArtwork;
use crowbar_theme::{
    ActiveTheme, builtin_theme, contrast_ratio,
    lock_screen::{ClockDim, LockScreenLayout, LockWallpaper},
    wallpaper::{Adjustments, Dim, Fit, Info, Origin, Plain, PlainWallpaper, Setup, Source},
};
use crowbar_ui::lock_screen::{Face, Geometry};
use gpui::{
    AnyWindowHandle, AppContext, Bounds, DevicePixels, DisplayId, Entity, ImgResourceLoader, RenderImage,
    TestAppContext, point, px, size,
};
use std::{sync::Arc, time::Duration};

const DISPLAY: (f32, f32) = (1280., 720.);

fn picture(mark: u8, color: [u8; 3]) -> RenderedWallpaper {
    let [r, g, b] = color;
    CustomWallpaper {
        info: Info {
            revision: format!("{mark:02x}").repeat(16),
            width: 32,
            height: 18,
            origin: Origin::Personal,
            reduced_from: None,
        },
        original: None,
        rgba: [r, g, b, 255].repeat(32 * 18),
    }
    .into_render_image()
    .unwrap()
}

fn adjusted(fit: Fit, dim: u8, tint: bool) -> Setup {
    Setup {
        adjustments: Adjustments {
            fit,
            dim: Dim::new(dim).unwrap(),
            tint,
        },
        ..Setup::default()
    }
}

fn update(desktop: Option<RenderedWallpaper>, own: Option<RenderedWallpaper>) -> Update {
    let mut update = fallback(true, None);
    update.saved.revision = 1;
    update.saved.wallpaper = desktop.as_ref().map(|picture| picture.info.clone());
    update.saved.lock_wallpaper = own.as_ref().map(|picture| picture.info.clone());
    update.image = desktop;
    update.lock_image = own;
    update
}

fn active(update: &mut Update) -> &mut ActiveTheme {
    update.saved.revision += 1;
    &mut update.saved.catalog.active
}

fn start(cx: &mut TestAppContext) -> Entity<Model> {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(DISPLAY.0), px(DISPLAY.1)));
    cx.simulate_display_geometry_change(
        DisplayId::new(1),
        bounds,
        Some(size(DevicePixels(2560), DevicePixels(1440))),
    );
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.native = Native::default();
        m.lock_native = Native::default();
        m.snapshot.connected = true;
    });
    model
}

fn screen(id: u64, logical: (f32, f32), physical: (i32, i32), cx: &TestAppContext) {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(logical.0), px(logical.1)));
    let physical = size(DevicePixels(physical.0), DevicePixels(physical.1));
    cx.simulate_display_geometry_change(DisplayId::new(id), bounds, Some(physical));
}

fn at_scale(window: AnyWindowHandle, logical: (f32, f32), scale: f32, cx: &mut TestAppContext) {
    cx.simulate_window_scale_factor_change(window, scale);
    cx.simulate_window_resize(window, size(px(logical.0), px(logical.1)));
}

fn own_artwork() -> (RenderedWallpaper, Update) {
    let art = OriginalArtwork {
        family: "ember".into(),
        theme_id: "ember".into(),
        file: "lava-glass.webp".into(),
    };
    let mut own = picture(5, [30, 20, 20]);
    own.info.origin = Origin::Bundled;
    own.original = Some(art.clone());
    let mut choice = update(Some(picture(1, [12, 16, 24])), Some(own.clone()));
    choice.saved.catalog.lock_original_family = Some(art.family.clone());
    let mut setup = adjusted(Fit::Fill, 0, false);
    setup.source = Some(Source::Theme {
        id: art.theme_id,
        file: art.file,
    });
    active(&mut choice).lock_screen.wallpaper = Some(LockWallpaper {
        setup,
        ..LockWallpaper::default()
    });
    (own, choice)
}

fn show(model: &Entity<Model>, update: &Update, cx: &mut TestAppContext) {
    apply(model, update, cx);
    cx.update(gpui::App::refresh_windows);
    cx.run_until_parked();
}

fn ready(model: &Entity<Model>, cx: &TestAppContext) -> Face {
    ready_at(model, DISPLAY, cx)
}

fn ready_at(model: &Entity<Model>, display: (f32, f32), cx: &TestAppContext) -> Face {
    model
        .read_with(cx, |m, _| m.lock_faces.face(display, 2. * display.0).cloned())
        .unwrap()
}

fn shown(face: &Face) -> Option<gpui::ImageId> {
    face.wallpaper.image.as_ref().map(|(image, _)| image.id)
}

fn sign_in_window(model: &Entity<Model>, cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| sign_in_screen(model, cx)).unwrap().into()
}

fn lock_windows(cx: &mut TestAppContext) -> Vec<AnyWindowHandle> {
    let mut found = cx.update(|cx| screens(cx));
    found.sort_by_key(|(display, _)| u64::from(*display));
    found.into_iter().map(|(_, screen)| screen.into()).collect()
}

fn lock(model: &Entity<Model>, cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| set_lock_screen(model, true, cx));
    let window = sign_in_window(model, cx);
    cx.simulate_window_resize(window, size(px(DISPLAY.0), px(DISPLAY.1)));
    cx.run_until_parked();
    window
}

fn draws(window: AnyWindowHandle, image: &RenderImage, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.has_image_atlas_entry(image)
    })
    .unwrap()
}

#[gpui::test]
fn a_lock_screen_that_follows_shows_what_the_desktop_shows_after_every_change(cx: &mut TestAppContext) {
    let model = start(cx);
    let night = picture(1, [12, 16, 24]);
    let mut choice = update(Some(night.clone()), None);
    active(&mut choice).wallpaper = adjusted(Fit::Center, 35, true);
    show(&model, &choice, cx);
    let face = ready(&model, cx);
    let theme = &choice.saved.catalog.active;
    assert_eq!(shown(&face), Some(night.image.id));
    assert_eq!((face.wallpaper.fit, face.wallpaper.veil), (Fit::Center, theme.veil()));
    assert_eq!(face.wallpaper.display, Some(2560.));
    assert_eq!(face.backing.ink, theme.colors.text);

    let day = picture(2, [250, 250, 245]);
    let mut choice = update(Some(day.clone()), None);
    active(&mut choice).lock_screen.layout = LockScreenLayout::Split;
    show(&model, &choice, cx);
    let face = ready(&model, cx);
    assert_eq!((shown(&face), face.wallpaper.veil), (Some(day.image.id), None));
    assert!(contrast_ratio(face.backing.ink, 0xfa_faf5) >= 4.5);

    let mut choice = update(None, None);
    active(&mut choice).wallpaper.plain = Some(PlainWallpaper {
        kind: Plain::Gradient,
        kept: None,
    });
    show(&model, &choice, cx);
    let face = ready(&model, cx);
    assert_eq!(
        (shown(&face), face.wallpaper.ground),
        (None, choice.saved.catalog.active.ground())
    );

    show(&model, &update(None, None), cx);
    let builtin = cx
        .update(|cx| cx.fetch_asset::<ImgResourceLoader>(&asset(Wallpaper::default().asset_name()).into()))
        .unwrap()
        .unwrap();
    show(&model, &update(None, None), cx);
    cx.update(|cx| super::prepare(&model, cx));
    cx.run_until_parked();
    assert_eq!(shown(&ready(&model, cx)), Some(builtin.id));
}

#[gpui::test]
fn dimming_the_clock_only_changes_its_ink_and_backing_on_either_wallpaper(cx: &mut TestAppContext) {
    let model = start(cx);
    for own in [false, true] {
        let mut choice = update(Some(picture(1, [12, 16, 24])), own.then(|| picture(2, [250, 250, 245])));
        active(&mut choice).wallpaper = adjusted(Fit::Fill, 60, true);
        active(&mut choice).lock_screen.wallpaper = own.then(|| LockWallpaper {
            setup: adjusted(Fit::Fit, 10, false),
            ..LockWallpaper::default()
        });
        show(&model, &choice, cx);
        let normal = ready(&model, cx);
        let dim = ClockDim::new(ClockDim::MAX).unwrap();
        active(&mut choice).lock_screen.clock_dim = dim;
        show(&model, &choice, cx);
        let soft = ready(&model, cx);
        assert_eq!(soft.clock_dim, dim);
        assert_ne!(soft.backing.ink, normal.backing.ink);
        assert_eq!(soft.wallpaper, normal.wallpaper);
        assert_eq!(soft.geometry, normal.geometry);
        assert_eq!(soft.palette, normal.palette);
        assert_eq!(soft.style, normal.style);
    }
}

#[gpui::test]
fn its_own_wallpaper_keeps_its_adjustments_through_desktop_changes(cx: &mut TestAppContext) {
    let model = start(cx);
    let own = picture(3, [240, 236, 220]);
    let with_own = |desktop: RenderedWallpaper| {
        let mut choice = update(Some(desktop), Some(own.clone()));
        active(&mut choice).lock_screen.wallpaper = Some(LockWallpaper {
            setup: adjusted(Fit::Fit, 10, false),
            ..LockWallpaper::default()
        });
        choice
    };
    let first = with_own(picture(1, [12, 16, 24]));
    show(&model, &first, cx);
    let window = lock(&model, cx);
    let before = ready(&model, cx);
    assert_eq!((shown(&before), before.wallpaper.fit), (Some(own.image.id), Fit::Fit));
    assert_eq!(before.wallpaper.veil.unwrap().opacity, 0.1);
    assert!(draws(window, &own.image, cx));
    let mut second = with_own(picture(2, [90, 20, 20]));
    active(&mut second).wallpaper = adjusted(Fit::Center, 60, false);
    show(&model, &second, cx);
    assert_eq!(ready(&model, cx).wallpaper, before.wallpaper);

    let next = picture(4, [20, 30, 60]);
    let mut third = second.clone();
    active(&mut third);
    third.saved.lock_wallpaper = Some(next.info.clone());
    third.lock_image = Some(next.clone());
    show(&model, &third, cx);
    assert_eq!(shown(&ready(&model, cx)), Some(next.image.id));
    assert!(draws(window, &next.image, cx));
    assert!(!draws(window, &own.image, cx), "the last picture stays in memory");
}

#[gpui::test]
fn a_plain_one_of_its_own_keeps_its_colors_in_another_theme(cx: &mut TestAppContext) {
    let model = start(cx);
    let ground = Plain::Gradient.ground(&builtin_theme("warm-paper").unwrap().colors);
    let mut choice = update(Some(picture(1, [12, 16, 24])), None);
    active(&mut choice).lock_screen.wallpaper = Some(LockWallpaper {
        setup: Setup {
            plain: Some(PlainWallpaper {
                kind: Plain::Gradient,
                kept: Some(ground),
            }),
            ..Setup::default()
        },
        ..LockWallpaper::default()
    });
    show(&model, &choice, cx);
    let face = ready(&model, cx);
    assert_eq!((shown(&face), face.wallpaper.ground), (None, Some(ground)));
}

#[gpui::test]
fn a_picture_that_cannot_be_read_gives_way_to_the_desktops(cx: &mut TestAppContext) {
    let model = start(cx);
    let desktop = picture(1, [12, 16, 24]);
    let own = picture(3, [240, 236, 220]);
    let mut choice = update(Some(desktop.clone()), Some(own.clone()));
    active(&mut choice).lock_screen.wallpaper = Some(LockWallpaper {
        setup: adjusted(Fit::Center, 80, false),
        ..LockWallpaper::default()
    });
    choice.lock_image = None;
    show(&model, &choice, cx);
    let face = ready(&model, cx);
    assert_eq!((shown(&face), face.wallpaper.fit), (Some(desktop.image.id), Fit::Fill));
    assert_eq!(face.wallpaper.veil, None);
    choice.lock_image = Some(own.clone());
    show(&model, &choice, cx);
    assert_eq!(shown(&ready(&model, cx)), Some(own.image.id));
}

#[gpui::test]
fn it_is_plain_until_the_appearance_arrives_and_finished_from_its_first_frame_after_that(cx: &mut TestAppContext) {
    let model = start(cx);
    let window = lock(&model, cx);
    assert!(model.read_with(cx, |m, _| m.lock_faces.face(DISPLAY, 2560.).is_none()));
    let canvas = ActiveTheme::fallback().colors.canvas;
    let quads = cx.update_window(window, |_, window, _| window.painted_quads()).unwrap();
    assert_eq!(quads[0].background.as_solid(), Some(gpui::rgb(canvas).into()));
    let day = picture(2, [250, 250, 245]);
    show(&model, &update(Some(day.clone()), None), cx);
    assert!(draws(window, &day.image, cx));
    cx.update(|cx| set_lock_screen(&model, false, cx));
    show(&model, &update(Some(picture(1, [12, 16, 24])), None), cx);
    let made = ready(&model, cx);
    assert!(model.read_with(cx, |m, _| m.lock.is_none()));
    lock(&model, cx);
    assert_eq!(shown(&ready(&model, cx)), shown(&made));
}

#[gpui::test]
fn its_first_frame_has_the_wallpaper_at_every_scale(cx: &mut TestAppContext) {
    let model = start(cx);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let background = cx.windows()[0];
    let night = picture(1, [12, 16, 24]);
    show(&model, &update(Some(night.clone()), None), cx);
    let physical = (1920, 1080);
    for (scale, logical) in [
        (1.5, (1280., 720.)),
        (1.25, (1536., 864.)),
        (1.75, (1097., 617.)),
        (1., (1920., 1080.)),
        (2.5, (768., 432.)),
        (3., (640., 360.)),
    ] {
        let rounded_up = f32::ceil(scale);
        screen(1, (1920. / rounded_up, 1080. / rounded_up), physical, cx);
        at_scale(background, logical, scale, cx);
        cx.run_until_parked();
        cx.update(|cx| set_lock_screen(&model, true, cx));
        let window = sign_in_window(&model, cx);
        at_scale(window, logical, scale, cx);
        assert!(draws(window, &night.image, cx), "at {scale}");
        cx.update(|cx| set_lock_screen(&model, false, cx));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn displays_of_one_size_and_different_scales_each_have_their_own_picture(cx: &mut TestAppContext) {
    let model = start(cx);
    let logical = (112., 48.);
    cx.simulate_display_added(DisplayId::new(7), None);
    for (sharp, plain) in [(1, 7), (7, 1)] {
        screen(sharp, logical, (224, 96), cx);
        screen(plain, logical, (112, 48), cx);
        cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
        for background in cx.windows() {
            let on = cx
                .update_window(background, |_, window, cx| window.display(cx).unwrap().id())
                .unwrap();
            let scale = if on == DisplayId::new(sharp) { 2. } else { 1. };
            at_scale(background, logical, scale, cx);
        }
        show(&model, &own_artwork().1, cx);
        let native = |across, down| {
            let size = size(DevicePixels(across), DevicePixels(down));
            model.read_with(cx, |m, _| m.lock_native.image(size)).unwrap()
        };
        let (large, small) = (native(224, 96), native(112, 48));
        cx.update(|cx| set_lock_screen(&model, true, cx));
        for (on, screen) in cx.update(|cx| screens(cx)) {
            let (scale, image, other) = if on == DisplayId::new(sharp) {
                (2., &large, &small)
            } else {
                (1., &small, &large)
            };
            for scale in [1., scale] {
                at_scale(screen.into(), logical, scale, cx);
                assert!(draws(screen.into(), image, cx), "{on:?} at {scale}");
                assert!(!draws(screen.into(), other, cx), "{on:?} at {scale}");
            }
        }
        cx.update(|cx| set_lock_screen(&model, false, cx));
    }
}

#[gpui::test]
fn without_a_face_it_has_the_saved_colors_during_a_preview(cx: &mut TestAppContext) {
    let model = start(cx);
    cx.update(|cx| cx.set_global(Recovery::default()));
    let saved = update(Some(picture(1, [12, 16, 24])), None);
    show(&model, &saved, cx);
    let mut trial = update(Some(picture(2, [250, 250, 245])), None);
    trial.saved.trial_sequence = Some(7);
    trial.saved.catalog.active = ActiveTheme::from_theme(&builtin_theme("warm-paper").unwrap(), None);
    show(&model, &trial, cx);
    let canvas = |m: &Model| m.themes.as_ref().unwrap().active.colors.canvas;
    assert_ne!(
        model.read_with(cx, |m, _| canvas(m)),
        saved.saved.catalog.active.colors.canvas
    );
    let plain = model.read_with(cx, |m, cx| super::look::plain(m, (640., 360.), cx));
    assert_eq!(plain.palette.canvas, saved.saved.catalog.active.colors.canvas);
}

#[gpui::test]
fn a_preview_never_reaches_the_lock_screen(cx: &mut TestAppContext) {
    let model = start(cx);
    let saved = update(Some(picture(1, [12, 16, 24])), None);
    show(&model, &saved, cx);
    let before = ready(&model, cx);
    let mut trial = update(Some(picture(2, [250, 250, 245])), None);
    trial.saved.trial_sequence = Some(7);
    show(&model, &trial, cx);
    assert_ne!(
        model.read_with(cx, |m, _| m.wallpaper_info.clone()),
        saved.saved.wallpaper
    );
    lock(&model, cx);
    assert_eq!(ready(&model, cx).wallpaper, before.wallpaper);
}

#[gpui::test]
fn a_still_lock_screen_draws_nothing(cx: &mut TestAppContext) {
    let model = start(cx);
    let second = (1097., 617.);
    cx.simulate_display_added(DisplayId::new(7), None);
    screen(7, second, (1920, 1080), cx);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    show(&model, &update(Some(picture(2, [250, 250, 245])), None), cx);
    lock(&model, cx);
    let windows = lock_windows(cx);
    assert_eq!(windows.len(), 2);
    at_scale(windows[1], second, 1.75, cx);
    cx.run_until_parked();
    let wakes = |cx: &mut TestAppContext| [0, 1].map(|nth| cx.frame_wake_count(windows[nth]));
    let before = wakes(cx);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(wakes(cx), before);
}

#[gpui::test]
fn its_own_original_artwork_is_drawn_at_the_displays_size(cx: &mut TestAppContext) {
    let model = start(cx);
    let (small, display) = (size(DevicePixels(112), DevicePixels(48)), (56., 24.));
    screen(1, display, (112, 48), cx);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let (own, mut choice) = own_artwork();
    show(&model, &choice, cx);
    let drawn = ready_at(&model, display, cx).wallpaper.image.unwrap().0;
    assert_eq!(drawn.size(0), small);
    let native: Arc<_> = model.read_with(cx, |m, _| m.lock_native.image(small)).unwrap();
    assert!(Arc::ptr_eq(&drawn, &native));
    active(&mut choice)
        .lock_screen
        .wallpaper
        .as_mut()
        .unwrap()
        .setup
        .adjustments
        .fit = Fit::Center;
    show(&model, &choice, cx);
    assert_eq!(shown(&ready_at(&model, display, cx)), Some(own.image.id));
}

fn apply(model: &Entity<Model>, update: &Update, cx: &mut TestAppContext) {
    cx.update(|cx| {
        if let Some(recovery) = cx.try_global::<Recovery>() {
            recovery.learn(&update.saved);
        }
        apply_appearance(model, update.clone(), cx);
    });
}

fn ground(window: AnyWindowHandle, cx: &mut TestAppContext) -> Option<gpui::Hsla> {
    let quads = cx.update_window(window, |_, window, _| window.painted_quads()).unwrap();
    quads[0].background.as_solid()
}

#[gpui::test]
fn a_picture_that_was_replaced_never_shows_again(cx: &mut TestAppContext) {
    let private = picture(2, [250, 250, 245]);
    let next = picture(1, [12, 16, 24]);
    let mut gradient = update(None, None);
    active(&mut gradient).wallpaper.plain = Some(PlainWallpaper {
        kind: Plain::Gradient,
        kept: None,
    });
    for (replaced, shown_next) in [
        (update(Some(next.clone()), None), Some(&next)),
        (gradient, None),
        (update(None, None), None),
    ] {
        for locked_before in [false, true] {
            let model = start(cx);
            show(&model, &update(Some(private.clone()), None), cx);
            let before = locked_before.then(|| lock(&model, cx));
            assert!(before.is_none_or(|window| draws(window, &private.image, cx)));
            let mut replaced = replaced.clone();
            active(&mut replaced);
            apply(&model, &replaced, cx);
            cx.update(|cx| set_lock_screen(&model, true, cx));
            let window = sign_in_window(&model, cx);
            cx.simulate_window_resize(window, size(px(DISPLAY.0), px(DISPLAY.1)));
            assert!(!draws(window, &private.image, cx), "locked before: {locked_before}");
            let canvas = replaced.saved.catalog.active.colors.canvas;
            assert_eq!(ground(window, cx), Some(gpui::rgb(canvas).into()));
            cx.run_until_parked();
            assert!(!draws(window, &private.image, cx));
            assert!(shown_next.is_none_or(|next| draws(window, &next.image, cx)));
            cx.update(|cx| set_lock_screen(&model, false, cx));
        }
    }
}

#[gpui::test]
fn a_picture_still_being_made_ready_is_dropped_when_a_built_in_one_replaces_it(cx: &mut TestAppContext) {
    let model = start(cx);
    let private = picture(2, [250, 250, 245]);
    apply(&model, &update(Some(private.clone()), None), cx);
    let mut builtin = update(None, None);
    active(&mut builtin);
    apply(&model, &builtin, cx);
    assert!(model.read_with(cx, |m, _| m.lock_faces.waiting().is_some()));
    cx.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.lock_faces.waiting().is_some());
        assert!(m.lock_faces.face(DISPLAY, 2560.).is_none());
    });
    let window = lock(&model, cx);
    let builtin = shown(&ready(&model, cx));
    assert!(builtin.is_some() && builtin != Some(private.image.id));
    assert!(!draws(window, &private.image, cx));
}

#[gpui::test]
fn another_look_for_the_same_picture_keeps_it_in_view(cx: &mut TestAppContext) {
    let model = start(cx);
    let night = picture(1, [12, 16, 24]);
    let mut choice = update(Some(night.clone()), None);
    show(&model, &choice, cx);
    let window = lock(&model, cx);
    active(&mut choice).wallpaper = adjusted(Fit::Fill, 35, true);
    apply(&model, &choice, cx);
    assert!(draws(window, &night.image, cx));
    active(&mut choice).colors = builtin_theme("warm-paper").unwrap().colors;
    active(&mut choice).lock_screen.layout = LockScreenLayout::Split;
    apply(&model, &choice, cx);
    assert!(draws(window, &night.image, cx));
    cx.run_until_parked();
    assert_eq!(
        ready(&model, cx).palette.canvas,
        choice.saved.catalog.active.colors.canvas
    );
}

#[gpui::test]
fn an_override_of_its_own_artworks_theme_brings_back_the_saved_picture(cx: &mut TestAppContext) {
    let model = start(cx);
    let (small, display) = (size(DevicePixels(112), DevicePixels(48)), (56., 24.));
    screen(1, display, (112, 48), cx);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let (own, mut choice) = own_artwork();
    show(&model, &choice, cx);
    assert!(model.read_with(cx, |m, _| m.lock_native.image(small).is_some()));
    choice.saved.catalog.lock_original_family = None;
    show(&model, &choice, cx);
    assert!(model.read_with(cx, |m, _| m.lock_native.image(small).is_none()));
    assert_eq!(shown(&ready_at(&model, display, cx)), Some(own.image.id));
}

#[gpui::test]
fn only_one_original_is_drawn_at_a_time(cx: &mut TestAppContext) {
    let model = start(cx);
    let sizes = [(112, 48), (224, 96)];
    cx.simulate_display_added(DisplayId::new(7), None);
    screen(1, (56., 24.), sizes[0], cx);
    screen(7, (112., 48.), sizes[1], cx);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let (_, mut choice) = own_artwork();
    apply(&model, &choice, cx);
    let busy = |cx: &TestAppContext| model.read_with(cx, |m, _| (m.native.busy(), m.lock_native.busy()));
    assert_eq!(busy(cx), (false, true));
    let mut desktop = picture(6, [40, 20, 20]);
    desktop.info.origin = Origin::Bundled;
    desktop.original = Some(OriginalArtwork {
        family: "ember".into(),
        theme_id: "ember".into(),
        file: "open-vein.webp".into(),
    });
    choice.saved.catalog.original_family = Some("ember".into());
    choice.saved.wallpaper = Some(desktop.info.clone());
    let theme = active(&mut choice);
    theme.theme_id = "ember".into();
    theme.background = Some("open-vein.webp".into());
    theme.background_revision = Some(desktop.info.revision.clone());
    choice.image = Some(desktop);
    apply(&model, &choice, cx);
    assert_eq!(busy(cx), (false, true));
    cx.update(|cx| set_lock_screen(&model, true, cx));
    while cx.executor().tick() {
        assert_ne!(busy(cx), (true, true));
    }
    model.read_with(cx, |m, _| {
        for (width, height) in sizes {
            let size = size(DevicePixels(width), DevicePixels(height));
            assert!(m.native.image(size).is_some() && m.lock_native.image(size).is_some());
        }
    });
}

#[gpui::test]
fn a_display_that_changes_while_locked_leaves_no_old_picture_or_shade_behind(cx: &mut TestAppContext) {
    let model = start(cx);
    let (small, large) = ((112., 48.), (224., 96.));
    screen(1, small, (112, 48), cx);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let background = cx.windows()[0];
    at_scale(background, small, 1., cx);
    show(&model, &own_artwork().1, cx);
    let window = lock(&model, cx);
    at_scale(window, small, 1., cx);
    cx.run_until_parked();
    let face = |display: (f32, f32), cx: &TestAppContext| {
        model
            .read_with(cx, |m, _| m.lock_faces.face(display, display.0).cloned())
            .unwrap()
    };
    let old = face(small, cx);
    let (picture, shade) = (old.wallpaper.image.unwrap().0, old.backing.image().unwrap().clone());
    assert!(draws(window, &picture, cx) && draws(window, &shade, cx));
    screen(1, large, (224, 96), cx);
    at_scale(background, large, 1., cx);
    at_scale(window, large, 1., cx);
    cx.run_until_parked();
    let new = face(large, cx).wallpaper.image.unwrap().0;
    assert!(draws(window, &new, cx));
    assert!(!draws(window, &picture, cx) && !draws(window, &shade, cx));
}

#[gpui::test]
fn the_wallpaper_reaches_every_edge_at_fractional_scales(cx: &mut TestAppContext) {
    let model = start(cx);
    cx.simulate_display_added(DisplayId::new(7), None);
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let backgrounds = cx.windows();
    let mut choice = update(Some(picture(1, [12, 16, 24])), None);
    active(&mut choice).wallpaper = adjusted(Fit::Fill, 40, false);
    show(&model, &choice, cx);
    for physical in [(1366, 768), (1920, 1080), (2256, 1503), (1081, 1921)] {
        for scale in [1.25, 1.5, 1.75] {
            let exact = (physical.0 as f32 / scale, physical.1 as f32 / scale);
            for id in [1, 7] {
                screen(id, exact, physical, cx);
            }
            for background in &backgrounds {
                at_scale(*background, exact, scale, cx);
            }
            cx.run_until_parked();
            for logical in [
                exact,
                (exact.0.ceil(), exact.1.ceil()),
                (exact.0.round(), exact.1.round()),
            ] {
                cx.update(|cx| set_lock_screen(&model, true, cx));
                let windows = lock_windows(cx);
                assert_eq!(windows.len(), 2);
                for window in windows {
                    at_scale(window, logical, scale, cx);
                    cx.run_until_parked();
                    let mut view = gpui::VisualTestContext::from_window(window, cx);
                    let picture = view.debug_bounds("Placed picture").unwrap();
                    let quads = view.update(|window, _| window.painted_quads());
                    let veil = quads
                        .iter()
                        .find(|quad| quad.background.as_solid().unwrap().a < 1.)
                        .unwrap();
                    let whole = size(px(logical.0), px(logical.1)).to_device_pixels(scale);
                    let reach = picture.bottom_right();
                    let picture = size(reach.x, reach.y).to_device_pixels(scale);
                    assert!(
                        picture.width >= whole.width && picture.height >= whole.height,
                        "{picture:?} of {whole:?} at {scale}"
                    );
                    let veil = veil.bounds.intersect(&veil.content_mask.bounds).bottom_right();
                    assert_eq!(
                        (veil.x.0 as i32, veil.y.0 as i32),
                        (whole.width.0, whole.height.0),
                        "at {scale}"
                    );
                }
                cx.update(|cx| set_lock_screen(&model, false, cx));
            }
        }
    }
}

#[gpui::test]
fn its_own_picture_that_was_replaced_during_a_preview_never_shows_again(cx: &mut TestAppContext) {
    let model = start(cx);
    cx.update(|cx| cx.set_global(Recovery::default()));
    let (desktop, private) = (picture(1, [12, 16, 24]), picture(2, [250, 250, 245]));
    let mut choice = update(Some(desktop.clone()), Some(private.clone()));
    active(&mut choice).lock_screen.wallpaper = Some(LockWallpaper::default());
    show(&model, &choice, cx);
    choice.saved.trial_sequence = Some(7);
    choice.image = Some(picture(3, [90, 20, 20]));
    choice.saved.wallpaper = choice.image.as_ref().map(|picture| picture.info.clone());
    show(&model, &choice, cx);
    assert_eq!(shown(&ready(&model, cx)), Some(private.image.id));
    let window = lock(&model, cx);
    assert!(draws(window, &private.image, cx));
    let next = picture(4, [20, 30, 60]);
    active(&mut choice);
    choice.saved.lock_wallpaper = Some(next.info.clone());
    choice.lock_image = Some(next);
    show(&model, &choice, cx);
    assert!(!draws(window, &private.image, cx));
}

#[gpui::test]
fn the_room_for_the_clock_follows_the_digits_of_its_hour(cx: &mut TestAppContext) {
    let model = start(cx);
    let second = (1920., 1080.);
    cx.simulate_display_added(DisplayId::new(7), None);
    screen(7, second, (3840, 2160), cx);
    let mut choice = update(Some(picture(1, [12, 16, 24])), None);
    active(&mut choice).lock_screen.layout = LockScreenLayout::Left;
    show(&model, &choice, cx);
    for before in ["1:60 AM", "11:60 AM"] {
        model.update(cx, |m, _| m.lock_time = before.into());
        cx.update(|cx| super::prepare(&model, cx));
        cx.run_until_parked();
        assert!(cx.update(|cx| crate::read_clock(&model, cx)));
        cx.run_until_parked();
        let (format, time) = model.read_with(cx, |m, _| (m.time_format, m.lock_time.clone()));
        for display in [DISPLAY, second] {
            let expected = Geometry::new(LockScreenLayout::Left, display, format).saying(&time);
            assert_eq!(ready_at(&model, display, cx).geometry, expected);
        }
    }
}

fn preview(saved: &Update, desktop: &RenderedWallpaper) -> Update {
    let mut trial = saved.clone();
    trial.saved.trial_sequence = Some(7);
    trial.saved.wallpaper = Some(desktop.info.clone());
    trial.image = Some(desktop.clone());
    trial.saved.catalog.active.colors = builtin_theme("nullkeel-light").unwrap().colors;
    trial
}

#[gpui::test]
fn a_save_that_keeps_the_picture_keeps_it_in_view_during_a_preview(cx: &mut TestAppContext) {
    let model = start(cx);
    cx.update(|cx| cx.set_global(Recovery::default()));
    let (desktop, own) = (picture(1, [12, 16, 24]), picture(2, [90, 20, 20]));
    let warm = builtin_theme("warm-paper").unwrap().colors;
    let mut follows = update(Some(desktop.clone()), None);
    active(&mut follows).colors = warm.clone();
    let mut its_own = update(Some(desktop.clone()), Some(own.clone()));
    active(&mut its_own).colors = warm.clone();
    active(&mut its_own).lock_screen.wallpaper = Some(LockWallpaper::default());
    let mut unreadable = its_own.clone();
    unreadable.lock_image = None;
    for (saved, seen) in [(follows, &desktop), (its_own, &own), (unreadable, &desktop)] {
        let mut saved = saved;
        saved.saved.revision += model.read_with(cx, |m, _| m.appearance_revision);
        show(&model, &saved, cx);
        assert_eq!(shown(&ready(&model, cx)), Some(seen.image.id));
        let mut trial = preview(&saved, &picture(3, [250, 250, 245]));
        show(&model, &trial, cx);
        active(&mut trial).lock_screen.layout = LockScreenLayout::Split;
        show(&model, &trial, cx);
        assert_eq!(shown(&ready(&model, cx)), Some(seen.image.id));
        let plain = model.read_with(cx, |m, cx| super::look::plain(m, (640., 360.), cx));
        assert_eq!(plain.palette.canvas, warm.canvas);
        let (format, time) = model.read_with(cx, |m, _| (m.time_format, m.lock_time.clone()));
        let split = Geometry::new(LockScreenLayout::Split, (640., 360.), format).saying(&time);
        assert_eq!(plain.geometry, split);
    }
}

#[gpui::test]
fn built_in_artwork_still_loading_when_a_preview_starts_does_not_wake_the_lock_screen(cx: &mut TestAppContext) {
    let model = start(cx);
    cx.update(|cx| cx.set_global(Recovery::default()));
    show(&model, &update(Some(picture(1, [12, 16, 24])), None), cx);
    let mut builtin = update(None, None);
    active(&mut builtin);
    apply(&model, &builtin, cx);
    assert!(model.read_with(cx, |m, _| m.lock_faces.waiting().is_some()));
    apply(&model, &preview(&builtin, &picture(3, [250, 250, 245])), cx);
    cx.run_until_parked();
    let window = lock(&model, cx);
    let wakes = cx.frame_wake_count(window);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(window), wakes);
    active(&mut builtin);
    show(&model, &builtin, cx);
    show(&model, &builtin, cx);
    cx.update(|cx| super::prepare(&model, cx));
    cx.run_until_parked();
    assert!(shown(&ready(&model, cx)).is_some());
}
