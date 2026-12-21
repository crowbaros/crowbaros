// SPDX-License-Identifier: MIT
//! OS-wide floating Quote popover (`Super+Q`) and right-edge confirmation pill.

mod destination;
mod snapshot;
use snapshot::Snapshot as OfferedSnapshot;
#[cfg(test)]
mod destination_tests;

use std::{sync::Arc, time::Duration};

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crowbar_protocol::quote::{MAX_APP_CHARS, MAX_TITLE_CHARS, MAX_URL_CHARS, MAX_WINDOW_ID_CHARS, QuoteMetadata};

use crate::{
    agent::{AgentIntent, MAX_SEND_IMAGES, QuoteSource, QuoteTarget, StagedImage, controller::QuoteChoice},
    composer::Composer,
    compositor::{self, QuoteGesture},
    drawer,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    quote_intake::{OfferedImage, PreparedQuote, QuoteIntake},
    theme::Palette,
    ui::{Close, icon, layer, with_margin},
};

const POPOVER_WIDTH: f32 = 420.;
const POPOVER_EST_HEIGHT: f32 = 250.;
const VIEWPORT_PAD: f32 = 14.;
const LANDING_WIDTH: f32 = 340.;
const LANDING_HEIGHT: f32 = 44.;

/// Computes `(left, top)` placement for the floating Quote popover near the pointer,
/// clamped within the display viewport (or centered when pointer coords are `(0, 0)`).
pub(crate) fn place_popover(pointer: (i32, i32), viewport: (f32, f32), width: f32, height: f32) -> (f32, f32) {
    let (vw, vh) = viewport;
    let max_x = (vw - width - VIEWPORT_PAD).max(VIEWPORT_PAD);
    let max_y = (vh - height - VIEWPORT_PAD).max(VIEWPORT_PAD);
    if pointer == (0, 0) {
        let x = ((vw - width) * 0.5).clamp(VIEWPORT_PAD, max_x);
        let y = (vh * 0.24).clamp(VIEWPORT_PAD, max_y);
        return (x, y);
    }
    let px = pointer.0 as f32;
    let py = pointer.1 as f32;
    let x = (px - width * 0.5).clamp(VIEWPORT_PAD, max_x);
    let above = py - height - 16.;
    let y = if above >= 40. {
        above.clamp(VIEWPORT_PAD, max_y)
    } else {
        (py + 18.).clamp(VIEWPORT_PAD, max_y)
    };
    (x, y)
}

#[derive(Clone)]
struct PendingImage {
    staged: StagedImage,
    render: Arc<RenderImage>,
}

struct QuoteContent {
    destination: Option<crowbar_protocol::quote::QuoteDestination>,
    text: String,
    source: QuoteSource,
    images: Vec<PendingImage>,
    offer: Option<crate::quote_intake::OfferedImage>,
}

struct GlobalQuotePopover {
    model: Entity<Model>,
    output: String,
    pointer: (i32, i32),
    text: String,
    source: QuoteSource,
    images: Vec<PendingImage>,
    snapshot: Option<OfferedSnapshot>,
    destination: QuoteChoice,
    picker: Option<destination::Picker>,
    notice: Option<&'static str>,
    comment_input: Entity<Composer>,
    _comment_sub: Subscription,
}

impl Popover for GlobalQuotePopover {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(OfferedSnapshot::Removed(_, image)) = self.snapshot.take() {
            cx.drop_image(image.render, Some(w));
        }
        for img in self.images.drain(..) {
            cx.drop_image(img.render, Some(w));
        }
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
    }
}

impl GlobalQuotePopover {
    fn confirm(&mut self, open_drawer: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.preparing_image()
            || self.model.read(cx).snapshot.locked
            || (self.text.trim().is_empty() && self.images.is_empty())
        {
            return;
        }
        let agent = &self.model.read(cx).agent;
        if !agent.quote_target_options().contains(&self.destination) {
            self.notice = Some("The destination changed. Choose where to stage this quote.");
            self.open_picker(window, cx);
            return;
        }
        if !self.images.is_empty() && !agent.accepts_image_quote(&self.destination.target) {
            self.notice = Some("Choose a destination that accepts images.");
            self.open_picker(window, cx);
            return;
        }
        if open_drawer && !agent.can_open_desktop_target() {
            self.notice = Some("The drawer is busy. Stage the quote or try opening it again.");
            cx.notify();
            return;
        }
        let comment = self.comment_input.read(cx).text().trim().to_string();
        let staged_images: Vec<StagedImage> = self.images.iter().map(|i| i.staged.clone()).collect();
        let intent = AgentIntent::AddGlobalQuote(Box::new(crate::agent::controller::GlobalQuoteInput {
            target: self.destination.target.clone(),
            preview: self.text.clone(),
            markdown: self.text.clone(),
            is_code: false,
            code_language: None,
            comment,
            source: Some(self.source.clone()),
            images: staged_images,
        }));
        let (effects, landed_key, landed_title, landed_count, drawer_up) = self.model.update(cx, |m, _| {
            let effects = m.agent.handle_intent(intent);
            let key = m
                .agent
                .sticky_quote_target()
                .map(str::to_string)
                .or_else(|| m.agent.primary_quoted_target());
            let title = key
                .as_deref()
                .map_or_else(|| "New thread".to_string(), |k| m.agent.target_label(k));
            let count = key
                .as_deref()
                .map_or_else(|| m.agent.total_staged_quotes(), |k| m.agent.staged_quotes_for_key(k));
            (effects, key, title, count, m.agent_window.is_some())
        });
        let model = self.model.clone();
        let output = self.output.clone();
        let display = window.display(cx).map(|d| d.id());
        let width = window.viewport_size().width.into();
        self.close(window, cx);
        let refresh = drawer::apply_effects_from_app(&model, effects, cx);
        if open_drawer {
            drawer::open_to_target(&model, landed_key, output, width, display, cx);
        } else if !drawer_up {
            show_landing_pill(&model, landed_key, landed_title, landed_count, output, display, cx);
        }
        if refresh {
            cx.refresh_windows();
        }
    }
}

