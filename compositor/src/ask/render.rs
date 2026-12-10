use std::time::Instant;

use cosmic_text::Weight;

use super::*;
use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::ask_act::Act,
    text::{TrustedFonts, sanitize_for_ask},
};

impl State {
    /// Where a thread's ask draws: the Agent's surface, while it shows on
    /// the workspace that shows, as its display and its rectangle on the
    /// desktop. `None` while the surface is away.
    fn thread_ask_region(&self) -> Option<(u64, Rect)> {
        if self.locked() || !self.is_agent_surface_visible() {
            return None;
        }
        let agent = self.agent_surface()?;
        let (output, rect) = if let Some(layer) = self.layer_of(agent) {
            // Defer the ask while a higher shell layer (e.g. launcher) overlaps the drawer.
            let index = self.layers.iter().position(|l| l.surface == agent)?;
            let covered = self.mapped_layers().any(|other| {
                let other_index = self.layers.iter().position(|l| l.surface == other.surface);
                other.surface != agent
                    && other.output == layer.output
                    && (other.layer() > layer.layer()
                        || (other.layer() == layer.layer() && other_index.is_some_and(|i| i > index)))
                    && other.rect.overlaps(&layer.rect)
            });
            if covered {
                return None;
            }
            (layer.output, layer.rect)
        } else {
            let index = self.window_stack().iter().position(|w| w.surface == agent)?;
            let rect = self.window_rect(&self.window_stack()[index]);
            let output = self.output_of_window(agent)?;
            // Defer while any higher window (`windows` is bottom-to-top) overlaps the popped-out Agent window.
            let covered_by_window = self.window_stack()[index + 1..]
                .iter()
                .any(|w| self.window_is_shown(w.surface) && self.window_rect(w).overlaps(&rect));
            // Defer for OVERLAY layers (e.g. launcher), but ignore TOP bar/dock and the mark overlay.
            let covered_by_layer = self.mapped_layers().any(|layer| {
                layer.output == output
                    && layer.namespace != crate::agent::MARK_NAMESPACE
                    && layer.layer()
                        == fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_shell_v1::layer::OVERLAY
                    && layer.rect.overlaps(&rect)
            });
            if covered_by_window || covered_by_layer {
                return None;
            }
            (output, rect)
        };
        (rect.width > 0 && rect.height > 0).then_some((output, rect))
    }

    /// Where a thread's ask draws, on the display of the Agent's surface, or
    /// `None` while the surface is away, covered, or shows too little of
    /// itself for the card.
    pub(super) fn thread_ask_output_info(&self) -> Option<AskOutputInfo> {
        let (number, rect) = self.thread_ask_region()?;
        let output = self.outputs().iter().find(|o| o.number == number)?;
        let (ox, oy) = output.position;
        let (ow, oh) = output.logical_size();
        let x0 = (rect.x - ox).clamp(0, ow);
        let y0 = (rect.y - oy).clamp(0, oh);
        let x1 = (rect.x + rect.width - ox).clamp(0, ow);
        let y1 = (rect.y + rect.height - oy).clamp(0, oh);
        if x1 - x0 < MIN_THREAD_REGION.0 || y1 - y0 < MIN_THREAD_REGION.1 {
            return None;
        }
        Some(AskOutputInfo {
            number,
            origin: output.position,
            logical_size: output.logical_size(),
            scale_120: output.scale_120,
            region: Rect::new(x0, y0, x1 - x0, y1 - y0),
        })
    }

    /// Returns display geometry for where the active ask draws: the active
    /// display for the person's, the Agent's surface for a thread's.
    pub(super) fn active_ask_output_info(&self) -> Option<AskOutputInfo> {
        if self.asks.shows_thread_ask() {
            return self.thread_ask_output_info();
        }
        let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
        let output = self
            .outputs()
            .iter()
            .find(|o| rect_contains(o.rect(), px, py))
            .or_else(|| self.outputs().first())?;
        let (width, height) = output.logical_size();
        Some(AskOutputInfo {
            number: output.number,
            origin: output.position,
            logical_size: (width, height),
            scale_120: output.scale_120,
            region: Rect::new(0, 0, width, height),
        })
    }

