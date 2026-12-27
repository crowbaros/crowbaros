// SPDX-License-Identifier: MIT
//! What the lock screen looks like on each display, made ready before it shows.

use crate::{
    model::Model,
    theme::Wallpaper,
    ui::asset,
    wallpaper::{RenderedWallpaper, faces::Wanted},
};
use crowbar_theme::wallpaper::{Ground, Setup, Veil};
use crowbar_ui::{
    SampleWallpaper, UiPalette,
    lock_screen::{Face, Geometry},
};
use gpui::{App, DevicePixels, Entity, ImgResourceLoader, RenderImage, Size, Window, px};
use std::sync::Arc;

struct Display {
    logical: (f32, f32),
    physical: Size<DevicePixels>,
}

struct Choice {
    wallpaper: SampleWallpaper,
    artwork: Option<Wallpaper>,
}

fn choice(
    picture: Option<&RenderedWallpaper>,
    native: Option<Arc<RenderImage>>,
    (ground, artwork): (Option<Ground>, Wallpaper),
    (setup, veil): (&Setup, Option<Veil>),
    physical: Size<DevicePixels>,
) -> Choice {
    let image = picture.map(|picture| {
        native.map_or_else(
            || (picture.image.clone(), picture.info.own_size()),
            |image| (image, (physical.width.0 as u32, physical.height.0 as u32)),
        )
    });
    let ground = ground.filter(|_| image.is_none());
    Choice {
        artwork: (image.is_none() && ground.is_none()).then_some(artwork),
        wallpaper: SampleWallpaper {
            image,
            ground,
            fit: setup.adjustments.fit,
            veil,
            display: Some(physical.width.0 as f32),
            arriving: None,
        },
    }
}

fn choices(m: &Model, physical: Size<DevicePixels>) -> Vec<Choice> {
    let Some(active) = m.themes.as_ref().map(|catalog| &catalog.active) else {
        return Vec::new();
    };
    let picture = m.lock_wallpaper.as_ref();
    let own = active.lock_screen.wallpaper.as_ref().filter(|own| {
        own.setup.plain.is_some() || m.lock_wallpaper_info.as_ref() == picture.map(|picture| &picture.info)
    });
    let own = own.map(|own| {
        let shared = m.wallpaper.as_ref().filter(|desktop| {
            own.setup.adjustments.fit == active.wallpaper.adjustments.fit
                && picture.is_some_and(|picture| picture.original == desktop.original)
        });
        choice(
            picture,
            m.lock_native
                .image(physical)
                .or_else(|| shared.and_then(|_| m.native.image(physical))),
            (own.ground(&active.colors), own.builtin),
            (&own.setup, own.veil(&active.colors)),
            physical,
        )
    });
    let desktop = choice(
        m.wallpaper.as_ref(),
        m.native.image(physical),
        (active.ground(), active.builtin_wallpaper),
        (&active.wallpaper, active.veil()),
        physical,
    );
    own.into_iter().chain([desktop]).collect()
}

fn load(choices: Vec<Choice>, cx: &mut App) -> Result<SampleWallpaper, Wallpaper> {
    for mut choice in choices {
        let Some(artwork) = choice.artwork else {
            return Ok(choice.wallpaper);
        };
        let loaded = cx.fetch_asset::<ImgResourceLoader>(&asset(artwork.asset_name()).into());
        if let Ok(image) = loaded.ok_or(artwork)? {
            let size = image.size(0);
            choice.wallpaper.image = Some((image, (size.width.0 as u32, size.height.0 as u32)));
            return Ok(choice.wallpaper);
        }
    }
    Ok(SampleWallpaper::default())
}

fn displays(model: &Entity<Model>, cx: &mut App) -> Vec<Display> {
    let mut found = Vec::new();
    if let Some(window) = model.read(cx).lock {
        let _ = window.update(cx, |_, window, cx| {
            let size = window.viewport_size();
            let physical = window.display(cx).and_then(|display| display.physical_size());
            found.push(Display {
                logical: (size.width.into(), size.height.into()),
                physical: physical.unwrap_or_else(|| size.to_device_pixels(window.scale_factor())),
            });
        });
    }
    for display in cx.displays() {
        let size = display.bounds().size;
        found.push(Display {
            logical: (size.width.into(), size.height.into()),
            physical: display
                .physical_size()
                .unwrap_or_else(|| size.map(|edge| DevicePixels((edge / px(1.)) as i32))),
        });
    }
    found.retain(|display| display.logical.0 >= 1. && display.logical.1 >= 1. && display.physical.width.0 > 0);
    found
}

fn geometry(m: &Model, display: (f32, f32)) -> Geometry {
    let layout = m
        .themes
        .as_ref()
        .map_or_default(|catalog| catalog.active.lock_screen.layout);
    Geometry::new(layout, display, m.time_format)
}

/// The lock screen on the plain canvas color, for as long as none is ready.
pub(crate) fn plain(m: &Model, display: (f32, f32)) -> Face {
    let palette = m.palette();
    Face::plain(geometry(m, display), palette.ui, palette.style)
}

/// Makes the lock screen of every display ready, away from the frames, so that it opens finished.
/// It keeps the last one until the next is ready. A preview never reaches it.
pub(crate) fn prepare(model: &Entity<Model>, cx: &mut App) {
    if model.read(cx).trial_sequence.is_some() || model.read(cx).themes.is_none() {
        return;
    }
    let (mut wanted, mut waiting) = (Vec::new(), None);
    for display in displays(model, cx) {
        let wallpaper = match load(choices(model.read(cx), display.physical), cx) {
            Ok(wallpaper) => wallpaper,
            Err(artwork) => {
                waiting = Some(artwork);
                break;
            }
        };
        let m = model.read(cx);
        let Some(active) = m.themes.as_ref().map(|catalog| &catalog.active) else {
            return;
        };
        wanted.push(Wanted {
            geometry: geometry(m, display.logical),
            palette: UiPalette::from_active(active),
            style: active.contrast.surface_style(active.visuals),
            wallpaper,
        });
    }
    model.update(cx, |m, _| match waiting {
        Some(artwork) => m.lock_faces.wait_for(artwork),
        None => m.lock_faces.want(wanted),
    });
    make_next(model, cx);
}

fn make_next(model: &Entity<Model>, cx: &mut App) {
    let Some(wanted) = model.update(cx, |m, _| m.lock_faces.start()) else {
        return;
    };
    let made = cx.background_executor().spawn(async move { wanted.face() });
    let model = model.clone();
    cx.spawn(async move |cx| {
        let face = made.await;
        cx.update(|cx| {
            let gone = model.update(cx, |m, _| m.lock_faces.finish(face));
            if let Some(window) = model.read(cx).lock {
                let _ = window.update(cx, |_, window, _| {
                    for image in gone {
                        let _ = window.drop_image(image);
                    }
                    window.refresh();
                });
            }
            make_next(&model, cx);
        });
    })
    .detach();
}

/// Draws `window` again when artwork the lock screen waits for is loaded, and then uses it.
pub(crate) fn follow_artwork(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let Some(artwork) = model.read(cx).lock_faces.waiting() else {
        return;
    };
    let loaded = window.use_asset::<ImgResourceLoader>(&asset(artwork.asset_name()).into(), cx);
    if loaded.is_some() {
        let model = model.clone();
        cx.defer(move |cx| prepare(&model, cx));
    }
}
