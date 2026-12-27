// SPDX-License-Identifier: MIT
use super::markdown_view::ReplyPart;
use super::*;
use crate::agent::types::{ImageLaunch, PlacedVideo, ReplyVideos, VideoCard};
use crate::drawer::{focus::reveal_on_focus, selection};
use crowbar_protocol::lever::{ReplyPicture, VideoRequest, VideoStill};

/// The most room a still takes in a thread.
const STILL: (f32, f32) = (320., 240.);
/// The least room it takes, for the play mark to fit.
const LEAST: (f32, f32) = (96., 68.);
const PLAY: f32 = 44.;
/// The room around a card for its focus ring, which stays clear of the still.
const RING: f32 = 4.;

/// What the videos of a reply are drawn with.
pub(super) struct VideoView<'a> {
    pub(super) videos: ReplyVideos<'a>,
    /// The reply's thread while Lever can be asked to open its videos.
    pub(super) thread: Option<&'a str>,
    pub(super) scroll: &'a ScrollHandle,
}

/// The frame of a still: its size at most [`STILL`] and never enlarged, with
/// room for the play mark.
fn frame_size(width: u32, height: u32) -> (f32, f32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (STILL.0 / width).min(STILL.1 / height).min(1.);
    ((width * scale).max(LEAST.0), (height * scale).max(LEAST.1))
}

fn video_notice(launch: ImageLaunch) -> Option<&'static str> {
    match launch {
        ImageLaunch::Ready => None,
        ImageLaunch::Opening(_) => Some("Opening…"),
        ImageLaunch::Missing => Some("The video was moved or deleted."),
        ImageLaunch::Changed => Some("The video has changed. It wasn’t opened."),
        ImageLaunch::Unavailable => Some("Couldn’t open the video. Try again."),
    }
}

impl AgentSurface {
    /// Reads `text`, a part of a reply, with a card for each video in it.
    pub(super) fn reply_part(
        &self,
        text: &str,
        fence: &mut Option<String>,
        view: &VideoView<'_>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ReplyPart {
        let placed = view.videos.within(text);
        let embeds: Vec<_> = placed.iter().map(|video| video.range.clone()).collect();
        let mut blocks = markdown::answer_with_videos(text, fence, &embeds);
        let mut cards = Vec::new();
        for block in &mut blocks {
            let markdown::Block::Video { index, .. } = block else {
                continue;
            };
            let media = &placed[*index];
            *index = cards.len();
            match &media.card.video.picture {
                None => cards.push(self.video_card(media.card, view, p, window, cx)),
                Some(ReplyPicture::Unavailable) => {
                    *block = markdown::unavailable_picture(media.caption(), &media.path);
                }
                Some(_) => cards.push(self.reply_picture(media, view, p, window, cx)),
            }
        }
        ReplyPart { blocks, cards }
    }