    pub(super) fn rebuild_active_ask_layout_and_render(&mut self) {
        let output_info = self.active_ask_output_info();
        let (active, font_store) = self.asks.active_and_font_store();
        let Some(active) = active else {
            return;
        };
        let Some(info) = output_info else {
            active.output_number = None;
            active.cached_image = None;
            return;
        };
        let (output_number, origin, logical_size, scale_120, region) =
            (info.number, info.origin, info.logical_size, info.scale_120, info.region);
        active.output_number = Some(output_number);
        active.output_origin = origin;
        active.output_logical_size = logical_size;
        active.scale_120 = scale_120;
        active.region_local = region;

        let margin = if active.caller.is_thread() { 12 } else { 24 };
        let (region_w, region_h) = (region.width, region.height);
        let max_card_w = (region_w - margin * 2).max(240).min(region_w.max(1));
        let max_card_h = (region_h - margin * 2).max(200).min(region_h.max(1));
        let card_w = 580.min(max_card_w);

        let scale = f32::from(scale_120 as u16) / 120.0;
        let pad_x = 20;
        let act_pad_x = 12;
        let act_pad_y = 10;
        let scrollbar_w = 12;
        let px = |logical: i32| -> i32 { ((i64::from(logical) * i64::from(scale_120) + 60) / 120) as i32 };
        let logical = |physical: i32| -> i32 { ((physical as f32) / scale).ceil() as i32 };
        let card_w_px = px(card_w).max(1);
        let pad_x_px = px(pad_x);

        let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);
        let title = fonts.shape(
            &sanitize_for_ask(active.act.title()),
            (18.0 * scale).max(12.0),
            (24.0 * scale).max(16.0),
            (card_w_px - pad_x_px * 2) as f32,
            false,
            Weight::BOLD,
        );
        let subtitle = fonts.shape(
            &sanitize_for_ask(&asked_for(active.own.as_ref(), &active.caller)),
            (12.0 * scale).max(10.0),
            (16.0 * scale).max(12.0),
            (card_w_px - pad_x_px * 2) as f32,
            false,
            Weight::SEMIBOLD,
        );
        let title_top = TITLE_TOP;
        let subtitle_top = title_top + logical(title.height).max(TITLE_LINE) + 2;
        let header_h = (subtitle_top + logical(subtitle.height).max(SUBTITLE_LINE) + 8).max(HEADER_MIN);

        // Measure wrapped hint height so narrow cards expand the footer instead of overlapping buttons.
        let hint_h = {
            let width = ((card_w - pad_x * 2) as f32 * scale).max(1.0);
            [HINT_SCROLL, HINT_WAIT, HINT_READY]
                .iter()
                .map(|hint| {
                    let shaped = fonts.shape(
                        hint,
                        (11.5 * scale).max(9.0),
                        (HINT_LINE as f32 * scale).max(12.0),
                        width,
                        false,
                        Weight::NORMAL,
                    );
                    ((shaped.height as f32) / scale).ceil() as i32
                })
                .max()
                .unwrap_or(HINT_LINE)
        };
        let footer_base = 84 + (hint_h - HINT_LINE).max(0);
        let allow = active.caller.is_thread()
            && active.own.is_none()
            && region.height >= MIN_THREAD_REGION.1 + ALLOW_ROW
            && header_h + MIN_ACT_BOX + footer_base + ALLOW_ROW <= max_card_h;
        let allow_row = if allow { ALLOW_ROW } else { 0 };
        let footer_h = footer_base + allow_row;

        let inner_w_no_bar = (card_w - pad_x * 2 - act_pad_x * 2).max(120);
        let inner_w_with_bar = (inner_w_no_bar - scrollbar_w).max(100);
        let max_act_box_h = (max_card_h - header_h - footer_h).max(MIN_ACT_BOX);

        let body_no_bar = layout_body(fonts, &active.act, px(inner_w_no_bar), scale);
        let content_h_no_bar_logical = logical(body_no_bar.height);
        let needs_scroll = content_h_no_bar_logical + act_pad_y * 2 > max_act_box_h;