impl Render for GlobalQuotePopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let ui_palette = p;
        self.comment_input.update(cx, |input, _| input.palette = ui_palette);
        let viewport = window.viewport_size();
        let source_label = if self.source.from_clipboard {
            "Clipboard".into()
        } else {
            self.source.review_label()
        };
        let agent = &self.model.read(cx).agent;
        let preview = drawer::quote_preview(&self.text, Some(&self.source), 220);
        let path_only = self.source.app_id.as_deref() == Some("com.crowbaros.Viewer")
            && !self.source.from_clipboard
            && self.source.file_path.as_deref() == Some(self.text.as_str())
            && source_label.contains(&self.text);
        let has_preview = !preview.is_empty() && !path_only;
        let has_images = !self.images.is_empty();
        let text_only = has_images && !agent.accepts_image_quote(&self.destination.target);
        let can_confirm = !self.preparing_image() && !text_only && (!self.text.trim().is_empty() || has_images);
        let menu_open = self.picker.is_some();
        let max_card_h = (f32::from(viewport.height) - VIEWPORT_PAD * 2.).max(160.);
        let width = POPOVER_WIDTH.min((f32::from(viewport.width) - VIEWPORT_PAD * 2.).max(160.));
        let (thumb_w, thumb_h) = if self.images.len() == 1 {
            (width - 26., (max_card_h - 364.).clamp(72., 144.))
        } else {
            (76., 56.)
        };
        let columns = ((width - 20.) / (thumb_w + 6.)).floor().max(1.) as usize;
        let rows = self.images.len().div_ceil(columns);
        let grown = |designed: f32| f32::from(p.grow(designed));
        let est_height = if menu_open {
            grown(490.)
        } else {
            grown(POPOVER_EST_HEIGHT)
                + rows as f32 * (thumb_h + 6.)
                + if has_preview { grown(86.) } else { 0. }
                + if self.snapshot.is_some() { grown(38.) } else { 0. }
        }
        .min(max_card_h);
        let (left, top) = place_popover(
            self.pointer,
            (viewport.width.into(), viewport.height.into()),
            width,
            est_height,
        );

        let mut thumbs = div().flex_none().flex().flex_wrap().items_center().gap(px(6.));
        for img_item in &self.images {
            let id = img_item.staged.id;
            let render = img_item.render.clone();
            thumbs = thumbs.child(
                div()
                    .id(("quote-preview", id))
                    .role(Role::Image)
                    .aria_label(format!(
                        "{} · {} × {}",
                        img_item.staged.label.as_deref().unwrap_or("Image"),
                        img_item.staged.width,
                        img_item.staged.height
                    ))
                    .relative()
                    .w(px(thumb_w))
                    .h(px(thumb_h))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.canvas))
                    .child(
                        img(render)
                            .size_full()
                            .aspect_ratio((thumb_w - 2.) / (thumb_h - 2.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("global-quote-img-rm-{id}")))
                            .role(Role::Button)
                            .aria_label(format!("Remove image {id}"))
                            .absolute()
                            .top(px(3.))
                            .right(px(3.))
                            .size(px(22.))
                            .rounded_full()
                            .bg(rgba(0x0000_00b0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(icon("close", 0xffff_ffff, 10.))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.remove_image(id, w, cx);
                            })),
                    ),
            );
        }

        let mut card = div()
            .id("global-quote-card")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .max_h(px((f32::from(viewport.height) - top - VIEWPORT_PAD).max(100.)))
            .overflow_y_scroll()
            .p(px(12.))
            .rounded(px(10.))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(8.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("global-quote-source")
                    .role(Role::Label)
                    .aria_label(format!("Source, {source_label}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("robot", p.accent, 14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(p.interface.px(12.))
                            .line_height(p.interface.px(17.))
                            .text_color(rgb(p.text))
                            .child(format!("From {source_label}")),
                    ),
            )
            .child(self.destination_button(p, cx));
        if let Some(notice) = self.notice {
            card = card.child(
                div()
                    .id("quote-notice")
                    .role(Role::Status)
                    .aria_label(notice)
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.text))
                    .child(notice),
            );
        }
        if let Some(picker) = &self.picker {
            card = card.child(self.render_picker(picker, p, max_card_h - 206., cx));
        } else {
            if has_preview {
                card = card.child(
                    div()
                        .w_full()
                        .px(px(9.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .bg(rgb(p.canvas))
                        .border_l_2()
                        .border_color(rgb(p.accent))
                        .text_size(p.interface.px(12.))
                        .line_height(p.interface.px(17.))
                        .text_color(rgb(p.muted))
                        .child(preview),
                );
            }

            if let Some(snapshot) = &self.snapshot {
                let label = snapshot.label();
                card = card.child(
                    div()
                        .id("quote-attach")
                        .role(Role::Button)
                        .aria_label(label)
                        .aria_keyshortcuts("Control+I")
                        .aria_disabled(self.preparing_image())
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.))
                        .h(p.grow(30.))
                        .rounded(px(6.))
                        .bg(rgb(p.surface))
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.text))
                        .child(label)
                        .child(div().text_color(rgb(p.muted)).child("Ctrl+I"))
                        .when(!self.preparing_image(), |el| {
                            el.cursor_pointer()
                                .hover(move |el| el.bg(rgb(p.line)))
                                .on_click(cx.listener(|this, _, w, cx| this.toggle_snapshot(w, cx)))
                        }),
                );
            }
            if has_images {
                card = card.child(thumbs);
            }

            let review = match self.destination.target {
                QuoteTarget::Thread(_) => "Open thread",
                _ => "Open draft",
            };
            let hint = if text_only {
                "Choose another thread for images"
            } else if self.preparing_image() {
                "Preparing the image for review…"
            } else if !can_confirm {
                "Nothing left to stage · Esc to close"
            } else {
                "Enter to stage · Ctrl+Enter to review before sending"
            };
            card = card
                .child(
                    div()
                        .w_full()
                        .rounded(px(6.))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.line))
                        .px(px(8.))
                        .py(px(6.))
                        .child(self.comment_input.clone()),
                )
                .child(
                    div()
                        .id("quote-hint")
                        .role(Role::Status)
                        .aria_label(hint)
                        .text_size(p.interface.px(11.))
                        .text_color(rgb(p.muted))
                        .child(hint),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("global-quote-cancel")
                                .role(Role::Button)
                                .aria_label("Cancel")
                                .px(px(8.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .cursor_pointer()
                                .hover(move |s| s.bg(rgb(p.surface)).text_color(rgb(p.text)))
                                .on_click(cx.listener(|this, _, w, cx| this.close(w, cx)))
                                .child("Cancel"),
                        )
                        .children(
                            [
                                ("global-quote-confirm", "Stage", false),
                                ("global-quote-open", review, true),
                            ]
                            .into_iter()
                            .map(|(id, label, open)| {
                                div()
                                    .id(id)
                                    .role(Role::Button)
                                    .aria_label(label)
                                    .aria_keyshortcuts(if open { "Control+Enter" } else { "Enter" })
                                    .aria_disabled(!can_confirm)
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(rgb(if open && can_confirm { p.accent } else { p.surface }))
                                    .text_size(p.interface.px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if !can_confirm {
                                        p.muted
                                    } else if open {
                                        p.on_accent
                                    } else {
                                        p.text
                                    }))
                                    .when(can_confirm, |el| {
                                        el.cursor_pointer()
                                            .on_click(cx.listener(move |this, _, w, cx| this.confirm(open, w, cx)))
                                    })
                                    .child(label)
                            }),
                        ),
                );
        }
        div()
            .id("global-quote-backdrop")
            .key_context("GlobalQuote")
            .size_full()
            .font_family("Manrope")
            .on_action(cx.listener(|this, _: &Close, w, cx| {
                if this.comment_input.read(cx).has_context_menu() {
                    this.comment_input.update(cx, Composer::close_context_menu);
                } else if this.picker.is_some() {
                    this.close_picker(w, cx);
                } else {
                    this.close(w, cx);
                }
            }))
            .on_action(|_: &crate::composer::Take, _, cx| cx.stop_propagation())
            .on_action(|_: &crate::composer::Outdent, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &crate::composer::Dismiss, w, cx| {
                if this.comment_input.read(cx).has_context_menu() {
                    this.comment_input.update(cx, Composer::close_context_menu);
                } else if this.picker.is_some() {
                    this.close_picker(w, cx);
                } else {
                    this.close(w, cx);
                }
            }))
            .capture_key_down(cx.listener(Self::destination_key))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                let key = event.keystroke.key.as_str();
                let mods = event.keystroke.modifiers;
                if key == "escape" {
                    cx.stop_propagation();
                    if this.comment_input.read(cx).has_context_menu() {
                        this.comment_input.update(cx, Composer::close_context_menu);
                    } else if this.picker.is_some() {
                        this.close_picker(w, cx);
                    } else {
                        this.close(w, cx);
                    }
                } else if key == "enter"
                    && !event.is_held
                    && !mods.shift
                    && !mods.alt
                    && !mods.platform
                    && this.picker.is_none()
                {
                    cx.stop_propagation();
                    this.confirm(mods.control, w, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(card)
            .children(Composer::context_menu_overlay(&self.comment_input, window, cx))
    }
}

