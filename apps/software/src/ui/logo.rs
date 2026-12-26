// SPDX-License-Identifier: MIT

use crowbar_ui::{Icon, UiPalette, render_image_from_rgba};
use crowbaros_software::calls::icons;
use crowbaros_software::model::item::{IconRef, Picture, Symbol};
use gpui::{App, Asset, Div, Global, ImageCacheError, RenderImage, Window, div, hash, img, prelude::*, px, rgb};
use std::collections::HashMap;
use std::sync::Arc;

const LARGEST: f32 = 256.;
const PLATE: u32 = 0xee_f3f6;
const ON_A_PLATE: f32 = 0.72;
const CORNER: f32 = 0.22;
pub(super) const DRAWN: &str = "an app's picture";

struct Logo;

impl Asset for Logo {
    type Source = (Picture, u32);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(source: Self::Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        drawn(source)
    }
}

#[derive(Default)]
struct LastDrawn(HashMap<u64, Arc<RenderImage>>);

impl Global for LastDrawn {}

async fn drawn((picture, edge): (Picture, u32)) -> Result<Arc<RenderImage>, ImageCacheError> {
    icons::draw(&picture, edge)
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

fn drawn_last(picture: &Picture, pixels: u32, w: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let read = w.use_asset::<Logo>(&(picture.clone(), pixels), cx);
    let key = hash(picture);
    let last = &mut cx.default_global::<LastDrawn>().0;
    match read {
        Some(Ok(image)) => {
            last.insert(key, image.clone());
            Some(image)
        }
        Some(Err(_)) => {
            last.remove(&key);
            None
        }
        None => last.get(&key).cloned(),
    }
}

pub(super) fn logo(icon: &IconRef, edge: f32, p: UiPalette, w: &mut Window, cx: &mut App) -> Div {
    let mut pictures = icon.picture.iter().chain(&icon.or_else);
    let shown = pictures.find_map(|picture| {
        let on_plate = matches!(picture, Picture::File { plate: true, .. });
        let drawn = if on_plate { edge * ON_A_PLATE } else { edge };
        let pixels = (drawn * w.scale_factor()).ceil().min(LARGEST) as u32;
        Some((drawn_last(picture, pixels, w, cx)?, drawn, on_plate))
    });
    match shown {
        Some((image, drawn, on_plate)) => place(edge)
            .when(on_plate && p.is_dark, |place| place.bg(rgb(PLATE)))
            .child(img(image).size(px(drawn)).debug_selector(|| DRAWN.into())),
        None => symbol(
            match icon.symbol {
                Symbol::App => Icon::Application,
                Symbol::Website => Icon::Browser,
                Symbol::Package => Icon::Package,
            },
            edge,
            p,
        ),
    }
}

pub(super) fn forget(picture: &Picture, cx: &mut App) {
    for pixels in 1..=LARGEST as u32 {
        cx.remove_asset::<Logo>(&(picture.clone(), pixels));
    }
}

#[cfg(test)]
pub(super) fn first_pixel(picture: &Picture, pixels: u32, cx: &mut App) -> Option<Vec<u8>> {
    let drawn = cx.fetch_asset::<Logo>(&(picture.clone(), pixels))?.ok()?;
    Some(drawn.as_bytes(0)?[..4].to_vec())
}