        let (act_box_h, max_scroll, body) = if needs_scroll {
            let body_bar = layout_body(fonts, &active.act, px(inner_w_with_bar), scale);
            let content_h_logical = logical(body_bar.height);
            let viewport_h = (max_act_box_h - act_pad_y * 2).max(24);
            (max_act_box_h, (content_h_logical - viewport_h).max(1), body_bar)
        } else {
            let desired = (content_h_no_bar_logical + act_pad_y * 2).max(76);
            (desired.min(max_act_box_h), 0, body_no_bar)
        };

        let card_h = (header_h + act_box_h + footer_h).min(max_card_h);
        let local_x = region.x + ((region_w - card_w) / 2).max(0);
        let local_y = region.y + ((region_h - card_h) / 2).max(0);
        let card_local = Rect::new(local_x, local_y, card_w, card_h);
        let card_desktop = Rect::new(origin.0 + local_x, origin.1 + local_y, card_w, card_h);

        let act_box_local = Rect::new(pad_x, header_h, card_w - pad_x * 2, act_box_h);
        let act_box_desktop = Rect::new(
            card_desktop.x + act_box_local.x,
            card_desktop.y + act_box_local.y,
            act_box_local.width,
            act_box_local.height,
        );
        let scrollbar_desktop = (max_scroll > 0).then(|| {
            Rect::new(
                act_box_desktop.x + act_box_desktop.width - scrollbar_w + 2,
                act_box_desktop.y + 4,
                scrollbar_w - 4,
                (act_box_desktop.height - 8).max(8),
            )
        });

        let btn_h = 38;
        let btn_y = card_h - 18 - btn_h;
        let yes_w = 196.min((card_w - pad_x * 2 - 12) * 2 / 3);
        let no_w = 116.min(card_w - pad_x * 2 - 12 - yes_w);
        let yes_x = card_w - pad_x - yes_w;
        let no_x = yes_x - 12 - no_w;
        let allow_w = 176.min(card_w - pad_x * 2);
        let allow_y = btn_y - 10 - ALLOW_BUTTON_H;

