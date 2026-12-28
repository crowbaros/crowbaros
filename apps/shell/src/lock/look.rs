// SPDX-License-Identifier: MIT

use super::{screens, sign_in_display};
use crate::{
    model::Model,
    theme::Wallpaper,
    theme_catalog::{Recovery, SavedLook},
    ui::asset,
    wallpaper::{
        RenderedWallpaper,
        faces::{Picture, Screen, Wanted},
    },
};
use crowbar_theme::{
    ActiveTheme,
    style::SurfaceStyle,
    wallpaper::{Ground, Info, Setup, Veil},
};
use crowbar_ui::{
    SampleWallpaper, UiPalette,
    lock_screen::{Face, Geometry},
};
use gpui::{App, DevicePixels, DisplayId, Entity, ImgResourceLoader, PlatformDisplay, RenderImage, Size, Window, px};
use std::{rc::Rc, sync::Arc};

struct Choice {
    pictures: Vec<Picture>,
    artwork: Option<Wallpaper>,
    wallpaper: SampleWallpaper,
}

fn picture(supplied: Option<&Info>, ground: Option<Ground>, artwork: Wallpaper) -> Picture {
    match (supplied, ground) {
        (Some(info), _) => Picture::Supplied(info.clone()),
        (None, Some(_)) => Picture::Plain,
        (None, None) => Picture::Builtin(artwork),
    }
}

fn pictures(active: &ActiveTheme, desktop: Option<&Info>, own: Option<&Info>) -> Vec<Picture> {
    let set = active.lock_screen.wallpaper.as_ref();
    let own = set.map(|set| picture(own, set.ground(&active.colors), set.builtin));
    let desktop = picture(desktop, active.ground(), active.builtin_wallpaper);
    own.into_iter().chain([desktop]).collect()
}

fn choice(
    pictures: &[Picture],
    supplied: Option<&RenderedWallpaper>,
    native: Option<Arc<RenderImage>>,
    (ground, artwork): (Option<Ground>, Wallpaper),
    (setup, veil): (&Setup, Option<Veil>),
    physical: Size<DevicePixels>,
) -> Choice {
    let image = supplied.map(|picture| {
        native.map_or_else(
            || (picture.image.clone(), picture.info.own_size()),
            |image| (image, (physical.width.0 as u32, physical.height.0 as u32)),
        )
    });
    let ground = ground.filter(|_| image.is_none());
    Choice {
        pictures: pictures.to_vec(),
        artwork: (image.is_none() && ground.is_none()).then_some(artwork),
        wallpaper: SampleWallpaper {
            image,
            ground,
            fit: setup.adjustments.fit,
            veil,
            display: None,
            arriving: None,
        },
    }
}

fn choices(m: &Model, physical: Size<DevicePixels>) -> Vec<Choice> {
    let Some(active) = m.themes.as_ref().map(|catalog| &catalog.active) else {
        return Vec::new();
    };
    let pictures = pictures(active, m.wallpaper_info.as_ref(), m.lock_wallpaper_info.as_ref());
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
            &pictures[..1],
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
        &pictures,
        m.wallpaper.as_ref(),
        m.native.image(physical),
        (active.ground(), active.builtin_wallpaper),
        (&active.wallpaper, active.veil()),
        physical,
    );
    own.into_iter().chain([desktop]).collect()
}

fn load(choices: Vec<Choice>, cx: &mut App) -> Result<Choice, Wallpaper> {
    let mut pictures = Vec::new();
    for mut choice in choices {
        let Some(artwork) = choice.artwork else {
            return Ok(choice);
        };
        let loaded = cx.fetch_asset::<ImgResourceLoader>(&asset(artwork.asset_name()).into());
        if let Ok(image) = loaded.ok_or(artwork)? {
            let size = image.size(0);
            choice.wallpaper.image = Some((image, (size.width.0 as u32, size.height.0 as u32)));
            return Ok(choice);
        }
        pictures = choice.pictures;
    }
    Ok(Choice {
        pictures,
        artwork: None,
        wallpaper: SampleWallpaper::default(),
    })
}

fn physical(display: &dyn PlatformDisplay) -> Size<DevicePixels> {
    let logical = display.bounds().size;
    display
        .physical_size()
        .unwrap_or_else(|| logical.map(|edge| DevicePixels((edge / px(1.)) as i32)))
}

pub(crate) fn pixels(display: DisplayId, cx: &App) -> Option<Size<DevicePixels>> {
    cx.find_display(display).map(|display| physical(&*display))
}

