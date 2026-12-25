// SPDX-License-Identifier: MIT

use crowbar_ui::{Icon, UiPalette, render_image_from_rgba};
use crowbaros_software::calls::icons;
use crowbaros_software::model::item::{IconRef, Symbol};
use gpui::{App, Asset, Div, ImageCacheError, RenderImage, Window, div, img, prelude::*, px, rgb};
use std::sync::Arc;

const LARGEST: f32 = 256.;
const PLATE: u32 = 0xee_f3f6;
const ON_A_PLATE: f32 = 0.72;
const CORNER: f32 = 0.22;

struct Logo;

impl Asset for Logo {
    type Source = (IconRef, u32);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(source: Self::Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        drawn(source)
    }
}

async fn drawn((icon, edge): (IconRef, u32)) -> Result<Arc<RenderImage>, ImageCacheError> {
    icons::draw(&icon, edge)
        .and_then(|pixels| render_image_from_rgba(edge, edge, pixels))
        .ok_or_else(|| ImageCacheError::Asset("no icon".into()))
}

fn place(edge: f32) -> Div {
    div()
        .flex_none()
        .size(px(edge))
        .rounded(px(edge * CORNER))
        .flex()
        .items_center()
        .justify_center()
}

pub(super) fn symbol(icon: Icon, edge: f32, p: UiPalette) -> Div {
    place(edge).bg(rgb(p.surface)).child(p.icon(icon, p.muted, edge * 0.55))
}

pub(super) fn sign(icon: Icon, ink: u32, p: UiPalette) -> Div {
    place(28.).child(p.icon(icon, ink, 24.))
}

pub(super) fn logo(icon: &IconRef, edge: f32, p: UiPalette, w: &mut Window, cx: &mut App) -> Div {
    let on_plate = matches!(icon, IconRef::File { plate: true, .. });
    let drawn = if on_plate { edge * ON_A_PLATE } else { edge };
    let pixels = (drawn * w.scale_factor()).ceil().min(LARGEST) as u32;
    let image = match icon {
        IconRef::Symbol(_) => None,
        icon => w.use_asset::<Logo>(&(icon.clone(), pixels), cx).and_then(Result::ok),
    };
    match image {
        Some(image) => place(edge)
            .when(on_plate && p.is_dark, |place| place.bg(rgb(PLATE)))
            .child(img(image).size(px(drawn))),
        None => symbol(
            match icon {
                IconRef::Symbol(Symbol::Package) => Icon::Package,
                IconRef::Symbol(Symbol::App) | IconRef::File { .. } | IconRef::Entry(_) => Icon::Application,
            },
            edge,
            p,
        ),
    }
}
