// SPDX-License-Identifier: MIT
//! The icons of the apps the launcher and the dock show.

use gpui::{prelude::*, *};
use std::{collections::HashMap, sync::Arc};

use crate::{
    catalog::{self, symbol_named},
    launcher_client,
};
use crowbar_actions::apps::WEBSITE_ICON;
use crowbar_protocol::launcher::AppOffer;
use crowbar_ui::{Icon, UiPalette};

fn symbol(app: &catalog::AppEntry, packed: bool) -> Option<Icon> {
    if packed {
        Icon::native(&app.id)
    } else {
        app.builtin_icon()
    }
}

/// The image that stands for an app, unless one of the shell's own symbols does.
pub(crate) fn picture<'a>(
    app: &catalog::AppEntry,
    icons: &'a Icons,
    packed: bool,
) -> Option<&'a (Arc<Vec<u8>>, Arc<RenderImage>)> {
    icons.get(&app.icon_name).filter(|_| symbol(app, packed).is_none())
}

/// An app's icon: the shell's own for one of Base's apps, in `color`; the
/// one its entry names, in its own colours; or the symbol for a website or for
/// any app.
pub(crate) fn app_icon(app: &catalog::AppEntry, icons: &Icons, p: UiPalette, color: u32, size: f32) -> AnyElement {
    match picture(app, icons, p.icons.packed) {
        Some((_, image)) => img(image.clone()).size(px(size)).into_any_element(),
        None => p.icon(app.symbol(), color, size).into_any_element(),
    }
}

const PLATE: u32 = 0xee_f3f6;
const ON_A_PLATE: f32 = 0.72;

pub(crate) fn offer_icon(offer: &AppOffer, icons: &Icons, p: UiPalette, color: u32, size: f32) -> AnyElement {
    let picture = icons.get(&offer.icon).filter(|_| offer.icon != WEBSITE_ICON);
    let Some((_, image)) = picture else {
        return p.icon(symbol_named(&offer.icon), color, size).into_any_element();
    };
    let on_plate = offer.plate && p.is_dark;
    let name = format!("Picture of {}", offer.title);
    div()
        .debug_selector(move || name)
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size * 0.22))
        .when(on_plate, |place| place.bg(rgb(PLATE)))
        .child(img(image.clone()).size(px(if offer.plate { size * ON_A_PLATE } else { size })))
        .into_any_element()
}

/// The icons of launcher entries and of the apps Software offers, each with
/// the pixels it was made from, by the name an entry or an offer gives it.
pub(crate) type Icons = HashMap<String, (Arc<Vec<u8>>, Arc<RenderImage>)>;

/// The image for straight RGBA pixels `ICON_EDGE` on a side.
fn icon_image(rgba: &[u8]) -> Option<Arc<RenderImage>> {
    let edge = launcher_client::ICON_EDGE as u32;
    crowbar_ui::render_image_from_rgba(edge, edge, rgba.to_vec())
}

/// Takes the icons of a new catalog, keeping each image whose pixels have
/// not changed. Returns the images no longer used, to be dropped.
pub(crate) fn next_icons(current: &mut Icons, new: HashMap<String, Arc<Vec<u8>>>) -> Vec<Arc<RenderImage>> {
    let mut old = std::mem::take(current);
    let mut gone = Vec::new();
    for (name, rgba) in new {
        let image = match old.remove(&name) {
            Some((was, image)) if was == rgba => Some(image),
            Some((_, image)) => {
                gone.push(image);
                icon_image(&rgba)
            }
            None => icon_image(&rgba),
        };
        if let Some(image) = image {
            current.insert(name, (rgba, image));
        }
    }
    gone.extend(old.into_values().map(|(_, image)| image));
    gone
}

type WindowImages = HashMap<String, (String, Arc<Vec<u8>>)>;

pub(crate) struct WindowIcons(async_channel::Sender<WindowImages>);

impl WindowIcons {
    pub(crate) fn new(compositor: &crate::compositor::CompositorClient) -> Self {
        let (tx, rx) = async_channel::bounded::<WindowImages>(1);
        if let Ok(adapter) = compositor.adapter().cloned() {
            std::thread::spawn(move || {
                let mut sent = WindowImages::new();
                while let Ok(images) = rx.recv_blocking() {
                    sent.retain(|id, _| {
                        if images.contains_key(id) {
                            return true;
                        }
                        let _ = adapter.window_icon(id, "");
                        false
                    });
                    for (id, icon) in images {
                        if sent.get(&id) == Some(&icon) {
                            continue;
                        }
                        if let Some(rgba) = window_pixels(&icon.1)
                            && adapter.window_icon(&id, &rgba).is_ok()
                        {
                            sent.insert(id, icon);
                        }
                    }
                }
            });
        }
        Self(tx)
    }

    pub(crate) fn update(
        &self,
        clients: &[crate::compositor::Client],
        apps: &[catalog::AppEntry],
        icons: &Icons,
        packed: bool,
    ) {
        let images = clients
            .iter()
            .filter_map(|client| {
                let entry = catalog::icon_entry(apps, &client.class)?;
                let (pixels, _) = picture(entry, icons, packed)?;
                Some((client.address.clone(), (client.class.clone(), pixels.clone())))
            })
            .collect();
        let _ = self.0.force_send(images);
    }
}

fn window_pixels(rgba: &[u8]) -> Option<String> {
    use std::fmt::Write;
    let edge = launcher_client::ICON_EDGE as u32;
    let source = image::RgbaImage::from_raw(edge, edge, rgba.to_vec())?;
    let small = image::imageops::resize(&source, 16, 16, image::imageops::FilterType::Triangle);
    let mut text = String::with_capacity(2048);
    for byte in small.as_raw() {
        write!(&mut text, "{byte:02x}").ok()?;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{Icons, next_icons};
    use crate::launcher_client::ICON_EDGE;
    use std::{collections::HashMap, sync::Arc};

    #[test]
    fn an_icon_is_made_once_and_dropped_when_it_changes_or_goes() {
        let pixels = |v: u8| Arc::new(vec![v; ICON_EDGE * ICON_EDGE * 4]);
        let mut icons = Icons::new();
        let catalog = |list: &[(&str, u8)]| -> HashMap<String, Arc<Vec<u8>>> {
            list.iter().map(|(name, v)| (name.to_string(), pixels(*v))).collect()
        };
        assert!(next_icons(&mut icons, catalog(&[("a", 1), ("b", 2)])).is_empty());
        let (a, b) = (icons["a"].1.clone(), icons["b"].1.clone());
        assert!(next_icons(&mut icons, catalog(&[("a", 1), ("b", 2)])).is_empty());
        assert!(Arc::ptr_eq(&icons["a"].1, &a));
        let gone = next_icons(&mut icons, catalog(&[("a", 3)]));
        assert_eq!(gone.len(), 2);
        assert!(gone.iter().any(|g| Arc::ptr_eq(g, &a)) && gone.iter().any(|g| Arc::ptr_eq(g, &b)));
        assert!(!Arc::ptr_eq(&icons["a"].1, &a));
        assert_eq!(icons.len(), 1);
    }
}