fn sizes(model: &Entity<Model>, cx: &mut App) -> Vec<Screen> {
    let first = sign_in_display(model, cx);
    let m = model.read(cx);
    let screen = |display: Rc<dyn PlatformDisplay>| {
        let physical = physical(&*display);
        let measured = m.lock_faces.screen(display.id());
        measured
            .filter(|screen| screen.physical == physical)
            .or_else(|| Screen::new(display.bounds().size, physical))
    };
    let mut displays = cx.displays();
    displays.sort_by_key(|display| Some(display.id()) != first);
    displays.into_iter().filter_map(screen).collect()
}

fn geometry(active: &ActiveTheme, m: &Model, display: (f32, f32)) -> Geometry {
    Geometry::new(active.lock_screen.layout, display, m.time_format).saying(&m.lock_time)
}

fn style(active: &ActiveTheme) -> SurfaceStyle {
    active.contrast.surface_style(active.visuals)
}

pub(crate) fn plain(m: &Model, display: (f32, f32), cx: &App) -> Face {
    let shown = || m.themes.as_ref().filter(|_| m.trial_sequence.is_none());
    let active = saved_look(cx)
        .map(|saved| saved.active)
        .or_else(|| shown().map(|catalog| catalog.active.clone()))
        .unwrap_or_else(ActiveTheme::fallback);
    Face::plain(
        geometry(&active, m, display),
        UiPalette::from_active(&active),
        style(&active),
        active.lock_screen.clock_dim,
    )
}

fn saved_look(cx: &App) -> Option<SavedLook> {
    cx.try_global::<Recovery>().and_then(Recovery::saved_look)
}

pub(crate) fn prepare(model: &Entity<Model>, cx: &mut App) {
    let saved = saved_look(cx);
    let m = model.read(cx);
    let behind = |saved: &SavedLook| saved.revision != m.appearance_revision;
    if m.trial_sequence.is_some() || saved.as_ref().is_some_and(behind) {
        if let Some(saved) = saved {
            let pictures = pictures(&saved.active, saved.wallpaper.as_ref(), saved.lock_wallpaper.as_ref());
            if let Some(gone) = model.update(cx, |m, _| m.lock_faces.keep(&pictures)) {
                redraw(&gone, cx);
            }
        }
        return;
    }
    if m.themes.is_none() {
        return;
    }
    let (mut wanted, mut waiting) = (Vec::new(), None);
    for screen in sizes(model, cx) {
        let Choice {
            pictures,
            mut wallpaper,
            ..
        } = match load(choices(model.read(cx), screen.physical), cx) {
            Ok(choice) => choice,
            Err(artwork) => {
                waiting = Some(artwork);
                break;
            }
        };
        wallpaper.display = Some(screen.physical.width.0 as f32);
        let m = model.read(cx);
        let Some(active) = m.themes.as_ref().map(|catalog| &catalog.active) else {
            return;
        };
        wanted.push(Wanted {
            pictures,
            geometry: geometry(active, m, screen.logical),
            palette: UiPalette::from_active(active),
            style: style(active),
            clock_dim: active.lock_screen.clock_dim,
            wallpaper,
        });
    }
    let gone = model.update(cx, |m, _| match waiting {
        Some(artwork) => m.lock_faces.wait_for(artwork),
        None => m.lock_faces.want(wanted),
    });
    redraw(&gone, cx);
    make_next(model, cx);
}

fn redraw(gone: &[Arc<RenderImage>], cx: &mut App) {
    for (_, screen) in screens(cx) {
        let _ = screen.update(cx, |_, window, _| {
            for image in gone {
                let _ = window.drop_image(image.clone());
            }
            window.refresh();
        });
    }
}

fn make_next(model: &Entity<Model>, cx: &mut App) {
    let Some(wanted) = model.update(cx, |m, _| m.lock_faces.start()) else {
        return;
    };
    let made = cx.background_executor().spawn(async move { wanted.finished() });
    let model = model.clone();
    cx.spawn(async move |cx| {
        let face = made.await;
        cx.update(|cx| {
            let gone = model.update(cx, |m, _| m.lock_faces.finish(face));
            redraw(&gone, cx);
            make_next(&model, cx);
        });
    })
    .detach();
}

pub(crate) fn follow_window(model: &Entity<Model>, display: DisplayId, window: &mut Window, cx: &mut App) {
    let measured = pixels(display, cx)
        .and_then(|pixels| Screen::new(window.viewport_size(), pixels))
        .is_some_and(|screen| model.update(cx, |m, _| m.lock_faces.measure(display, screen)));
    let loaded = model.read(cx).lock_faces.waiting().is_some_and(|artwork| {
        window
            .use_asset::<ImgResourceLoader>(&asset(artwork.asset_name()).into(), cx)
            .is_some()
    });
    if measured || loaded {
        let model = model.clone();
        cx.defer(move |cx| prepare(&model, cx));
    }
}
