// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::types::RunPicture;
use crate::drawer::{focus::reveal_on_focus, selection};
use crowbar_protocol::lever::{THUMBNAIL_MAX_EDGE, ViewedImageWire};

const TILE: (f32, f32) = (96., 68.);
/// The room around a tile for its focus ring, which stays clear of the
/// picture. Two of them make the 8 px between tiles.
const RING: f32 = 4.;
/// In line with the icon of the run above.
const INDENT: f32 = 6.;

/// The pictures an unbroken run of acts looked at.
pub(super) struct ViewedRun<'a> {
    pub(super) thread: Option<&'a str>,
    /// Tells the run's pictures from the same ones elsewhere in the drawer.
    pub(super) place: String,
    pub(super) pictures: Vec<RunPicture<'a>>,
}

/// The size a small or a very long picture is drawn at whole, or `None` for
/// one whose middle fills the tile.
fn whole_size(width: u32, height: u32) -> Option<(f32, f32)> {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let kept = (THUMBNAIL_MAX_EDGE as f32 / width.max(height)).min(1.);
    let (width, height) = (width * kept, height * kept);
    let fills = width >= TILE.0 && height >= TILE.1;
    (!fills).then(|| {
        let scale = (TILE.0 / width).min(TILE.1 / height).min(1.);
        ((width * scale).max(1.), (height * scale).max(1.))
    })
}

impl AgentSurface {
    /// The thumbnail of a picture of `thread`, cut to fill a frame of `shape`
    /// when one is given. One Lever could not read may come later.
    pub(super) fn viewed_thumbnail(
        &self,
        thread: &str,
        image: &ViewedImageWire,
        shape: Option<f32>,
    ) -> Option<std::sync::Arc<RenderImage>> {
        if image.thumbnail_base64.is_empty() {
            return None;
        }
        let key = if shape.is_some() { "viewed-tile" } else { "viewed" };
        self.cached_preview(&format!("{key}:{thread}:{}", image.id), || {
            selection::viewed_thumbnail(&image.thumbnail_base64, shape)
        })
    }

    /// The pictures under a run. Each opens full size among the others.
    pub(super) fn viewed_images_row(
        &self,
        run: &ViewedRun<'_>,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let ViewedRun {
            thread,
            place,
            pictures,
        } = run;
        let thread = thread.filter(|_| !pictures.is_empty())?;
        let images: Rc<[std::sync::Arc<ViewedImageWire>]> = pictures
            .iter()
            .filter(|picture| !picture.in_reply)
            .map(|picture| picture.image.clone())
            .collect();
        let total = images.len();
        let mut row = div().pl(px(INDENT - RING)).flex().flex_wrap();
        let mut next = 0;
        for picture in pictures {
            if picture.in_reply {
                row = row.child(
                    div()
                        .flex_none()
                        .w(px(TILE.0 + 2. * RING))
                        .h(px(TILE.1 + 2. * RING))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(18.))
                        .child(icon("reply", p.muted, 16.))
                        .child("In reply"),
                );
                continue;
            }
            let index = next;
            next += 1;
            let image = picture.image;
            let whole = whole_size(image.width, image.height);
            let shape = whole.is_none().then_some(TILE.0 / TILE.1);
            let thumbnail = self.viewed_thumbnail(thread, image, shape);
            let name = image
                .name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Image");
            let tip = SharedString::from(name.to_owned());
            let id = format!("viewed:{place}:{}:{}", picture.act, image.id);
            let (thread, images) = (thread.to_owned(), images.clone());
            let size = whole.unwrap_or(TILE);
            let tile = div()
                .id(SharedString::from(id.clone()))
                .role(Role::Button)
                .aria_label(format!("View full size, {name}, {} of {total}", index + 1))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                .relative()
                .flex_none()
                .p(px(RING - 2.))
                .border_2()
                .border_color(transparent_black())
                .rounded(px(style::RADIUS_S + RING))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(p.line)))
                .focus(style::button_focus(p))
                .child(self.thread_control(id))
                .child(
                    div()
                        .relative()
                        .w(px(TILE.0))
                        .h(px(TILE.1))
                        .rounded(px(style::RADIUS_S))
                        .overflow_hidden()
                        .bg(rgb(p.surface))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match thumbnail {
                            Some(render) => img(render)
                                .w(px(size.0))
                                .h(px(size.1))
                                .when(whole.is_none(), |image| image.rounded(px(style::RADIUS_S)))
                                .object_fit(ObjectFit::Fill)
                                .into_any_element(),
                            None => icon("image", p.muted, 20.).into_any_element(),
                        })
                        .child(style::picture_edge(p, style::RADIUS_S)),
                );
            let tile = activate_once(
                tile,
                move |this, w, cx| this.open_lightbox_viewed(&thread, &images, index, w, cx),
                cx,
            );
            row = row.child(reveal_on_focus(tile, &[scroll], window, cx));
        }
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::{TILE, whole_size};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_picture_shown_whole_keeps_its_shape_and_stays_in_the_tile(width in 0u32..20_000, height in 0u32..20_000) {
            if let Some((w, h)) = whole_size(width, height) {
                prop_assert!((1. ..=TILE.0 + 0.01).contains(&w) && (1. ..=TILE.1 + 0.01).contains(&h));
                let (width, height) = (width.max(1) as f32, height.max(1) as f32);
                prop_assert!(w <= width + 0.01 && h <= height + 0.01);
                if w > 1. && h > 1. {
                    prop_assert!((w * height - h * width).abs() <= 0.001 * width * height);
                }
            }
        }
    }

    #[test]
    fn a_screenshot_fills_its_tile_and_an_icon_or_a_strip_does_not_blur() {
        assert_eq!(whole_size(1920, 1080), None);
        assert_eq!(whole_size(800, 1400), None);
        assert_eq!(whole_size(32, 32), Some((32., 32.)));
        assert_eq!(whole_size(2400, 100), Some((96., 4.)));
    }
}
