// SPDX-License-Identifier: MIT
use super::set_lock_screen;
use crate::{
    apply_appearance,
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
    theme::Wallpaper,
    theme_catalog::{Update, fallback},
    ui::asset,
    wallpaper::{CustomWallpaper, RenderedWallpaper, native::Native},
};
use crowbar_protocol::launcher::OriginalArtwork;
use crowbar_theme::{
    ActiveTheme, builtin_theme, contrast_ratio,
    lock_screen::{LockScreenLayout, LockWallpaper},
    wallpaper::{Adjustments, Dim, Fit, Info, Origin, Plain, PlainWallpaper, Setup, Source},
};
use crowbar_ui::lock_screen::Face;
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

fn show(model: &Entity<Model>, update: &Update, cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_appearance(model, update.clone(), cx);
        cx.refresh_windows();
    });
    cx.run_until_parked();
}

fn ready(model: &Entity<Model>, cx: &TestAppContext) -> Face {
    model.read_with(cx, |m, _| m.lock_faces.face(DISPLAY).cloned()).unwrap()
}

fn shown(face: &Face) -> Option<gpui::ImageId> {
    face.wallpaper.image.as_ref().map(|(image, _)| image.id)
}

fn lock(model: &Entity<Model>, cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| set_lock_screen(model, true, cx));
    let window = model.read_with(cx, |m, _| m.lock.unwrap());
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
    assert!(model.read_with(cx, |m, _| m.lock_faces.face(DISPLAY).is_none()));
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
    show(&model, &update(Some(picture(2, [250, 250, 245])), None), cx);
    let window = lock(&model, cx);
    let wakes = cx.frame_wake_count(window);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(cx.frame_wake_count(window), wakes);
}

#[gpui::test]
fn its_own_original_artwork_is_drawn_at_the_displays_size(cx: &mut TestAppContext) {
    let model = start(cx);
    let small = size(DevicePixels(112), DevicePixels(48));
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(DISPLAY.0), px(DISPLAY.1)));
    cx.simulate_display_geometry_change(DisplayId::new(1), bounds, Some(small));
    cx.update(|cx| crate::chrome::open_backgrounds(&model, cx));
    let art = OriginalArtwork {
        family: "ember".into(),
        theme_id: "ember".into(),
        file: "lava-glass.webp".into(),
    };
    let mut own = picture(5, [30, 20, 20]);
    own.info.origin = Origin::Bundled;
    own.original = Some(art.clone());
    let mut choice = update(Some(picture(1, [12, 16, 24])), Some(own.clone()));
    let mut setup = adjusted(Fit::Fill, 0, false);
    setup.source = Some(Source::Theme {
        id: art.theme_id,
        file: art.file,
    });
    active(&mut choice).lock_screen.wallpaper = Some(LockWallpaper {
        setup,
        ..LockWallpaper::default()
    });
    show(&model, &choice, cx);
    let drawn = ready(&model, cx).wallpaper.image.unwrap().0;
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
    assert_eq!(shown(&ready(&model, cx)), Some(own.image.id));
}
