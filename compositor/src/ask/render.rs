use std::{path::PathBuf, time::Instant};

use cosmic_text::Weight;

use super::*;
use crate::{
    State,
    geometry::Rect,
    image::Image,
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
        if self.ask_is_threads() {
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

    /// Returns the ask scene elements (backdrop scrim + card) for `output_number`,
    /// if the active ask is shown on that output and unlocked/uncovered.
    pub(crate) fn ask_scene_elements(&self, output_number: u64) -> Option<(Rect, Rect, u64)> {
        if self.locked() || self.asks.covered() {
            return None;
        }
        let active = self.asks.active()?;
        if active.output_number != Some(output_number) {
            return None;
        }
        Some((active.region_local, active.card_rect_local, active.serial))
    }

    /// Returns the current rendered physical-pixel card image for CPU/GLES drawing.
    pub(crate) fn ask_rendered_image(&self) -> Option<(u64, &Image)> {
        let active = self.asks.active()?;
        let image = active.cached_image.as_ref()?;
        Some((active.serial, image))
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
        let header_h = 68;
        // Measure wrapped hint height so narrow cards expand the footer instead of overlapping buttons.
        let hint_h = {
            let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);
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
        let allow =
            active.caller.is_thread() && active.own.is_none() && region.height >= MIN_THREAD_REGION.1 + ALLOW_ROW;
        let allow_row = if allow { ALLOW_ROW } else { 0 };
        let footer_h = 84 + (hint_h - HINT_LINE).max(0) + allow_row;

        let inner_w_no_bar = (card_w - pad_x * 2 - act_pad_x * 2).max(120);
        let inner_w_with_bar = (inner_w_no_bar - scrollbar_w).max(100);
        let max_act_box_h = (max_card_h - header_h - footer_h).max(72);

        let sanitized = sanitize_for_ask(&active.act);
        let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);
        let mono_size = (13.0 * scale).max(10.0);
        let mono_line = (19.0 * scale).max(14.0);

        let shaped_no_bar = fonts.shape(
            &sanitized,
            mono_size,
            mono_line,
            inner_w_no_bar as f32 * scale,
            true,
            Weight::NORMAL,
        );
        let content_h_no_bar_logical = ((shaped_no_bar.height as f32) / scale).ceil() as i32;
        let needs_scroll = content_h_no_bar_logical + act_pad_y * 2 > max_act_box_h;

        let (act_box_h, max_scroll, shaped_act) = if needs_scroll {
            let shaped_bar = fonts.shape(
                &sanitized,
                mono_size,
                mono_line,
                inner_w_with_bar as f32 * scale,
                true,
                Weight::NORMAL,
            );
            let content_h_logical = ((shaped_bar.height as f32) / scale).ceil() as i32;
            let viewport_h = (max_act_box_h - act_pad_y * 2).max(24);
            (max_act_box_h, (content_h_logical - viewport_h).max(1), shaped_bar)
        } else {
            let desired = (content_h_no_bar_logical + act_pad_y * 2).max(76);
            (desired.min(max_act_box_h), 0, shaped_no_bar)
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

        let px = |logical: i32| -> i32 { ((i64::from(logical) * i64::from(scale_120) + 60) / 120) as i32 };
        let card_w_px = px(card_w).max(1);
        let pad_x_px = px(pad_x);
        let no_w_px = px(no_w);
        let yes_w_px = px(yes_w);
        let subtitle = match (&active.own, &active.caller) {
            (Some(_), _) => "Asked for from the Agent's surface".to_string(),
            (None, AskCaller::Person) => "Requested by your desktop".to_string(),
            (None, AskCaller::Thread(thread)) => format!("Requested by the Agent, in thread {thread}"),
        };
        let title = match &active.own {
            Some(OwnAsk::YoloMode) => "Turn on YOLO mode",
            Some(OwnAsk::RootAllowance { .. }) => "Let a thread act as root",
            None => "Confirm root action",
        };
        let allow_w_px = px(allow_w);
        let subtitle_str = subtitle.as_str();
        let chrome = AskChrome {
            title: fonts.shape(
                title,
                (18.0 * scale).max(12.0),
                (24.0 * scale).max(16.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::BOLD,
            ),
            subtitle: fonts.shape(
                subtitle_str,
                (12.0 * scale).max(10.0),
                (16.0 * scale).max(12.0),
                (card_w_px - pad_x_px * 2) as f32,
                false,
                Weight::SEMIBOLD,
            ),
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
        active.shaped_act = Some(shaped_act);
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
        let header_h = px(68);

        let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);

        if let Some(chrome) = active.chrome.as_ref() {
            fonts.draw(
                &mut image,
                &chrome.title,
                (pad_x, border + stripe_h + px(12)),
                Rect::new(pad_x, border + stripe_h, card_w - pad_x * 2, header_h),
                0,
                ASK_TITLE_TEXT,
            );
            fonts.draw(
                &mut image,
                &chrome.subtitle,
                (pad_x, border + stripe_h + px(38)),
                Rect::new(pad_x, border + stripe_h, card_w - pad_x * 2, header_h),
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
        if let Some(act_shaped) = active.shaped_act.as_ref() {
            fonts.draw(
                &mut image,
                act_shaped,
                (act_clip.x, act_clip.y),
                act_clip,
                px(active.scroll_y),
                ASK_ACT_TEXT,
            );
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

    /// Snapshot of the active ask card for integration tests.
    #[doc(hidden)]
    pub fn ask_test_state(&self) -> Option<AskTestState> {
        let active = self.asks.active()?;
        Some(AskTestState {
            id: active.id.clone(),
            thread: match &active.caller {
                AskCaller::Person => None,
                AskCaller::Thread(thread) => Some(thread.clone()),
            },
            act: active.act.clone(),
            ready: active.ready && self.ask_is_ready(Instant::now()),
            scrollable: active.max_scroll > 0,
            scroll_y: active.scroll_y,
            max_scroll: active.max_scroll,
            card_rect: active.card_rect_desktop,
            yes_rect: active.yes_rect_desktop,
            no_rect: active.no_rect_desktop,
            allow_rect: active.allow_rect_desktop,
            act_box_rect: active.act_box_desktop,
            output: active.output_number,
            region: Rect::new(
                active.output_origin.0 + active.region_local.x,
                active.output_origin.1 + active.region_local.y,
                active.region_local.width,
                active.region_local.height,
            ),
            hint_rect: Rect::new(
                active.card_rect_desktop.x + 20,
                active.act_box_desktop.y + active.act_box_desktop.height + 10,
                active.card_rect_desktop.width - 40,
                active.hint_height,
            ),
        })
    }

    /// The thread IDs whose asks wait or show, for tests.
    #[doc(hidden)]
    pub fn ask_waiting_threads_for_tests(&self) -> Vec<String> {
        self.ask_waiting_threads()
    }

    /// The ask is covered while no display shows it though the desktop is
    /// unlocked: the backend says so when another virtual terminal takes the
    /// displays, and again when they are back. The wait stops while it is
    /// covered and starts afresh when it is shown again.
    pub fn ask_set_covered(&mut self, covered: bool) {
        if self.asks.covered() == covered {
            return;
        }
        self.asks.set_covered(covered);
        if covered {
            self.reset_active_ask_dwell();
            if let Some(active) = self.asks.active_mut() {
                active.hovered = None;
                active.pressed = None;
                active.dragging_scrollbar = false;
            }
        } else {
            self.reconcile_ask_dwell();
        }
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }

    /// Drops every font, as on a machine with no root-owned system font.
    #[doc(hidden)]
    pub fn ask_forget_fonts_for_tests(&mut self) {
        self.asks.forget_fonts();
    }

    /// Returns the root-owned font file paths loaded for ask rendering.
    #[doc(hidden)]
    pub fn ask_loaded_font_paths(&mut self) -> Vec<PathBuf> {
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
