// SPDX-License-Identifier: MIT

use crate::{
    model::Model,
    theme::Wallpaper,
    theme_catalog::Recovery,
    ui::asset,
    wallpaper::{
        RenderedWallpaper,
        faces::{Picture, Screen, Wanted},
    },
};
use crowbar_theme::{
    ActiveTheme,
    style::SurfaceStyle,
    wallpaper::{Ground, Setup, Veil},
};
use crowbar_ui::{
    SampleWallpaper, UiPalette,
    lock_screen::{Face, Geometry},
};
use gpui::{App, DevicePixels, DisplayId, Entity, ImgResourceLoader, PlatformDisplay, RenderImage, Size, Window, px};
use std::{rc::Rc, sync::Arc};

struct Choice {
    picture: Picture,
    wallpaper: SampleWallpaper,
}

fn choice(
    supplied: Option<&RenderedWallpaper>,
    native: Option<Arc<RenderImage>>,
    (ground, artwork): (Option<Ground>, Wallpaper),
    (setup, veil): (&Setup, Option<Veil>),
    physical: Size<DevicePixels>,
) -> Choice {
    let picture = match (supplied, ground) {
        (Some(supplied), _) => Picture::Supplied(supplied.info.clone()),
        (None, Some(_)) => Picture::Plain,
        (None, None) => Picture::Builtin(artwork),
    };
    let image = supplied.map(|picture| {
        native.map_or_else(
            || (picture.image.clone(), picture.info.own_size()),
            |image| (image, (physical.width.0 as u32, physical.height.0 as u32)),
        )
    });
    let ground = ground.filter(|_| image.is_none());
    Choice {
        picture,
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

fn load(choices: Vec<Choice>, cx: &mut App) -> Result<Choice, Wallpaper> {
    for mut choice in choices {
        let Picture::Builtin(artwork) = choice.picture else {
            return Ok(choice);
        };
        let loaded = cx.fetch_asset::<ImgResourceLoader>(&asset(artwork.asset_name()).into());
        if let Ok(image) = loaded.ok_or(artwork)? {
            let size = image.size(0);
            choice.wallpaper.image = Some((image, (size.width.0 as u32, size.height.0 as u32)));
            return Ok(choice);
        }
    }
    Ok(Choice {
        picture: Picture::Plain,
        wallpaper: SampleWallpaper::default(),
    })
}

fn physical(display: &dyn PlatformDisplay) -> Size<DevicePixels> {
    let logical = display.bounds().size;
    display
        .physical_size()
        .unwrap_or_else(|| logical.map(|edge| DevicePixels((edge / px(1.)) as i32)))
}

fn screens(m: &Model, cx: &App) -> Vec<Screen> {
    let screen = |display: Rc<dyn PlatformDisplay>| {
        let physical = physical(&*display);
        let measured = m.lock_faces.screen(display.id());
        measured
            .filter(|screen| screen.physical == physical)
            .or_else(|| Screen::new(display.bounds().size, physical))
    };
    cx.displays().into_iter().filter_map(screen).collect()
}

fn geometry(active: &ActiveTheme, m: &Model, display: (f32, f32)) -> Geometry {
    Geometry::new(active.lock_screen.layout, display, m.time_format).saying(&m.lock_time)
}

fn style(active: &ActiveTheme) -> SurfaceStyle {
    active.contrast.surface_style(active.visuals)
}

pub(crate) fn plain(m: &Model, display: (f32, f32), cx: &App) -> Face {
    let active = if m.trial_sequence.is_some() && cx.has_global::<Recovery>() {
        m.committed_appearance(cx).saved.catalog.active
    } else {
        let shown = m.themes.as_ref().map(|catalog| catalog.active.clone());
        shown.unwrap_or_else(ActiveTheme::fallback)
    };
    Face::plain(
        geometry(&active, m, display),
        UiPalette::from_active(&active),
        style(&active),
    )
}

pub(crate) fn prepare(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    if m.trial_sequence.is_some() {
        if cx.has_global::<Recovery>() {
            let saved = [
                m.committed_appearance(cx).saved.wallpaper,
                m.lock_wallpaper_info.clone(),
            ];
            let gone = model.update(cx, |m, _| m.lock_faces.keep(&saved));
            redraw(model, gone, cx);
        }
        return;
    }
    if m.themes.is_none() {
        return;
    }
    let (mut wanted, mut waiting) = (Vec::new(), None);
    for screen in screens(model.read(cx), cx) {
        let Choice { picture, mut wallpaper } = match load(choices(model.read(cx), screen.physical), cx) {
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
            picture,
            geometry: geometry(active, m, screen.logical),
            palette: UiPalette::from_active(active),
            style: style(active),
            wallpaper,
        });
    }
    let gone = model.update(cx, |m, _| match waiting {
        Some(artwork) => m.lock_faces.wait_for(artwork),
        None => m.lock_faces.want(wanted),
    });
    redraw(model, gone, cx);
    make_next(model, cx);
}

fn redraw(model: &Entity<Model>, gone: Vec<Arc<RenderImage>>, cx: &mut App) {
    if let Some(window) = model.read(cx).lock {
        let _ = window.update(cx, |_, window, _| {
            for image in gone {
                let _ = window.drop_image(image);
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
            redraw(&model, gone, cx);
            make_next(&model, cx);
        });
    })
    .detach();
}

pub(crate) fn follow_window(model: &Entity<Model>, display: Option<DisplayId>, window: &mut Window, cx: &mut App) {
    let display = display.and_then(|id| cx.find_display(id));
    let measured = display.is_some_and(|display| {
        Screen::new(window.viewport_size(), physical(&*display))
            .is_some_and(|screen| model.update(cx, |m, _| m.lock_faces.measure(display.id(), screen)))
    });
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