        let no_w_px = px(no_w);
        let yes_w_px = px(yes_w);
        let allow_w_px = px(allow_w);
        let chrome = AskChrome {
            title,
            title_top,
            subtitle,
            subtitle_top,
            header: header_h,
            hint_scroll: fonts.shape(
                HINT_SCROLL,
                (11.5 * scale).max(9.0),
                (15.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::NORMAL,
            ),
            hint_wait: fonts.shape(
                HINT_WAIT,
                (11.5 * scale).max(9.0),
                (15.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::NORMAL,
            ),
            hint_ready: fonts.shape(
                HINT_READY,
                (11.5 * scale).max(9.0),
                (15.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::NORMAL,
            ),
            allow_label: allow.then(|| {
                fonts.shape(
                    "Allow this thread…",
                    (12.5 * scale).max(10.0),
                    (17.0 * scale).max(13.0),
                    (allow_w_px - px(8)).max(1) as f32,
                    false,
                    Weight::SEMIBOLD,
                )
            }),
            no_label: fonts.shape(
                "No (Esc)",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (no_w_px - px(8)).max(1) as f32,
                false,
                Weight::SEMIBOLD,
            ),
            yes_scroll: fonts.shape(
                "Scroll to end",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (yes_w_px - px(8)).max(1) as f32,
                false,
                Weight::BOLD,
            ),
            yes_wait: fonts.shape(
                "Wait…",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (yes_w_px - px(8)).max(1) as f32,
                false,
                Weight::BOLD,
            ),
            yes_ready: fonts.shape(
                "Yes (Ctrl+Alt+Enter)",
                (13.0 * scale).max(10.0),
                (18.0 * scale).max(14.0),
                (yes_w_px - px(8)).max(1) as f32,
                false,
                Weight::BOLD,
            ),
        };

        let Some(active) = self.asks.active_mut() else {
            return;
        };
        active.max_scroll = max_scroll;
        active.scroll_y = active.scroll_y.clamp(0, max_scroll);
        active.card_rect_local = card_local;
        active.card_rect_desktop = card_desktop;
        active.act_box_desktop = act_box_desktop;
        active.hint_height = hint_h;
        active.scrollbar_rect_desktop = scrollbar_desktop;
        active.body = Some(body);
        active.chrome = Some(chrome);
        active.yes_rect_desktop = Rect::new(card_desktop.x + yes_x, card_desktop.y + btn_y, yes_w, btn_h);
        active.no_rect_desktop = Rect::new(card_desktop.x + no_x, card_desktop.y + btn_y, no_w, btn_h);
        active.allow_rect_desktop = allow.then(|| {
            Rect::new(
                card_desktop.x + pad_x,
                card_desktop.y + allow_y,
                allow_w,
                ALLOW_BUTTON_H,
            )
        });

        self.render_active_ask_card(Instant::now());
    }

    pub(super) fn render_active_ask_card(&mut self, now: Instant) {
        let is_locked = self.locked();
        let is_covered = self.asks.covered();
        let serial = self.asks.next_serial();
        let (active, font_store) = self.asks.active_and_font_store();
        let Some(active) = active else {
            return;
        };
        if active.output_number.is_none() || active.card_rect_local.is_empty() {
            active.cached_image = None;
            active.serial = serial;
            return;
        }
        let scale_120 = active.scale_120;
        let px = |logical: i32| -> i32 { ((i64::from(logical) * i64::from(scale_120) + 60) / 120) as i32 };

        let card_w_log = active.card_rect_local.width;
        let card_h_log = active.card_rect_local.height;
        let card_w = px(card_w_log).max(1);
        let card_h = px(card_h_log).max(1);

        let at_end = active.scroll_y >= active.max_scroll;
        let progress = if !is_locked && !is_covered && at_end {
            match active.dwell_started {
                Some(start) => {
                    let elapsed = now.saturating_duration_since(start).as_secs_f32();
                    (elapsed / ASK_DWELL.as_secs_f32()).clamp(0.0, 1.0)
                }
                None => 0.0,
            }
        } else {
            0.0
        };
        let ready = !is_locked && !is_covered && at_end && progress >= 1.0;
        active.ready = ready;

        let mut image = Image::new(card_w, card_h);
        image.fill(Rect::new(0, 0, card_w, card_h), ASK_CARD_BG);
        let border = px(2).max(1);
        image.fill(Rect::new(0, 0, card_w, border), ASK_CARD_BORDER);
        image.fill(Rect::new(0, card_h - border, card_w, border), ASK_CARD_BORDER);
        image.fill(Rect::new(0, 0, border, card_h), ASK_CARD_BORDER);
        image.fill(Rect::new(card_w - border, 0, border, card_h), ASK_CARD_BORDER);
        let stripe_h = px(4).max(2);
        image.fill(
            Rect::new(border, border, card_w - border * 2, stripe_h),
            ASK_AUTHORITY_STRIPE,
        );

        let pad_x = px(20);
        let act_pad_x = px(12);
        let act_pad_y = px(10);
        let scrollbar_w = px(12);

        let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);

        if let Some(chrome) = active.chrome.as_ref() {
            let header = Rect::new(
                pad_x,
                border + stripe_h,
                card_w - pad_x * 2,
                px(chrome.header) - border - stripe_h,
            );
            fonts.draw(
                &mut image,
                &chrome.title,
                (pad_x, px(chrome.title_top)),
                header,
                0,
                ASK_TITLE_TEXT,
            );
            fonts.draw(
                &mut image,
                &chrome.subtitle,
                (pad_x, px(chrome.subtitle_top)),
                header,
                0,
                ASK_SUBTITLE_TEXT,
            );
        }

        let act_box_local_log = Rect::new(
            active.act_box_desktop.x - active.card_rect_desktop.x,
            active.act_box_desktop.y - active.card_rect_desktop.y,
            active.act_box_desktop.width,
            active.act_box_desktop.height,
        );
        let act_box = Rect::new(
            px(act_box_local_log.x),
            px(act_box_local_log.y),
            px(act_box_local_log.width),
            px(act_box_local_log.height),
        );
        image.fill(act_box, ASK_ACT_BG);
        draw_rect_border(&mut image, act_box, px(1).max(1), ASK_ACT_BORDER);

        let text_w = if active.max_scroll > 0 {
            (act_box.width - act_pad_x * 2 - scrollbar_w).max(60)
        } else {
            (act_box.width - act_pad_x * 2).max(60)
        };
        let act_clip = Rect::new(
            act_box.x + act_pad_x,
            act_box.y + act_pad_y,
            text_w,
            (act_box.height - act_pad_y * 2).max(1),
        );
        if let Some(body) = active.body.as_ref() {
            for piece in &body.pieces {
                let colour = match piece.face {
                    AskFace::Heading => ASK_TITLE_TEXT,
                    AskFace::Label => ASK_SUBTITLE_TEXT,
                    AskFace::Words | AskFace::Machine => ASK_ACT_TEXT,
                };
                fonts.draw(
                    &mut image,
                    &piece.shaped,
                    (act_clip.x + piece.x, act_clip.y + piece.y),
                    act_clip,
                    px(active.scroll_y),
                    colour,
                );
            }
        }

        if active.max_scroll > 0 {
            let track_x = act_box.x + act_box.width - scrollbar_w + px(2);
            let track_y = act_box.y + px(4);
            let track_w = (scrollbar_w - px(4)).max(4);
            let track_h = (act_box.height - px(8)).max(8);
            image.fill(Rect::new(track_x, track_y, track_w, track_h), ASK_SCROLL_TRACK);

            let total_h = (act_clip.height + px(active.max_scroll)).max(1);
            let thumb_h = ((i64::from(track_h) * i64::from(act_clip.height)) / i64::from(total_h))
                .clamp(i64::from(px(20).max(8)), i64::from(track_h)) as i32;
            let travel = (track_h - thumb_h).max(0);
            let thumb_y =
                track_y + ((i64::from(travel) * i64::from(active.scroll_y)) / i64::from(active.max_scroll)) as i32;
            image.fill(Rect::new(track_x, thumb_y, track_w, thumb_h), ASK_SCROLL_THUMB);
        }

        let hint_y = act_box.y + act_box.height + px(10);
        if let Some(chrome) = active.chrome.as_ref() {
            let hint_shaped = if !at_end {
                &chrome.hint_scroll
            } else if !ready {
                &chrome.hint_wait
            } else {
                &chrome.hint_ready
            };
            fonts.draw(
                &mut image,
                hint_shaped,
                (pad_x, hint_y),
                Rect::new(pad_x, hint_y, card_w - pad_x * 2, hint_shaped.height.max(px(24))),
                0,
                ASK_HINT_TEXT,
            );
        }

        if let Some(allow_desktop) = active.allow_rect_desktop {
            let allow_rect = Rect::new(
                px(allow_desktop.x - active.card_rect_desktop.x),
                px(allow_desktop.y - active.card_rect_desktop.y),
                px(allow_desktop.width),
                px(allow_desktop.height),
            );
            let allow_bg = if active.hovered == Some(AskButton::Allow) {
                ASK_NO_HOVER_BG
            } else {
                ASK_NO_BG
            };
            image.fill(allow_rect, allow_bg);
            draw_rect_border(&mut image, allow_rect, px(1).max(1), ASK_AUTHORITY_STRIPE);
            if let Some(label) = active.chrome.as_ref().and_then(|c| c.allow_label.as_ref()) {
                let tx = allow_rect.x + ((allow_rect.width - label.width) / 2).max(px(4));
                let ty = allow_rect.y + ((allow_rect.height - label.height) / 2).max(px(2));
                fonts.draw(&mut image, label, (tx, ty), allow_rect, 0, ASK_NO_TEXT);
            }
        }

        let no_rect = Rect::new(
            px(active.no_rect_desktop.x - active.card_rect_desktop.x),
            px(active.no_rect_desktop.y - active.card_rect_desktop.y),
            px(active.no_rect_desktop.width),
            px(active.no_rect_desktop.height),
        );
        let no_bg = if active.hovered == Some(AskButton::No) {
            ASK_NO_HOVER_BG
        } else {
            ASK_NO_BG
        };
        image.fill(no_rect, no_bg);
        draw_rect_border(&mut image, no_rect, px(1).max(1), ASK_NO_BORDER);
        if let Some(chrome) = active.chrome.as_ref() {
            let no_tx = no_rect.x + ((no_rect.width - chrome.no_label.width) / 2).max(px(4));
            let no_ty = no_rect.y + ((no_rect.height - chrome.no_label.height) / 2).max(px(2));
            fonts.draw(&mut image, &chrome.no_label, (no_tx, no_ty), no_rect, 0, ASK_NO_TEXT);
        }

        let yes_rect = Rect::new(
            px(active.yes_rect_desktop.x - active.card_rect_desktop.x),
            px(active.yes_rect_desktop.y - active.card_rect_desktop.y),
            px(active.yes_rect_desktop.width),
            px(active.yes_rect_desktop.height),
        );
        let (yes_bg, yes_border, yes_text_colour) = if !at_end || !ready {
            (ASK_YES_DISABLED_BG, ASK_YES_DISABLED_BORDER, ASK_YES_DISABLED_TEXT)
        } else if active.hovered == Some(AskButton::Yes) {
            (ASK_YES_READY_HOVER_BG, ASK_YES_READY_BORDER, ASK_YES_READY_TEXT)
        } else {
            (ASK_YES_READY_BG, ASK_YES_READY_BORDER, ASK_YES_READY_TEXT)
        };
        image.fill(yes_rect, yes_bg);
        if at_end && !ready && progress > 0.0 {
            let fill_w = ((yes_rect.width as f32) * progress).round() as i32;
            if fill_w > 0 {
                image.fill(
                    Rect::new(yes_rect.x, yes_rect.y, fill_w.min(yes_rect.width), yes_rect.height),
                    ASK_YES_PROGRESS_BG,
                );
            }
        }
        draw_rect_border(&mut image, yes_rect, px(1).max(1), yes_border);
        if let Some(chrome) = active.chrome.as_ref() {
            let yes_label = if !at_end {
                &chrome.yes_scroll
            } else if !ready {
                &chrome.yes_wait
            } else {
                &chrome.yes_ready
            };
            let yes_tx = yes_rect.x + ((yes_rect.width - yes_label.width) / 2).max(px(4));
            let yes_ty = yes_rect.y + ((yes_rect.height - yes_label.height) / 2).max(px(2));
            fonts.draw(&mut image, yes_label, (yes_tx, yes_ty), yes_rect, 0, yes_text_colour);
        }

        active.cached_image = Some(image);
        active.serial = serial;
    }

    /// Drops every font, as on a machine with no root-owned system font.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn ask_forget_fonts_for_tests(&mut self) {
        self.asks.forget_fonts();
    }

