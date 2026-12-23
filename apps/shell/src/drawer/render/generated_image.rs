use super::*;
use crate::agent::types::{GeneratedImageCard, ImageLaunch};
use crate::drawer::{focus::reveal_on_focus, selection};
use crowbar_protocol::lever::{
    GeneratedImageSource, GeneratedImageTarget, GeneratedImageWire, OpenGeneratedImage, THUMBNAIL_MAX_EDGE,
};

fn source_label(source: &GeneratedImageSource) -> String {
    match source {
        GeneratedImageSource::Provider(name) => format!("Provider · {name}"),
        GeneratedImageSource::Harness(name) => format!("Harness · {name}"),
    }
}

fn image_description(image: &GeneratedImageWire) -> String {
    format!(
        "generated image, {} by {} pixels, Model {}, {}",
        image.width,
        image.height,
        image.model,
        source_label(&image.source),
    )
}

pub(super) fn image_notice(launch: ImageLaunch) -> Option<&'static str> {
    match launch {
        ImageLaunch::Ready => None,
        ImageLaunch::Opening(_) => Some("Opening…"),
        ImageLaunch::Missing => Some("The original image was moved or deleted."),
        ImageLaunch::Changed => Some("The original image has changed. It wasn’t opened."),
        ImageLaunch::Unavailable => Some("Couldn’t open the image. Try again."),
    }
}

impl AgentSurface {
    pub(super) fn generated_image(
        &self,
        thread: Option<&str>,
        card: &GeneratedImageCard,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let image = &card.image;
        let key = format!("generated:{}", image.id);
        let thumbnail = self.cached_preview(&key, || selection::generated_thumbnail(&image.thumbnail_base64));
        let edge = THUMBNAIL_MAX_EDGE as f32;
        let scale = edge / image.width.max(image.height).max(1) as f32;
        let width = (image.width as f32 * scale).clamp(style::CONTROL, edge);
        let height = (image.height as f32 * scale).clamp(style::CONTROL, edge);
        let enabled = thread.is_some() && !matches!(card.launch, ImageLaunch::Opening(_));
        let description = image_description(image);
        let mut control = |target, label: String| {
            let action = ThreadAction::OpenGeneratedImage(OpenGeneratedImage {
                thread: thread.unwrap_or_default().to_owned(),
                id: image.id.clone(),
                target,
            });
            let id = controls::control_id(&action);
            let click = action.clone();
            let enter = action.clone();
            div()
                .id(SharedString::from(id.clone()))
                .relative()
                .role(Role::Button)
                .aria_label(label)
                .aria_disabled(!enabled)
                .max_w_full()
                .min_h(p.grow(style::CONTROL))
                .border_2()
                .border_color(transparent_black())
                .rounded(px(style::RADIUS_M))
                .flex()
                .items_center()
                .justify_center()
                .text_size(p.interface.px(style::UI))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(style::accent_ink(p)))
                .focus(style::button_focus(p))
                .child(self.thread_control(id))
                .when(thread.is_some(), |button| {
                    reveal_on_focus(button, &[scroll], window, cx)
                        .when(enabled, |button| {
                            button
                                .cursor_pointer()
                                .hover(move |s| s.bg(rgb(style::hover_fill(p))).underline())
                                .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
                        })
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            if enabled {
                                this.action(enter.clone(), w, cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                            if matches!(event.keystroke.key.as_str(), "space" | "enter")
                                && event.keystroke.modifiers == Modifiers::default()
                            {
                                cx.stop_propagation();
                                if enabled && !event.is_held {
                                    this.action(action.clone(), w, cx);
                                }
                            }
                        }))
                })
        };
        let preview = control(GeneratedImageTarget::Viewer, format!("Open in Viewer, {description}"))
            .flex_col()
            .p(px(2.))
            .gap(px(4.))
            .child(
                div()
                    .relative()
                    .w(px(width))
                    .max_w_full()
                    .h(px(height))
                    .rounded(px(style::RADIUS_S))
                    .overflow_hidden()
                    .bg(rgb(p.surface))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(p.muted))
                    .child(match thumbnail {
                        Some(render) => img(render)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        None => "Preview unavailable".into_any_element(),
                    })
                    .child(style::picture_edge(p, style::RADIUS_S)),
            )
            .child("Open in Viewer");
        let files = control(GeneratedImageTarget::Files, format!("Reveal in Files, {description}"))
            .px(px(6.))
            .child("Reveal in Files");
        let format = match image.mime_type.as_str() {
            "image/jpeg" => "JPEG",
            "image/webp" => "WebP",
            _ => "PNG",
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted))
            .child(preview)
            .child(
                div()
                    .w_full()
                    .pl(px(4.))
                    .child(
                        div()
                            .text_color(rgb(p.text))
                            .child(format!("{} × {} · {format}", image.width, image.height)),
                    )
                    .child(div().child(format!("Model · {}", image.model)))
                    .child(div().child(source_label(&image.source))),
            )
            .child(files)
            .when_some(image_notice(card.launch), |d, text| {
                d.child(
                    div()
                        .id(SharedString::from(format!("image-notice:{}", image.id)))
                        .role(Role::Status)
                        .aria_label(text)
                        .max_w_full()
                        .pl(px(4.))
                        .text_color(rgb(p.text))
                        .child(text),
                )
            })
    }
}