struct QuoteLandingPill {
    model: Entity<Model>,
    target_key: Option<String>,
    message: String,
    output: String,
    can_open: bool,
}

impl Render for QuoteLandingPill {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p: Palette = self.model.read(cx).palette();
        let message = self.message.clone();
        let can_open = self.can_open;
        div()
            .size_full()
            .font_family("Manrope")
            .flex()
            .items_center()
            .justify_end()
            .child(
                div()
                    .w_full()
                    .h(p.grow(LANDING_HEIGHT))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(rgb(p.elevated()))
                    .border_1()
                    .border_color(rgb(p.accent))
                    .shadow_md()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(icon("robot", p.accent, 14.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .text_size(p.interface.px(12.))
                                    .text_color(rgb(p.text))
                                    .child(message),
                            ),
                    )
                    .when(can_open, |row| {
                        row.child(
                            div()
                                .id("quote-landing-open")
                                .role(Role::Button)
                                .aria_label("Open staged quote")
                                .flex_none()
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(5.))
                                .bg(rgb(p.accent))
                                .text_size(p.interface.px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.on_accent))
                                .cursor_pointer()
                                .child("Open")
                                .on_click(cx.listener(|this, _, w, cx| {
                                    let model = this.model.clone();
                                    let target = this.target_key.clone();
                                    let output = this.output.clone();
                                    let display = w.display(cx).map(|d| d.id());
                                    let width = crate::ui::layer_display_size(w, cx).map_or(0., |s| s.width.into());
                                    let handle = w.window_handle();
                                    model.update(cx, |m, _| {
                                        if m.quote_landing == Some(handle) {
                                            m.quote_landing = None;
                                        }
                                    });
                                    w.remove_window();
                                    drawer::open_to_target(&model, target, output, width, display, cx);
                                })),
                        )
                    }),
            )
    }
}

