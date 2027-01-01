// SPDX-License-Identifier: MIT
use super::generated_image::image_notice;
use super::*;
use crate::agent::types::ImageLaunch;
use crate::drawer::lightbox::{LargerPicture, LightboxSource, LightboxState, PICTURE_REMOVED};
use crowbar_protocol::lever::{THUMBNAIL_MAX_EDGE, VIEWED_COPY_MAX_EDGE};

const PADDING: f32 = 12.;
const GAP: f32 = 8.;
/// Room for the title beside the controls, however small the pictures are.
const LEAST_WIDTH: f32 = 336.;
const LEAST_HEIGHT: f32 = 120.;

/// `size` made to fit in `room`, never larger than it is.
fn fit(size: (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let scale = (room.0 / size.0.max(1.)).min(room.1 / size.1.max(1.)).clamp(0., 1.);
    ((size.0 * scale).max(1.), (size.1 * scale).max(1.))
}

fn shown_size(item: &LightboxSource, room: (f32, f32)) -> (f32, f32) {
    let (width, height) = item.size();
    let edge = VIEWED_COPY_MAX_EDGE as f32;
    fit(fit((width as f32, height as f32), (edge, edge)), room)
}

/// The room every picture of the view is drawn in, so the controls stay in
/// place from one to the next.
fn frame_size(items: &[LightboxSource], room: (f32, f32)) -> (f32, f32) {
    let least = (LEAST_WIDTH.min(room.0), LEAST_HEIGHT.min(room.1));
    items
        .iter()
        .map(|item| shown_size(item, room))
        .fold(least, |frame, size| (frame.0.max(size.0), frame.1.max(size.1)))
}

impl AgentSurface {
    /// The thumbnail that stands in for the larger picture.
    fn lightbox_preview(&self, item: &LightboxSource) -> Option<std::sync::Arc<RenderImage>> {
        match item {
            LightboxSource::Staged(_) => None,
            LightboxSource::Attachment { attachment, .. } => attachment
                .thumbnail_base64
                .as_deref()
                .and_then(|data| self.cached_thumbnail(&format!("att-{}", attachment.id), data)),
            LightboxSource::Viewed { thread, image } => self.viewed_thumbnail(thread, image, None),
        }
    }

    fn lightbox_picture(&self, view: &LightboxState, item: &LightboxSource, room: (f32, f32), p: Palette) -> Div {
        let frame = frame_size(&view.items, room);
        let full = shown_size(item, room);
        let (image, size) = match &view.image {
            Some(image) => (Some(image.clone()), full),
            None => {
                let edge = 2. * THUMBNAIL_MAX_EDGE as f32;
                (self.lightbox_preview(item), fit(full, (edge, edge)))
            }
        };
        let (width, height) = item.size();
        div()
            .w_full()
            .h(px(frame.1))
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .child(
                div()
                    .id("lightbox-picture")
                    .relative()
                    .role(Role::Image)
                    .aria_label(format!("{}, {width} by {height} pixels", item.title()))
                    .w(px(size.0))
                    .h(px(size.1))
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|picture| match image {
                        Some(image) => picture
                            .child(img(image).size_full().object_fit(ObjectFit::Contain))
                            .child(style::picture_edge(p, 0.)),
                        None if view.larger == LargerPicture::Loading => picture,
                        None => picture.child(icon("image", p.muted, 24.)),
                    }),
            )
    }

    /// Puts the picture in front in the message box. While it cannot, the
    /// button stays in reach and says why.
    fn lightbox_quote(
        &self,
        view: &LightboxState,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let refusal = self.lightbox_quote_refusal(cx);
        let tip = refusal
            .as_ref()
            .map_or_else(|| "Quote".into(), |reason| format!("Quote\n{reason}"));
        let tip = style::Tip::new(tip, p).live("lightbox-quote-tip", window, cx);
        let off = refusal.is_some();
        let button = style::icon_control("lightbox-quote", "Quote".into(), !off, p)
            .aria_disabled(off)
            .when_some(refusal, StatefulInteractiveElement::aria_description)
            .track_focus(&view.focus.quote)
            .tooltip(move |_, _| tip.clone().into())
            .opacity(1.)
            .child(icon("quote", p.muted, 16.).when(off, |glyph| glyph.opacity(0.4)))
            .child(self.visible_control("lightbox-quote".into()));
        activate_once(button, Self::quote_lightbox, cx)
    }

    fn lightbox_header(
        &self,
        view: &LightboxState,
        item: &LightboxSource,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let total = view.items.len();
        let place = view.index + 1;
        let title = item.title();
        let button =
            |id: &'static str, glyph: &'static str, label: &'static str, enabled: bool, focus: &FocusHandle| {
                style::icon_button(id, glyph, label, enabled, p)
                    .aria_disabled(!enabled)
                    .track_focus(focus)
                    .child(self.visible_control(id.to_owned()))
            };
        let opening = matches!(view.launch, ImageLaunch::Opening(_));
        div()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(GAP))
            .child(
                div()
                    .id("lightbox-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .tooltip({
                        let title = title.clone();
                        move |_, cx| cx.new(|_| style::Tip::new(title.clone(), p)).into()
                    })
                    .child(title),
            )
            .when(view.original, |header| {
                let open = button(
                    "lightbox-viewer",
                    "pop-out",
                    "Open in Viewer",
                    !opening,
                    &view.focus.viewer,
                );
                header.child(activate_once(open, |this, _, cx| this.open_lightbox_original(cx), cx))
            })
            .when(total > 1, |header| {
                let previous = button(
                    "lightbox-prev",
                    "chevron-left",
                    "Previous image",
                    view.has_previous(),
                    &view.focus.previous,
                );
                let next = button(
                    "lightbox-next",
                    "chevron-right",
                    "Next image",
                    view.has_next(),
                    &view.focus.next,
                );
                header.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(activate_button(
                            previous,
                            |this, w, cx| this.step_lightbox(-1, w, cx),
                            cx,
                        ))
                        .child(
                            div()
                                .id("lightbox-count")
                                .role(Role::Status)
                                .aria_label(format!("{place} of {total}"))
                                .font(tabular_font(p.interface))
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .whitespace_nowrap()
                                .child(format!("{place} / {total}")),
                        )
                        .child(activate_button(next, |this, w, cx| this.step_lightbox(1, w, cx), cx)),
                )
            })
            .when(view.offers_quote(), |header| {
                header.child(self.lightbox_quote(view, p, window, cx))
            })
            .child(activate_button(
                button("lightbox-close", "close", "Close", true, &view.focus.close),
                AgentSurface::close_lightbox,
                cx,
            ))
    }

    /// One line under the picture: what is wrong or under way, or else the
    /// picture's size.
    fn lightbox_footer(
        &self,
        view: &LightboxState,
        item: &LightboxSource,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (width, height) = item.size();
        let refused = view
            .focus
            .quote
            .is_focused(window)
            .then(|| match view.larger {
                LargerPicture::Shown => self.lightbox_quote_refusal(cx),
                _ => self.pictures_refused_here(cx),
            })
            .flatten();
        let about_quote = view.notice.clone().or(refused);
        let told = about_quote.is_some();
        let notice: Option<SharedString> =
            match (about_quote.or(image_notice(view.launch).map(Into::into)), &view.larger) {
                (Some(notice), _) => Some(notice),
                (None, LargerPicture::Loading) => Some("Loading full resolution…".into()),
                (None, LargerPicture::Removed) => Some(PICTURE_REMOVED.into()),
                (None, LargerPicture::Failed(message)) => Some(message.clone()),
                (None, LargerPicture::Shown) => None,
            };
        let quiet = match view.launch {
            _ if told => false,
            ImageLaunch::Ready => matches!(view.larger, LargerPicture::Loading | LargerPicture::Shown),
            ImageLaunch::Opening(_) => true,
            ImageLaunch::Missing | ImageLaunch::Changed | ImageLaunch::Unavailable => false,
        };
        div()
            .w_full()
            .flex_none()
            .min_h(p.interface.line(18.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(6.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(if quiet { p.muted } else { p.text }))
            .child(match notice {
                Some(notice) => div()
                    .id("lightbox-notice")
                    .role(Role::Status)
                    .aria_label(notice.clone())
                    .max_w_full()
                    .child(notice)
                    .into_any_element(),
                None => format!("{width} × {height}").into_any_element(),
            })
            .when(view.can_retry(), |footer| {
                let retry = div()
                    .id("lightbox-retry")
                    .role(Role::Button)
                    .aria_label("Try again")
                    .track_focus(&view.focus.retry)
                    .relative()
                    .flex_none()
                    .min_h(p.grow(24.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(style::accent_ink(p)))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).underline())
                    .focus(style::button_focus(p))
                    .child(self.visible_control("lightbox-retry".into()))
                    .child("Try again");
                footer.child(activate_button(retry, AgentSurface::retry_lightbox, cx))
            })
    }

    /// The full-size view of a picture in the thread or the message box. The
    /// keyboard stays inside it until it closes.
    pub(super) fn lightbox_layer(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<Deferred> {
        let view = self.lightbox()?;
        let item = view.item()?;
        let viewport = window.viewport_size();
        let margin = if f32::from(viewport.width) < style::WIDE_FROM {
            12.
        } else {
            24.
        };
        let edge = 2. * (margin + PADDING + 1.);
        let line: f32 = p.interface.line(18.).into();
        let room = (
            (f32::from(viewport.width) - edge).max(1.),
            (f32::from(viewport.height) - edge - style::CONTROL - line - 2. * GAP).max(1.),
        );
        let frame = frame_size(&view.items, room);
        let title = item.title();
        let label = if view.items.len() > 1 {
            format!("{title}, {} of {}", view.index + 1, view.items.len())
        } else {
            title
        };
        let card = div()
            .id("lightbox")
            .role(Role::Dialog)
            .aria_label(label)
            .track_focus(&view.focus.view)
            .w(px(frame.0 + 2. * (PADDING + 1.)))
            .max_h_full()
            .p(px(PADDING))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                cx.stop_propagation();
                match event.keystroke.key.as_str() {
                    "escape" => this.close_lightbox(w, cx),
                    "left" => this.step_lightbox(-1, w, cx),
                    "right" => this.step_lightbox(1, w, cx),
                    _ => {}
                }
            }))
            .child(self.lightbox_header(view, item, p, window, cx))
            .child(self.lightbox_picture(view, item, room, p))
            .child(self.lightbox_footer(view, item, p, window, cx));
        let layer = div()
            .id("image-lightbox-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x0000_00b8))
            .flex()
            .items_center()
            .justify_center()
            .p(px(margin))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    this.close_lightbox(w, cx);
                }),
            )
            .child(takes_presses(&self.frame))
            .child(card);
        Some(deferred(layer).with_priority(3))
    }
}

#[cfg(test)]
mod tests {
    use super::fit;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_picture_keeps_its_shape_and_never_leaves_its_room_or_grows(
            width in 1u32..9000, height in 1u32..9000, across in 1f32..4000., down in 1f32..4000.,
        ) {
            let (w, h) = (width as f32, height as f32);
            let (shown_w, shown_h) = fit((w, h), (across, down));
            prop_assert!(shown_w <= across.max(1.) + 0.01 && shown_h <= down.max(1.) + 0.01);
            prop_assert!(shown_w <= w + 0.01 && shown_h <= h + 0.01);
            if shown_w > 1. && shown_h > 1. {
                prop_assert!((shown_w * h - shown_h * w).abs() <= 0.001 * w * h);
            }
        }
    }
}