    fn reply_picture(
        &self,
        media: &PlacedVideo<'_>,
        view: &VideoView<'_>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let video = &media.card.video;
        let image = match &video.picture {
            Some(ReplyPicture::Kept(image)) => Some(image),
            _ => None,
        };
        let thumbnail = image.and_then(|image| self.viewed_thumbnail(view.thread.unwrap_or_default(), image, None));
        let id = format!("picture:{}", video.id);
        let caption = media.caption();
        let label = if image.is_some() {
            format!("View full size, {caption}")
        } else {
            format!("Loading picture, {caption}")
        };
        let tip = SharedString::from(label.clone());
        let enabled = image.is_some() && view.thread.is_some();
        let frame = div()
            .relative()
            .w_full()
            .aspect_ratio(4. / 3.)
            .rounded(px(style::RADIUS_S))
            .overflow_hidden()
            .bg(rgb(p.surface))
            .flex()
            .items_center()
            .justify_center()
            .child(match thumbnail {
                Some(picture) => img(picture)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::ScaleDown)
                    .into_any_element(),
                None => icon("image", p.muted, 20.).into_any_element(),
            })
            .child(style::picture_edge(p, style::RADIUS_S));
        let button = div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!enabled)
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
            .relative()
            .w(px(crowbar_protocol::lever::THUMBNAIL_MAX_EDGE as f32 + 2. * RING))
            .max_w_full()
            .border_2()
            .border_color(transparent_black())
            .p(px(RING - 2.))
            .rounded(px(style::RADIUS_S + RING))
            .flex()
            .flex_col()
            .gap(px(4.))
            .focus(style::button_focus(p))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).underline())
            })
            .child(self.thread_control(id))
            .child(frame)
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.text))
                    .child(caption.to_owned()),
            );
        let video = video.clone();
        let thread = view.thread.map(str::to_owned);
        let button = activate_once(
            button,
            move |this, w, cx| {
                if let (Some(thread), Some(ReplyPicture::Kept(image))) = (&thread, &video.picture) {
                    this.open_lightbox_viewed(thread, &[image.clone().into()], 0, w, cx);
                }
            },
            cx,
        );
        div().w_full().min_w_0().ml(px(-RING)).child(if enabled {
            reveal_on_focus(button, &[view.scroll], window, cx)
        } else {
            button
        })
    }

    fn still(&self, id: &str, still: &VideoStill, p: Palette) -> Div {
        let picture = self.cached_preview(&format!("video:{id}"), || selection::video_still(&still.png_base64));
        let (width, height) = frame_size(still.width, still.height);
        div()
            .relative()
            .w_full()
            .aspect_ratio(width / height)
            .rounded(px(style::RADIUS_S))
            .overflow_hidden()
            .bg(rgb(p.surface))
            .flex()
            .items_center()
            .justify_center()
            .children(picture.map(|picture| {
                img(picture)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(px(style::RADIUS_S))
                    .object_fit(ObjectFit::ScaleDown)
            }))
            .child(style::picture_edge(p, style::RADIUS_S))
            .child(
                div()
                    .relative()
                    .size(px(PLAY))
                    .rounded_full()
                    .bg(rgb(p.canvas))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("play", p.text, 24.))
                    .child(style::picture_edge(p, PLAY / 2.)),
            )
    }

    /// A video in the place where the reply embeds it. It opens in Viewer.
    fn video_card(
        &self,
        card: &VideoCard,
        view: &VideoView<'_>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let video = &card.video;
        let enabled = view.thread.is_some() && !matches!(card.launch, ImageLaunch::Opening(_));
        let action = ThreadAction::OpenVideo(VideoRequest {
            thread: view.thread.unwrap_or_default().to_owned(),
            id: video.id.clone(),
        });
        let id = controls::control_id(&action);
        let label = match &video.still {
            Some(_) => format!("Play {} in Viewer", video.name),
            None => format!("Open in Viewer, {}", video.name),
        };
        let tip = SharedString::from(label.clone());
        let name = div()
            .w_full()
            .truncate()
            .text_ellipsis_middle()
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.text))
            .child(video.name.clone());
        let button = div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!enabled)
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
            .relative()
            .max_w_full()
            .border_2()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).underline())
            })
            .child(self.thread_control(id));
        let button = match &video.still {
            Some(still) => button
                .w(px(frame_size(still.width, still.height).0 + 2. * RING))
                .p(px(RING - 2.))
                .rounded(px(style::RADIUS_S + RING))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(self.still(&video.id, still, p))
                .child(name),
            None => button
                .w(px(STILL.0))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(style::RADIUS_M))
                .bg(rgb(style::block_fill(p)))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_none().child(icon("video", p.muted, 20.)))
                .child(
                    div().flex_1().min_w_0().flex().flex_col().child(name).child(
                        div()
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(style::accent_ink(p)))
                            .child("Open in Viewer"),
                    ),
                ),
        };
        let button = activate_once(
            button,
            move |this, w, cx| {
                if enabled {
                    this.action(action.clone(), w, cx);
                }
            },
            cx,
        );
        let ring = if video.still.is_some() { RING } else { 0. };
        div()
            .w_full()
            .min_w_0()
            .ml(px(-ring))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .child(if view.thread.is_some() {
                reveal_on_focus(button, &[view.scroll], window, cx)
            } else {
                button
            })
            .when_some(video_notice(card.launch), |d, text| {
                d.child(
                    div()
                        .id(SharedString::from(format!("video-notice:{}", video.id)))
                        .role(Role::Status)
                        .aria_label(text)
                        .max_w_full()
                        .pl(px(ring))
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(18.))
                        .text_color(rgb(p.text))
                        .child(text),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{LEAST, STILL, frame_size};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_still_keeps_its_shape_within_the_thread_and_leaves_room_to_play(
            width in 0u32..10_000, height in 0u32..10_000,
        ) {
            let (w, h) = frame_size(width, height);
            prop_assert!((LEAST.0..=STILL.0 + 0.01).contains(&w) && (LEAST.1..=STILL.1 + 0.01).contains(&h));
            let (width, height) = (width.max(1) as f32, height.max(1) as f32);
            if w > LEAST.0 && h > LEAST.1 {
                prop_assert!(w <= width && h <= height);
                prop_assert!((w * height - h * width).abs() <= 0.001 * width * height);
            }
        }
    }

    #[test]
    fn a_wide_and_a_tall_still_fill_the_side_that_binds() {
        assert_eq!(frame_size(640, 360), (320., 180.));
        assert_eq!(frame_size(360, 640), (135., 240.));
        assert_eq!(frame_size(200, 120), (200., 120.));
        assert_eq!(frame_size(640, 20), (320., LEAST.1));
    }
}