struct LandingPillSpec {
    target_key: Option<String>,
    message: String,
    output: String,
    display: Option<DisplayId>,
    can_open: bool,
    ttl: Duration,
}

fn show_landing_pill(
    model: &Entity<Model>,
    target_key: Option<String>,
    target_title: String,
    staged_count: usize,
    output: String,
    display: Option<DisplayId>,
    cx: &mut App,
) {
    let short = drawer::quote_preview(&target_title, None, 28);
    open_right_edge_pill(
        model,
        LandingPillSpec {
            target_key,
            message: format!("Quoted to \"{short}\" · {staged_count} staged"),
            output,
            display,
            can_open: true,
            ttl: Duration::from_secs(3),
        },
        cx,
    );
}

fn show_hint_pill(model: &Entity<Model>, message: &str, cx: &mut App) {
    open_right_edge_pill(
        model,
        LandingPillSpec {
            target_key: None,
            message: message.to_string(),
            output: String::new(),
            display: None,
            can_open: false,
            ttl: Duration::from_millis(2400),
        },
        cx,
    );
}

/// Closes any active global-quote landing or hint pill (e.g. on desktop lock or replacement).
pub(crate) fn close_landing_pill(model: &Entity<Model>, cx: &mut App) {
    if let Some(view) = model.update(cx, |m, _| m.quote_landing.take()) {
        let _ = view.update(cx, |_, w, _| w.remove_window());
    }
}

fn open_right_edge_pill(model: &Entity<Model>, spec: LandingPillSpec, cx: &mut App) {
    close_landing_pill(model, cx);
    let LandingPillSpec {
        target_key,
        message,
        output,
        display,
        can_open,
        ttl,
    } = spec;
    let view_model = model.clone();
    let p = model.read(cx).palette();
    let mut opts = with_margin(
        layer(
            crate::ui::QUOTE_LANDING_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::RIGHT,
            p.grow(LANDING_WIDTH).into(),
            p.grow(LANDING_HEIGHT).into(),
            None,
            KeyboardInteractivity::None,
        ),
        (px(34.), px(12.), px(0.), px(0.)),
    );
    opts.display_id = display;
    let Ok(view) = cx.open_window(opts, move |_window, cx| {
        cx.new(|_| QuoteLandingPill {
            model: view_model,
            target_key,
            message,
            output,
            can_open,
        })
    }) else {
        return;
    };
    let handle: AnyWindowHandle = view.into();
    model.update(cx, |m, _| m.quote_landing = Some(handle));
    let timer_model = model.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(ttl).await;
        cx.update(|cx| {
            if timer_model.read(cx).quote_landing == Some(handle) {
                close_landing_pill(&timer_model, cx);
            }
        });
    })
    .detach();
}

/// Handles a Fulcrum `Super+Q` quote gesture.
pub(crate) fn handle_quote_gesture(model: &Entity<Model>, gesture: QuoteGesture, cx: &mut App) {
    if model.read(cx).snapshot.locked {
        return;
    }
    if gesture.in_agent {
        drawer::trigger_in_drawer_quote(model, cx);
        return;
    }
    if gesture.too_large {
        let hint = if gesture.image_mime.is_some() {
            "Image exceeds the 2 MiB quote limit"
        } else {
            "Text exceeds the 64 KiB quote limit"
        };
        show_hint_pill(model, hint, cx);
        return;
    }
    let text = gesture.text.unwrap_or_default();
    let mut images = Vec::new();
    if let Some(b64) = gesture.image_base64.as_deref()
        && let Some((width, height, render)) = drawer::decode_png_thumbnail_base64(b64)
        && images.len() < MAX_SEND_IMAGES
    {
        images.push(PendingImage {
            staged: StagedImage {
                id: 1,
                mime_type: gesture.image_mime.unwrap_or_else(|| "image/png".to_string()),
                width,
                height,
                label: if gesture.from_clipboard {
                    Some("From clipboard".to_string())
                } else {
                    gesture.title.clone()
                },
                data_base64: b64.into(),
                source_path: None,
            },
            render,
        });
    }
    if gesture.empty || (text.trim().is_empty() && images.is_empty()) {
        show_hint_pill(model, "Nothing selected to quote", cx);
        return;
    }

    let source = QuoteSource {
        app_id: gesture.app_id,
        title: gesture.title,
        window_id: gesture.window_id,
        workspace: gesture.workspace,
        from_clipboard: gesture.from_clipboard,
        ..Default::default()
    };

    open_quote_popover(
        model,
        gesture.output,
        (gesture.x, gesture.y),
        QuoteContent {
            destination: None,
            text,
            source,
            images,
            offer: None,
        },
        cx,
    );
}

fn clean_opt(value: Option<&str>, max_chars: usize) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(max_chars).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn is_google_chrome_app(lower: &str) -> bool {
    lower.starts_with("google-chrome") || lower == "chrome"
}

fn is_chromium_app(lower: &str) -> bool {
    lower.contains("chromium")
}