    /// Returns the root-owned font file paths loaded for ask rendering.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn ask_loaded_font_paths(&mut self) -> Vec<std::path::PathBuf> {
        self.asks.fonts().loaded_paths().to_vec()
    }
}

fn draw_rect_border(image: &mut Image, rect: Rect, width: i32, colour: u32) {
    if rect.is_empty() || width <= 0 {
        return;
    }
    let w = width.min(rect.width).min(rect.height);
    image.fill(Rect::new(rect.x, rect.y, rect.width, w), colour);
    image.fill(Rect::new(rect.x, rect.y + rect.height - w, rect.width, w), colour);
    image.fill(Rect::new(rect.x, rect.y, w, rect.height), colour);
    image.fill(Rect::new(rect.x + rect.width - w, rect.y, w, rect.height), colour);
}

/// Where the title starts, in logical pixels from the card's top: under the
/// border and the authority stripe.
const TITLE_TOP: i32 = 18;
/// The height of one line of the title, and of the line beneath it.
const TITLE_LINE: i32 = 24;
const SUBTITLE_LINE: i32 = 16;
/// The least height of the head of the card.
const HEADER_MIN: i32 = 68;
/// The least height of the act box: one line of the act and its padding.
/// Where the card has less room than that, the act scrolls within it.
const MIN_ACT_BOX: i32 = 44;
/// Below this width, in logical pixels, a row's label stacks above its
/// value.
const ROWS_SIDE_BY_SIDE: i32 = 300;

/// The act laid out piece by piece, down the act box.
struct Layout<'a> {
    fonts: &'a mut TrustedFonts,
    width: i32,
    scale: f32,
    y: i32,
    pieces: Vec<BodyPiece>,
}

impl Layout<'_> {
    fn px(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    fn gap(&mut self, logical: f32) {
        self.y += self.px(logical);
    }

    fn shape(&mut self, text: &str, face: AskFace, width: i32) -> crate::text::ShapedText {
        let text = sanitize_for_ask(text);
        let (size, mono, weight) = match face {
            AskFace::Heading => (13.0, false, Weight::SEMIBOLD),
            AskFace::Words => (13.0, false, Weight::NORMAL),
            AskFace::Label => (12.5, false, Weight::SEMIBOLD),
            AskFace::Machine => (13.0, true, Weight::NORMAL),
        };
        self.fonts.shape(
            &text,
            (size * self.scale).max(10.0),
            (19.0 * self.scale).max(14.0),
            width.max(1) as f32,
            mono,
            weight,
        )
    }

    fn place(&mut self, x: i32, face: AskFace, shaped: crate::text::ShapedText) -> i32 {
        let height = shaped.height;
        self.pieces.push(BodyPiece {
            x,
            y: self.y,
            face,
            shaped,
        });
        height
    }

    /// A line of its own across the box, wrapped as it needs.
    fn line(&mut self, text: &str, face: AskFace) {
        let shaped = self.shape(text, face, self.width);
        self.y += self.place(0, face, shaped);
    }

    /// An act's sentence and its rows: each label with its value beside it,
    /// or above it on a narrow card.
    fn act(&mut self, act: &Act) {
        if let Some(sentence) = &act.sentence {
            self.line(sentence, AskFace::Words);
            self.gap(8.0);
        }
        let side_by_side = self.width >= self.px(ROWS_SIDE_BY_SIDE as f32);
        let widest = if side_by_side {
            act.rows
                .iter()
                .map(|row| self.shape(&row.label, AskFace::Label, i32::MAX / 2).width)
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let column = (widest + self.px(12.0)).min(self.width * 2 / 5);
        for row in &act.rows {
            let face = if row.machine { AskFace::Machine } else { AskFace::Words };
            if side_by_side {
                let label = self.shape(&row.label, AskFace::Label, column - self.px(12.0));
                let value = self.shape(&row.value, face, self.width - column);
                let label_h = self.place(0, AskFace::Label, label);
                let value_h = self.place(column, face, value);
                self.y += label_h.max(value_h);
            } else {
                self.line(&row.label, AskFace::Label);
                self.line(&row.value, face);
            }
            self.gap(6.0);
        }
    }
}

/// Lays `act` out for the act box, `width` physical pixels wide: every word
/// in a slot of its own, escaped, in the face its slot sets. Text is never
/// split to find a slot.
fn layout_body(fonts: &mut TrustedFonts, act: &AskAct, width: i32, scale: f32) -> AskBody {
    let mut layout = Layout {
        fonts,
        width,
        scale,
        y: 0,
        pieces: Vec::new(),
    };
    match act {
        AskAct::Sent(Sent::One(one)) => layout.act(one),
        AskAct::Sent(Sent::Batch { acts, .. }) => {
            for (number, one) in acts.iter().enumerate() {
                if number > 0 {
                    layout.gap(10.0);
                }
                layout.line(&format!("{}. {}", number + 1, one.title), AskFace::Heading);
                layout.gap(4.0);
                layout.act(one);
            }
        }
        AskAct::Own(own) => {
            layout.line(&own.sentence, AskFace::Words);
            for section in &own.sections {
                layout.gap(12.0);
                layout.line(section.heading, AskFace::Heading);
                layout.gap(2.0);
                let list = section.lines.len() > 1;
                for line in &section.lines {
                    if list {
                        layout.line(&format!("\u{2022} {line}"), AskFace::Words);
                    } else {
                        layout.line(line, AskFace::Words);
                    }
                    layout.gap(2.0);
                }
            }
        }
    }
    let height = layout
        .pieces
        .iter()
        .map(|piece| piece.y + piece.shaped.height)
        .max()
        .unwrap_or(0);
    AskBody {
        pieces: layout.pieces,
        height,
    }
}