fn is_chromium_web_app(lower: &str) -> bool {
    lower.starts_with("chrome-")
}

fn apps_match(window_class: &str, requested_app: &str) -> bool {
    let win = window_class.trim().to_ascii_lowercase();
    let req = requested_app.trim().to_ascii_lowercase();
    if win.is_empty() || req.is_empty() {
        return false;
    }
    if win == req {
        return true;
    }
    if is_chromium_web_app(&win) && (is_google_chrome_app(&req) || is_chromium_app(&req)) {
        return true;
    }
    if is_google_chrome_app(&win) && is_google_chrome_app(&req) {
        return true;
    }
    if is_chromium_app(&win) && is_chromium_app(&req) {
        return true;
    }
    if is_google_chrome_app(&win)
        || is_google_chrome_app(&req)
        || is_chromium_app(&win)
        || is_chromium_app(&req)
        || is_chromium_web_app(&win)
        || is_chromium_web_app(&req)
    {
        return false;
    }
    let win_tail = win.rsplit('.').next().unwrap_or(&win);
    let req_tail = req.rsplit('.').next().unwrap_or(&req);
    win_tail == req_tail
}

fn positive_workspace(id: i32) -> Option<u32> {
    u32::try_from(id).ok().filter(|&w| w > 0)
}

/// Builds a [`QuoteSource`] and target display output name from external quote
/// metadata, enriching missing Fulcrum `window_id` and `workspace` from the
/// active or matching window in `snapshot`.
pub(crate) fn enrich_quote_source(
    metadata: &QuoteMetadata,
    snapshot: &compositor::Snapshot,
    displays: &[String],
) -> (QuoteSource, String) {
    let app = clean_opt(metadata.app.as_deref(), MAX_APP_CHARS);
    let title = clean_opt(metadata.title.as_deref(), MAX_TITLE_CHARS);
    let url = clean_opt(metadata.url.as_deref(), MAX_URL_CHARS);
    let file_path = metadata
        .file_path
        .as_ref()
        .filter(|path| QuoteSource::displayable_file_path(path))
        .cloned();
    let mut window_id = clean_opt(metadata.window_id.as_deref(), MAX_WINDOW_ID_CHARS);
    let mut workspace = metadata.workspace.filter(|&w| w > 0);

    let matched_client = if let Some(ref wanted_id) = window_id {
        if snapshot.active.address.eq_ignore_ascii_case(wanted_id) {
            Some(&snapshot.active)
        } else {
            snapshot
                .clients
                .iter()
                .find(|c| c.address.eq_ignore_ascii_case(wanted_id))
        }
    } else if let Some(ref app_name) = app {
        let active = &snapshot.active;
        if QuoteSource::is_document_app(app_name) {
            (!active.address.is_empty()
                && active.class == *app_name
                && active.thread.is_none()
                && !snapshot
                    .clients
                    .iter()
                    .any(|c| c.class == *app_name && c.address != active.address))
            .then_some(active)
        } else if !active.address.is_empty() && apps_match(&active.class, app_name) {
            Some(active)
        } else {
            snapshot
                .clients
                .iter()
                .filter(|c| !c.address.is_empty() && apps_match(&c.class, app_name))
                .max_by_key(|c| {
                    let title_hit = !c.title.is_empty()
                        && title
                            .as_deref()
                            .is_some_and(|t| c.title.contains(t) || t.contains(c.title.as_str()));
                    let ws_hit = c.workspace.id == snapshot.workspace;
                    (title_hit, ws_hit)
                })
        }
    } else if url.is_none() && file_path.is_none() && !snapshot.active.address.is_empty() {
        Some(&snapshot.active)
    } else {
        None
    };

    let enriched_app = match (
        matched_client.and_then(|c| clean_opt(Some(&c.class), MAX_APP_CHARS)),
        app,
    ) {
        (Some(win_class), Some(req_app)) if is_chromium_web_app(&win_class.to_ascii_lowercase()) => Some(req_app),
        (Some(win_class), _) => Some(win_class),
        (None, req_app) => req_app,
    };
    if window_id.is_none() {
        window_id = matched_client.and_then(|c| clean_opt(Some(&c.address), MAX_WINDOW_ID_CHARS));
    }
    if workspace.is_none() {
        workspace = matched_client.and_then(|c| positive_workspace(c.workspace.id));
    }
    let output = matched_client
        .map(|c| c.output.clone())
        .filter(|o| !o.is_empty())
        .or_else(|| (!snapshot.active.output.is_empty()).then(|| snapshot.active.output.clone()))
        .or_else(|| displays.first().cloned())
        .unwrap_or_default();

    let source = QuoteSource {
        app_id: enriched_app,
        title,
        window_id,
        workspace,
        url,
        file_path,
        line_start: metadata.line_start.filter(|&n| n > 0),
        line_end: metadata.line_end.filter(|&n| n > 0),
        page: metadata.page.filter(|&n| n > 0),
        timestamp_ms: metadata.timestamp_ms,
        timestamp_end_ms: metadata.timestamp_end_ms,
        region: metadata.region,
        from_clipboard: false,
    };
    (source, output)
}

/// Handles a pre-validated, image-normalized quote submission received over the
/// shell's quote intake socket.
pub(crate) fn handle_quote_intake(model: &Entity<Model>, intake: QuoteIntake, cx: &mut App) {
    if !intake.try_claim() {
        return;
    }
    intake.respond(show_prepared(model, &intake.quote, intake.offer.clone(), cx));
}

pub(crate) fn show_prepared(
    model: &Entity<Model>,
    quote: &PreparedQuote,
    offer: Option<OfferedImage>,
    cx: &mut App,
) -> Result<(), (crowbar_protocol::quote::QuoteErrorKind, String)> {
    use crowbar_protocol::quote::QuoteErrorKind;
    let m = model.read(cx);
    if m.snapshot.locked {
        return Err((QuoteErrorKind::Unavailable, "Desktop is locked".into()));
    }
    let (source, output) = enrich_quote_source(&quote.metadata, &m.snapshot, &m.displays);
    let images = quote
        .images
        .iter()
        .cloned()
        .enumerate()
        .map(|(idx, img)| PendingImage::prepared(idx as u64 + 1, img))
        .collect();
    let content = QuoteContent {
        destination: quote.destination.clone(),
        text: quote.text.clone().unwrap_or_default(),
        source,
        images,
        offer,
    };
    open_quote_popover(model, output, (0, 0), content, cx)
        .then_some(())
        .ok_or_else(|| (QuoteErrorKind::Unavailable, "Could not open Quote popover".into()))
}

fn open_quote_popover(
    model: &Entity<Model>,
    output: String,
    pointer: (i32, i32),
    content: QuoteContent,
    cx: &mut App,
) -> bool {
    let QuoteContent {
        destination: hint,
        text,
        source,
        images,
        offer,
    } = content;
    let (destination, notice, palette) = {
        let m = model.read(cx);
        let choices = m.agent.quote_target_options();
        let eligible =
            |choice: &&QuoteChoice| hint.is_none() || images.is_empty() || m.agent.accepts_image_quote(&choice.target);
        let requested = hint.as_ref().and_then(|hint| {
            choices
                .iter()
                .find(|choice| matches!(&choice.target, QuoteTarget::Thread(id) if *id == hint.thread))
        });
        let preferred = requested.filter(eligible);
        let notice = match (&hint, requested, preferred) {
            (Some(_), None, _) => Some("The requested thread is unavailable. Check the destination."),
            (_, Some(_), None) => Some("The requested thread can’t receive images. Check the destination."),
            _ => None,
        };
        let Some(choice) = preferred.or_else(|| choices.iter().find(eligible)) else {
            return false;
        };
        (choice.clone(), notice, m.palette())
    };
    let view_model = model.clone();
    let opened = cx.open_window(
        layer(
            crate::ui::QUOTE_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let comment_input = cx.new(|cx| {
                let mut c = Composer::new("Add a comment…", 4096, cx);
                c.palette = palette;
                c.trap_tab = true;
                c.begin_comment(String::new(), cx);
                c
            });
            w.focus(&comment_input.focus_handle(cx), cx);
            cx.new(|cx| {
                let comment_sub = cx.observe(&comment_input, |_, _, cx| cx.notify());
                GlobalQuotePopover {
                    model: view_model,
                    output,
                    pointer,
                    text,
                    source,
                    images,
                    snapshot: offer.map(|image| OfferedSnapshot::available(image, cx)),
                    destination,
                    picker: None,
                    notice,
                    comment_input,
                    _comment_sub: comment_sub,
                }
            })
        },
    );
    match opened {
        Ok(w) => {
            close_active_popover(model, cx);
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            true
        }
        Err(error) => {
            log::error!("Opening global quote popover: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{VIEWPORT_PAD, enrich_quote_source, place_popover};
    use crate::compositor::{Client, Snapshot, Workspace};
    use crowbar_protocol::quote::QuoteMetadata;

    #[test]
    fn visual_coordinates_survive_review_draft_recovery_and_send() {
        let metadata = QuoteMetadata {
            app: Some("com.crowbaros.Viewer".into()),
            file_path: Some("/work/clip.mp4".into()),
            timestamp_ms: Some(0),
            timestamp_end_ms: Some(1400),
            region: Some(crowbar_protocol::quote::QuoteRegion {
                x: 14,
                y: 22,
                width: 160,
                height: 90,
            }),
            ..Default::default()
        };
        let (source, _) = enrich_quote_source(&metadata, &Snapshot::default(), &[]);
        let saved = serde_json::to_value(&source).unwrap();
        let restored = serde_json::from_value::<super::QuoteSource>(saved).unwrap();
        for label in [source.review_label(), restored.markdown_header().unwrap()] {
            for detail in ["/work/clip.mp4", "0–1400 ms", "160 × 90 px at 14, 22"] {
                assert!(label.contains(detail), "{label}");
            }
        }
    }

    #[test]
    fn places_popover_near_pointer_and_clamps_to_viewport() {
        let (x, y) = place_popover((600, 400), (1280., 800.), 420., 250.);
        assert!((x - 390.).abs() < 1.0);
        assert!((VIEWPORT_PAD..=400.).contains(&y));

        let (edge_x, edge_y) = place_popover((1275, 10), (1280., 800.), 420., 250.);
        assert!(edge_x + 420. <= 1280. - VIEWPORT_PAD + 0.5);
        assert!(edge_y >= 20.);

        let (cx, cy) = place_popover((0, 0), (1280., 800.), 420., 250.);
        assert!((cx - 430.).abs() < 1.0);
        assert!(cy > 100. && cy < 300.);
    }

    #[test]
    fn enriches_chromium_quote_with_active_window_id_workspace_and_output() {
        let chromium = Client {
            address: "0x42".into(),
            class: "chromium".into(),
            title: "Rust Reference - Chromium".into(),
            workspace: Workspace { id: 3 },
            output: "DP-1".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            workspace: 3,
            active: chromium.clone(),
            clients: vec![chromium],
            connected: true,
            ..Default::default()
        };
        let meta = QuoteMetadata {
            app: Some("chromium".into()),
            title: Some("Rust Reference".into()),
            url: Some("https://doc.rust-lang.org/reference/".into()),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&meta, &snapshot, &["eDP-1".into()]);
        assert_eq!(output, "DP-1");
        assert_eq!(source.window_id.as_deref(), Some("0x42"));
        assert_eq!(source.workspace, Some(3));
        assert_eq!(source.url.as_deref(), Some("https://doc.rust-lang.org/reference/"));
        assert_eq!(source.title.as_deref(), Some("Rust Reference"));
    }

    #[test]
    fn does_not_attach_unrelated_active_window_when_metadata_names_another_app() {
        let foot = Client {
            address: "0x10".into(),
            class: "foot".into(),
            title: "bash".into(),
            workspace: Workspace { id: 1 },
            output: "DP-1".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            workspace: 1,
            active: foot.clone(),
            clients: vec![foot],
            connected: true,
            ..Default::default()
        };
        let meta = QuoteMetadata {
            app: Some("com.crowbaros.Editor".into()),
            file_path: Some("/tmp/notes.md".into()),
            line_start: Some(4),
            line_end: Some(9),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&meta, &snapshot, &["DP-1".into()]);
        assert_eq!(output, "DP-1");
        assert_eq!(source.window_id, None);
        assert_eq!(source.workspace, None);
        assert_eq!(source.file_path.as_deref(), Some("/tmp/notes.md"));
        assert_eq!(source.line_start, Some(4));
        assert_eq!(source.line_end, Some(9));
    }

    #[test]
    fn a_received_item_cannot_be_attached_to_another_transfer_window() {
        let app = "com.crowbaros.Transfer";
        let active = Client {
            address: "0x10".into(),
            class: app.into(),
            workspace: Workspace { id: 1 },
            ..Client::default()
        };
        let second = Client {
            address: "0x20".into(),
            ..active.clone()
        };
        let mut snapshot = Snapshot {
            workspace: 1,
            active: active.clone(),
            clients: vec![active, second],
            connected: true,
            ..Snapshot::default()
        };
        let meta = QuoteMetadata {
            app: Some(app.into()),
            file_path: Some("/work/received.pdf".into()),
            ..QuoteMetadata::default()
        };
        let (source, _) = enrich_quote_source(&meta, &snapshot, &[]);
        assert_eq!(source.window_id, None);
        snapshot.clients.pop();
        let (source, _) = enrich_quote_source(&meta, &snapshot, &[]);
        assert!(source.is_native_document());
        assert_eq!(source.window_id.as_deref(), Some("0x10"));
        assert_eq!(source.file_path, meta.file_path);
    }

    #[test]
    fn falls_back_to_matching_chromium_client_when_focus_shifted() {
        let foot = Client {
            address: "0x10".into(),
            class: "foot".into(),
            title: "bash".into(),
            workspace: Workspace { id: 1 },
            output: "DP-1".into(),
            ..Default::default()
        };
        let chromium = Client {
            address: "0x77".into(),
            class: "chromium".into(),
            title: "API Guide - Chromium".into(),
            workspace: Workspace { id: 2 },
            output: "HDMI-A-1".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            workspace: 1,
            active: foot.clone(),
            clients: vec![foot, chromium],
            connected: true,
            ..Default::default()
        };
        let meta = QuoteMetadata {
            app: Some("chromium".into()),
            title: Some("API Guide".into()),
            url: Some("https://example.org/api".into()),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&meta, &snapshot, &["DP-1".into()]);
        assert_eq!(output, "HDMI-A-1");
        assert_eq!(source.window_id.as_deref(), Some("0x77"));
        assert_eq!(source.workspace, Some(2));
    }

    #[test]
    fn keeps_google_chrome_and_chromium_separate_when_both_are_open() {
        let chromium = Client {
            address: "0x42".into(),
            class: "chromium".into(),
            title: "Agent tab - Chromium".into(),
            workspace: Workspace { id: 1 },
            output: "DP-1".into(),
            ..Default::default()
        };
        let chrome = Client {
            address: "0x91".into(),
            class: "google-chrome".into(),
            title: "Docs - Google Chrome".into(),
            workspace: Workspace { id: 4 },
            output: "DP-2".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            workspace: 1,
            active: chromium.clone(),
            clients: vec![chromium, chrome],
            connected: true,
            ..Default::default()
        };
        let meta = QuoteMetadata {
            app: Some("google-chrome".into()),
            title: Some("Docs".into()),
            url: Some("https://example.org/docs".into()),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&meta, &snapshot, &["DP-1".into()]);
        assert_eq!(output, "DP-2");
        assert_eq!(source.app_id.as_deref(), Some("google-chrome"));
        assert_eq!(source.window_id.as_deref(), Some("0x91"));
        assert_eq!(source.workspace, Some(4));
        assert_eq!(source.card_label(), "Chrome · Docs");
    }

    #[test]
    fn explicit_window_id_selects_that_window_and_empty_titles_do_not_boost_match() {
        let untitled = Client {
            address: "0x11".into(),
            class: "chromium".into(),
            title: String::new(),
            workspace: Workspace { id: 1 },
            output: "DP-1".into(),
            ..Default::default()
        };
        let titled = Client {
            address: "0x22".into(),
            class: "chromium".into(),
            title: "Target Page - Chromium".into(),
            workspace: Workspace { id: 3 },
            output: "DP-2".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            workspace: 1,
            active: Client {
                address: "0x01".into(),
                class: "foot".into(),
                title: "bash".into(),
                workspace: Workspace { id: 1 },
                output: "DP-1".into(),
                ..Default::default()
            },
            clients: vec![untitled, titled],
            connected: true,
            ..Default::default()
        };
        let by_title = QuoteMetadata {
            app: Some("chromium".into()),
            title: Some("Target Page".into()),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&by_title, &snapshot, &["DP-1".into()]);
        assert_eq!(source.window_id.as_deref(), Some("0x22"));
        assert_eq!(source.workspace, Some(3));
        assert_eq!(output, "DP-2");

        let by_id = QuoteMetadata {
            window_id: Some("0x22".into()),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&by_id, &snapshot, &["DP-1".into()]);
        assert_eq!(source.window_id.as_deref(), Some("0x22"));
        assert_eq!(source.workspace, Some(3));
        assert_eq!(output, "DP-2");
    }

    #[test]
    fn enriches_google_chrome_web_app_window_without_losing_chrome_label() {
        let webapp = Client {
            address: "0x55".into(),
            class: "chrome-abcdef-Default".into(),
            title: "Docs App".into(),
            workspace: Workspace { id: 5 },
            output: "DP-2".into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            workspace: 5,
            active: webapp.clone(),
            clients: vec![webapp],
            connected: true,
            ..Default::default()
        };
        let meta = QuoteMetadata {
            app: Some("google-chrome".into()),
            title: Some("Docs App".into()),
            url: Some("https://example.org/app".into()),
            ..Default::default()
        };
        let (source, output) = enrich_quote_source(&meta, &snapshot, &["DP-1".into()]);
        assert_eq!(source.window_id.as_deref(), Some("0x55"));
        assert_eq!(source.workspace, Some(5));
        assert_eq!(output, "DP-2");
        assert_eq!(source.app_id.as_deref(), Some("google-chrome"));
        assert_eq!(source.card_label(), "Chrome · Docs App");
    }

    #[gpui::test]
    fn spelling_changes_only_a_global_quotes_comment(cx: &mut gpui::TestAppContext) {
        use super::{GlobalQuotePopover, PendingImage, QuoteSource, StagedImage, open_quote_popover};
        use crate::agent::{AgentIntent, ThreadAction};
        use base64::Engine;
        use gpui::{Focusable, Role, px, size};
        let _updates = cx.update(|cx| {
            crowbar_ui::spelling::install_for_tests(
                || crowbar_spelling::Checker::for_tests(&["installation"]),
                |_| Ok(()),
                cx,
            )
        });
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let model = crate::tests::test_model(Default::default(), cx);
        model.update(cx, |model, _| model.agent = crate::agent::connected_controller());
        let source = "🖊 instalation\n  **mistkae**\r\n";
        let pixels = image::RgbaImage::from_pixel(4, 3, image::Rgba([20, 120, 220, 255]));
        let png = base64::engine::general_purpose::STANDARD.encode(crate::capture::png(&pixels).unwrap());
        let image = StagedImage {
            id: 1,
            mime_type: "image/png".into(),
            width: 4,
            height: 3,
            label: Some("instalation".into()),
            data_base64: png.into(),
            source_path: None,
        };
        for cancel in [true, false] {
            let pending = PendingImage {
                staged: image.clone(),
                render: crowbar_ui::render_image_from_rgba(4, 3, pixels.clone().into_raw()).unwrap(),
            };
            assert!(cx.update(|cx| open_quote_popover(
                &model,
                "Virtual-1".into(),
                (0, 0),
                super::QuoteContent {
                    destination: None,
                    text: source.into(),
                    source: QuoteSource::default(),
                    images: vec![pending],
                    offer: None
                },
                cx
            )));
            let handle = cx
                .windows()
                .into_iter()
                .find(|w| w.downcast::<GlobalQuotePopover>().is_some())
                .unwrap();
            let mut win = gpui::VisualTestContext::from_window(handle, cx);
            win.simulate_resize(size(px(660.), px(580.)));
            win.run_until_parked();
            win.simulate_input("instalation");
            win.simulate_keystrokes("shift-f10");
            assert!(
                crowbar_ui::capture_window_tree(&mut win)
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.role() == Role::MenuItem && n.label() == Some("installation"))
            );
            win.simulate_keystrokes("ctrl-enter");
            win.update(|w, cx| {
                let view = w.root::<GlobalQuotePopover>().unwrap().unwrap();
                let popover = view.read(cx);
                assert!(popover.comment_input.focus_handle(cx).is_focused(w));
                assert_eq!(popover.comment_input.read(cx).text(), "installation");
                assert_eq!(popover.text, source);
                assert_eq!(popover.images[0].staged, image);
            });
            win.simulate_keystrokes("ctrl-z menu escape");
            win.simulate_keystrokes("ctrl-shift-z");
            if cancel {
                win.simulate_keystrokes("escape");
                assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
            } else {
                win.simulate_keystrokes("enter");
            }
        }
        model.update(cx, |m, _| {
            let id = m.agent.primary_quoted_target().unwrap();
            m.agent.handle_intent(AgentIntent::Action(ThreadAction::OpenDraft(id)));
            let staged = m.agent.render_snapshot().staged_quotes;
            assert_eq!(staged.len(), 1);
            assert_eq!(staged[0].comment, "installation");
            assert_eq!(staged[0].preview, source);
            assert_eq!(staged[0].markdown, source);
            assert_eq!(staged[0].images, [image]);
        });
    }
}
