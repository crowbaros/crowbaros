use std::time::Instant;

mod identity_check;

use super::{look::colour, *};
use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::{
        ask::{CardButton, CardLayout, CardText},
        ask_act::{Act, OwnWords},
    },
    text::{TrustedFonts, machine_text, sanitize_for_ask},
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
            // Defer the ask while a higher shell layer (e.g. launcher) overlaps the drawer. The person's
            // picture of themselves does not: it is drawn under the drawer (`stacked_layers`).
            let index = self.layers.iter().position(|l| l.surface == agent)?;
            let covered = self.mapped_layers().any(|other| {
                let other_index = self.layers.iter().position(|l| l.surface == other.surface);
                other.surface != agent
                    && other.namespace != crate::model::layer::RECORDING_FLOATING_MARK_NAMESPACE
                    && other.namespace != crate::model::layer::RECORDING_CAMERA_NAMESPACE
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
            // Defer for OVERLAY layers (e.g. launcher), but ignore TOP bar/dock, the floating marks and the camera's preview.
            let covered_by_layer = self.mapped_layers().any(|layer| {
                layer.output == output
                    && !crate::model::layer::floats_over_fullscreen(&layer.namespace)
                    && layer.namespace != crate::model::layer::CAPTURE_PINS_NAMESPACE
                    && layer.namespace != crate::model::layer::RECORDING_CAMERA_NAMESPACE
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

    /// Returns display geometry for where the active ask draws: for the
    /// person's, the display it shows on, or the one under the pointer when
    /// it first shows or its display goes; for a thread's, the Agent's
    /// surface.
    pub(super) fn active_ask_output_info(&self) -> Option<AskOutputInfo> {
        if self.asks.shows_thread_ask() {
            return self.thread_ask_output_info();
        }
        self.whole_output_info(self.asks.active().and_then(|active| active.output_number))
    }

    fn whole_output_info(&self, shown_on: Option<u64>) -> Option<AskOutputInfo> {
        let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
        let output = self
            .outputs()
            .iter()
            .find(|o| Some(o.number) == shown_on)
            .or_else(|| self.outputs().iter().find(|o| o.rect().contains(px, py)))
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
        let waiting = self.asks.person_asks_waiting() + self.asks.thread_asks_waiting();
        let thread_title = match self.asks.active().map(|active| &active.caller) {
            Some(AskCaller::Thread(thread)) => self.asks.thread_title(thread).map(str::to_owned),
            _ => None,
        };
        let (active, font_store) = self.asks.active_and_font_store();
        let Some(active) = active else {
            return;
        };
        let Some(info) = output_info else {
            active.output_number = None;
            active.cached_image = None;
            return;
        };
        active.waiting = waiting;
        active.output_number = Some(info.number);
        active.output_origin = info.origin;
        active.output_logical_size = info.logical_size;
        active.scale_120 = info.scale_120;
        active.region_local = info.region;

        let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);
        let mut shaper = Shaper {
            palette: look::palette(active.tone),
            fonts,
            scale: f32::from(info.scale_120 as u16) / 120.0,
            machine: machine_words(active),
        };
        let card = lay_out_card(&mut shaper, active, info.region, waiting, thread_title.as_deref());
        let region = info.region;
        let (card_w, card_h) = (card.width, card.height);
        let local_x = region.x + ((region.width - card_w) / 2).max(0);
        let local_y = region.y + ((region.height - card_h) / 2).max(0);
        let card_local = Rect::new(local_x, local_y, card_w, card_h);
        let card_desktop = Rect::new(info.origin.0 + local_x, info.origin.1 + local_y, card_w, card_h);
        let on_desktop = |rect: Rect| {
            Rect::new(
                card_desktop.x + rect.x,
                card_desktop.y + rect.y,
                rect.width,
                rect.height,
            )
        };
        let mut layout = card.layout;
        let px = |logical: i32| ((i64::from(logical) * i64::from(info.scale_120) + 60) / 120) as i32;
        layout.shadow = shadow(
            (px(card_w).max(1), px(card_h).max(1)),
            px(look::SHADOW),
            px(look::SHADOW_DROP),
            px(look::CARD_RADIUS),
        );
        let max_scroll = (layout.content_height - layout.viewport.height).max(0);

        active.max_scroll = max_scroll;
        active.scroll_y = active.scroll_y.clamp(0, max_scroll);
        active.card_rect_local = card_local;
        active.card_rect_desktop = card_desktop;
        active.act_box_desktop = on_desktop(layout.viewport);
        active.scrollbar_rect_desktop = (max_scroll > 0).then(|| on_desktop(thumb_track(&layout, card_w)));
        active.yes_rect_desktop = on_desktop(layout.yes.rect);
        active.no_rect_desktop = on_desktop(layout.no.rect);
        active.allow_rect_desktop = layout.allow.as_ref().map(|allow| on_desktop(allow.rect));
        active.card = Some(layout);

        self.render_active_ask_card(Instant::now());
    }

    pub(super) fn render_active_ask_card(&mut self, now: Instant) {
        let is_locked = self.locked();
        let is_covered = self.asks.covered();
        let dwell = self.asks.dwell().unwrap_or(ASK_DWELL);
        let serial = self.asks.next_serial();
        let (active, font_store) = self.asks.active_and_font_store();
        let Some(active) = active else {
            return;
        };
        let Some(layout) = active.card.as_ref() else {
            active.cached_image = None;
            active.serial = serial;
            return;
        };
        if active.output_number.is_none() || active.card_rect_local.is_empty() {
            active.cached_image = None;
            active.serial = serial;
            return;
        }
        let at_end = active.scroll_y >= active.max_scroll;
        let progress = if !is_locked && !is_covered {
            active.dwell_started.map_or(0.0, |start| {
                (now.saturating_duration_since(start).as_secs_f32() / dwell.as_secs_f32()).clamp(0.0, 1.0)
            })
        } else {
            0.0
        };
        let ready = !is_locked && !is_covered && progress >= 1.0;
        active.ready = ready;
        let fonts = font_store.get_or_insert_with(TrustedFonts::load_system);
        let image = draw_card(
            fonts,
            layout,
            look::palette(active.tone),
            &Drawn {
                scale_120: active.scale_120,
                size: (active.card_rect_local.width, active.card_rect_local.height),
                scroll_y: active.scroll_y,
                max_scroll: active.max_scroll,
                at_end,
                ready,
                progress,
                hovered: active.hovered,
            },
        );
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

/// Shapes the card's text at its display's scale, every word escaped. Where
/// a thread is named in words, its ID is set in monospace, as machine text.
struct Shaper<'a> {
    palette: &'static look::Palette,
    fonts: &'a mut TrustedFonts,
    scale: f32,
    /// Words of the ask's own set in monospace where they stand in words:
    /// the thread it names, and the programs Fulcrum's own asks name.
    machine: Vec<String>,
}

impl Shaper<'_> {
    /// `text` in `face`, wrapped to `width` logical pixels, at the card's
    /// corner until it is placed.
    fn text(&mut self, text: &str, face: AskFace, kind: look::Type, width: i32, colour: u32) -> CardText {
        let (size, line, width) = (
            kind.size * self.scale,
            kind.line * self.scale,
            (width.max(1) as f32 * self.scale).max(1.0),
        );
        let shaped = if kind.mono {
            let advance = self
                .fonts
                .shape("0000000000", size, line, f32::MAX, true, kind.weight)
                .width as f32
                / 10.0;
            let line_chars = if advance > 0.0 {
                (width / advance).floor() as usize
            } else {
                0
            };
            self.fonts
                .shape(&machine_text(text, line_chars), size, line, width, true, kind.weight)
        } else {
            let text = sanitize_for_ask(text);
            let spans = machine_spans(&text, &self.machine);
            self.fonts.shape_spans(&spans, size, line, width, kind.weight)
        };
        let size = (
            (shaped.width as f32 / self.scale).ceil() as i32,
            ((shaped.height as f32 / self.scale).ceil() as i32).max(kind.line.ceil() as i32),
        );
        CardText {
            at: (0, 0),
            size,
            face,
            colour,
            #[cfg(any(test, feature = "test-support"))]
            font_size: kind.size,
            shaped,
        }
    }

    /// `text` on one line, as wide as it is.
    fn line(&mut self, text: &str, face: AskFace, kind: look::Type, colour: u32) -> CardText {
        self.text(text, face, kind, i32::MAX / 4, colour)
    }
}

/// `text` cut into runs of words and of the machine words in it, the
/// machine words marked to be set in monospace.
fn machine_spans<'t>(text: &'t str, machine: &[String]) -> Vec<(&'t str, bool)> {
    let mut spans = Vec::new();
    let mut rest = text;
    loop {
        let next = machine
            .iter()
            .filter(|word| !word.is_empty())
            .filter_map(|word| rest.find(word.as_str()).map(|at| (at, word.len())))
            .min();
        let Some((at, length)) = next else {
            if !rest.is_empty() {
                spans.push((rest, false));
            }
            return spans;
        };
        if at > 0 {
            spans.push((&rest[..at], false));
        }
        spans.push((&rest[at..at + length], true));
        rest = &rest[at + length..];
    }
}

fn placed(mut text: CardText, x: i32, y: i32) -> CardText {
    text.at = (x, y);
    text
}

/// The card laid out, and its size.
struct Card {
    width: i32,
    height: i32,
    layout: CardLayout,
}

/// The words an ask sets in monospace where they stand in words: the
/// thread it names, the one that asked or the one a root allowance is for,
/// and the programs Fulcrum's own asks name.
fn machine_words(active: &ActiveAsk) -> Vec<String> {
    let mut words: Vec<String> = match (&active.own, &active.caller) {
        (Some(OwnAsk::RootAllowance { thread, .. }), _) | (_, AskCaller::Thread(thread)) => {
            vec![sanitize_for_ask(thread)]
        }
        _ => Vec::new(),
    };
    if matches!(active.act, AskAct::Own(_)) {
        words.extend(look::MACHINE_WORDS.iter().map(|word| (*word).to_string()));
    }
    words
}

fn lay_out_card(
    shaper: &mut Shaper,
    active: &ActiveAsk,
    region: Rect,
    waiting: usize,
    thread_title: Option<&str>,
) -> Card {
    let thread = active.caller.is_thread();
    let margin = if region.width < look::NARROW_REGION {
        look::NARROW_MARGIN
    } else if thread {
        look::THREAD_MARGIN
    } else {
        look::MARGIN
    };
    let width = look::CARD_WIDTH
        .min(region.width - margin * 2)
        .max(region.width.min(200))
        .max(1);
    let max_height = (region.height - margin * 2)
        .min(look::CARD_HEIGHT)
        .max(region.height.min(200))
        .max(1);
    let narrow = width < look::NARROW_CARD;
    let pad = if narrow { look::NARROW_PAD } else { look::PAD };
    let inner = (width - pad * 2).max(1);
    let heavy = matches!(active.act, AskAct::Own(_));
    let mark = if heavy { look::MARK_BAND } else { look::MARK_LINE };

    let mut head = Vec::new();
    let head_top = mark + if narrow { look::NARROW_HEAD_TOP } else { look::HEAD_TOP };
    let mut y = head_top;
    let title_type = if narrow { look::NARROW_TITLE } else { look::TITLE };
    let asked_type = if narrow {
        look::NARROW_ASKED_FOR
    } else {
        look::ASKED_FOR
    };
    let asked_colour = if heavy {
        shaper.palette.band_asked_for
    } else {
        shaper.palette.asked_for
    };
    let count =
        look::waiting(waiting).map(|count| shaper.line(&count, AskFace::Count, look::COUNT, shaper.palette.asked_for));
    let chip_width = count.as_ref().map_or(0, |count| count.size.0 + look::CHIP_PAD * 2);
    let chip_beside = count.is_some() && inner - look::MARK_SIZE - chip_width - look::COUNT_GAP * 2 >= inner / 2;
    let title_width = if chip_beside {
        inner - look::MARK_SIZE - chip_width - look::COUNT_GAP * 2
    } else {
        inner - look::MARK_SIZE - look::COUNT_GAP
    };
    let title = shaper.text(
        active.act.title(),
        AskFace::Title,
        title_type,
        title_width,
        shaper.palette.title,
    );
    let authority = Rect::new(
        pad + inner - look::MARK_SIZE,
        head_top + ((title_type.line as i32 - look::MARK_SIZE) / 2).max(0),
        look::MARK_SIZE,
        look::MARK_SIZE,
    );
    y += title.size.1 + look::TITLE_GAP;
    head.push(placed(title, pad, head_top));
    let words = asked_for(active.own.as_ref(), &active.caller, thread_title);
    let mut asked = shaper.text(&words, AskFace::AskedFor, asked_type, inner, asked_colour);
    let one_line = asked_type.line.ceil() as i32;
    let id_alone = match words.rsplit_once(" \u{b7} ") {
        Some((before, id)) if thread_title.is_some() && asked.size.1 > one_line => {
            asked = shaper.text(before, AskFace::AskedFor, asked_type, inner, asked_colour);
            Some(shaper.text(
                id,
                AskFace::AskedFor,
                look::NARROW_ASKED_FOR,
                inner,
                shaper.palette.muted,
            ))
        }
        _ => None,
    };
    let asked_height = asked.size.1;
    head.push(placed(asked, pad, y));
    y += asked_height;
    if let Some(id) = id_alone {
        let height = id.size.1;
        head.push(placed(id, pad, y));
        y += height;
    }
    let mut count_chip = None;
    if let Some(count) = count {
        let (chip_x, chip_y) = if chip_beside {
            (
                authority.x - look::COUNT_GAP - chip_width,
                head_top + ((title_type.line as i32 - look::CHIP_HEIGHT) / 2).max(0),
            )
        } else {
            let at = (pad, y + look::CHIP_GAP);
            y += look::CHIP_GAP + look::CHIP_HEIGHT;
            at
        };
        let text_y = chip_y + (look::CHIP_HEIGHT - count.size.1) / 2;
        head.push(placed(count, chip_x + look::CHIP_PAD, text_y));
        count_chip = Some(Rect::new(chip_x, chip_y, chip_width, look::CHIP_HEIGHT));
    }
    let head_height = y + if narrow {
        look::NARROW_HEAD_BOTTOM
    } else {
        look::HEAD_BOTTOM
    };

    let rows_pad = if narrow { look::NARROW_ROWS_PAD } else { look::ROWS_PAD };
    let column = label_column(shaper, &active.act, inner, rows_pad);
    let mut body = Body {
        shaper,
        texts: Vec::new(),
        panels: Vec::new(),
        y: if heavy { look::BAND_GAP } else { 0 },
        column,
        rows_pad,
    };
    body.act(&active.act, pad, inner);
    let content_height = body.y
        + if narrow {
            look::NARROW_BODY_BOTTOM
        } else {
            look::BODY_BOTTOM
        };
    let (mut body_texts, mut panels) = (body.texts, body.panels);

    let allow = thread && active.act.sent().is_some_and(|act| !act.requires_person());
    let answers = Answers {
        no: (look::NO_WORD, look::NO_KEY),
        yes: (look::YES_WORD, look::YES_KEY),
    };
    let mut foot = lay_out_foot(shaper, width, pad, narrow, &answers, allow);
    if narrow && allow && head_height + content_height + foot.height > max_height {
        foot = lay_out_foot(shaper, width, pad, narrow, &answers, false);
    }
    let natural = head_height + content_height + foot.height;
    let (height, foot, viewport, head_scrolls, content_height) = if natural <= max_height {
        let viewport = Rect::new(0, head_height, width, content_height);
        (natural, foot, viewport, false, content_height)
    } else if head_height + look::MIN_BODY + foot.height <= max_height {
        let viewport = Rect::new(0, head_height, width, max_height - head_height - foot.height);
        (max_height, foot, viewport, false, content_height)
    } else {
        let height = max_height.max(mark + look::MIN_BODY + foot.height);
        let viewport = Rect::new(0, mark, width, height - mark - foot.height);
        for text in &mut head {
            text.at.1 -= mark;
        }
        if let Some(chip) = count_chip.as_mut() {
            chip.y -= mark;
        }
        let shift = head_height - mark;
        for text in &mut body_texts {
            text.at.1 += shift;
        }
        for panel in &mut panels {
            panel.y += shift;
        }
        (height, foot, viewport, true, content_height + shift)
    };
    let foot_top = height - foot.height;
    let shift = |mut button: CardButton| {
        button.rect.y += foot_top;
        for text in &mut button.texts {
            text.at.1 += foot_top;
        }
        button
    };
    Card {
        width,
        height,
        layout: CardLayout {
            heavy,
            pad,
            shadow: Image::new(0, 0),
            authority,
            count_chip,
            head,
            head_scrolls,
            head_height,
            body: body_texts,
            panels,
            viewport,
            content_height,
            foot_top,
            no: shift(foot.no),
            yes: shift(foot.yes),
            allow: foot.allow.map(shift),
        },
    }
}

/// How far from the rows' inner edge every value starts, one column for the
/// whole card so values line up from act to act, or `None` where the rows
/// are too narrow and each label stacks above its value.
fn label_column(shaper: &mut Shaper, act: &AskAct, width: i32, rows_pad: i32) -> Option<i32> {
    let inner = (width - rows_pad * 2).max(1);
    if inner < look::ROWS_SIDE_BY_SIDE {
        return None;
    }
    let acts: Vec<&Act> = match act {
        AskAct::Sent(Sent::One(one)) | AskAct::Rows(one) => vec![one],
        AskAct::Sent(Sent::Batch { acts, .. }) => acts.iter().collect(),
        AskAct::Own(_) => Vec::new(),
    };
    let widest = acts
        .iter()
        .flat_map(|act| act.rows.iter())
        .map(|row| {
            shaper
                .line(&row.label, AskFace::Label, look::LABEL, shaper.palette.muted)
                .size
                .0
        })
        .max()
        .unwrap_or(0);
    Some((widest + look::LABEL_GAP).max(look::LABEL_COLUMN).min(inner * 2 / 5))
}

/// The act laid out down what scrolls, from its top.
struct Body<'s, 'f> {
    shaper: &'s mut Shaper<'f>,
    texts: Vec<CardText>,
    panels: Vec<Rect>,
    y: i32,
    column: Option<i32>,
    rows_pad: i32,
}

impl Body<'_, '_> {
    fn push(&mut self, text: CardText, x: i32) -> i32 {
        let height = text.size.1;
        self.texts.push(placed(text, x, self.y));
        height
    }

    fn act(&mut self, act: &AskAct, x: i32, width: i32) {
        match act {
            AskAct::Sent(Sent::One(one)) | AskAct::Rows(one) => self.one(one, x, width),
            AskAct::Sent(Sent::Batch { acts, .. }) => {
                for (number, one) in acts.iter().enumerate() {
                    if number > 0 {
                        self.y += look::GROUP_GAP;
                    }
                    let heading = self.shaper.text(
                        &format!("{}. {}", number + 1, one.title),
                        AskFace::Heading,
                        look::HEADING,
                        width,
                        self.shaper.palette.title,
                    );
                    self.y += self.push(heading, x) + look::HEADING_GAP;
                    self.one(one, x, width);
                }
            }
            AskAct::Own(own) => self.own(own, x, width),
        }
    }

    fn sentence(&mut self, sentence: &str, x: i32, width: i32) {
        let text = self.shaper.text(
            sentence,
            AskFace::Words,
            look::SENTENCE,
            width,
            self.shaper.palette.text,
        );
        self.y += self.push(text, x);
    }

    fn one(&mut self, act: &Act, x: i32, width: i32) {
        if let Some(sentence) = &act.sentence {
            self.sentence(sentence, x, width);
            self.y += look::SENTENCE_GAP;
        }
        let top = self.y;
        self.y += self.rows_pad;
        let inner = (width - self.rows_pad * 2).max(1);
        let left = x + self.rows_pad;
        for (index, row) in act.rows.iter().enumerate() {
            if index > 0 {
                self.y += look::ROW_GAP;
            }
            let (face, kind) = if row.machine {
                (AskFace::Machine, look::MACHINE)
            } else {
                (AskFace::Words, look::WORDS)
            };
            match self.column {
                Some(column) => {
                    let label = self.shaper.text(
                        &row.label,
                        AskFace::Label,
                        look::LABEL,
                        column - look::LABEL_GAP,
                        self.shaper.palette.muted,
                    );
                    let value = self
                        .shaper
                        .text(&row.value, face, kind, inner - column, self.shaper.palette.value);
                    let drop = if row.machine { 0 } else { look::LABEL_DROP };
                    let label_height = label.size.1 + drop;
                    self.texts.push(placed(label, left, self.y + drop));
                    let value_height = self.push(value, left + column);
                    self.y += label_height.max(value_height);
                }
                None => {
                    let label = self.shaper.text(
                        &row.label,
                        AskFace::Label,
                        look::LABEL,
                        inner,
                        self.shaper.palette.muted,
                    );
                    self.y += self.push(label, left) + look::STACK_GAP;
                    let value = self
                        .shaper
                        .text(&row.value, face, kind, inner, self.shaper.palette.value);
                    self.y += self.push(value, left);
                }
            }
        }
        self.y += self.rows_pad;
        self.panels.push(Rect::new(x, top, width, self.y - top));
    }

    fn own(&mut self, own: &OwnWords, x: i32, width: i32) {
        let lead = self.shaper.text(
            &own.sentence,
            AskFace::Words,
            look::LEAD,
            width,
            self.shaper.palette.title,
        );
        self.y += self.push(lead, x);
        for section in &own.sections {
            self.y += look::SECTION_GAP;
            let heading = self.shaper.text(
                section.heading,
                AskFace::Heading,
                look::HEADING,
                width,
                self.shaper.palette.title,
            );
            self.y += self.push(heading, x) + look::HEADING_GAP;
            let list = section.lines.len() > 1;
            for (index, line) in section.lines.iter().enumerate() {
                if index > 0 {
                    self.y += look::LINE_GAP;
                }
                if list {
                    let bullet =
                        self.shaper
                            .line("\u{2022}", AskFace::Words, look::SENTENCE, self.shaper.palette.muted);
                    let indent = look::BULLET_INDENT;
                    let text = self.shaper.text(
                        line,
                        AskFace::Words,
                        look::SENTENCE,
                        width - indent,
                        self.shaper.palette.section_line,
                    );
                    self.push(bullet, x);
                    self.y += self.push(text, x + indent);
                } else {
                    let text = self.shaper.text(
                        line,
                        AskFace::Words,
                        look::SENTENCE,
                        width,
                        self.shaper.palette.section_line,
                    );
                    self.y += self.push(text, x);
                }
            }
        }
    }
}

/// The foot laid out from its own top: "Let this thread act as root…", No,
/// and Yes.
struct Foot {
    height: i32,
    no: CardButton,
    yes: CardButton,
    allow: Option<CardButton>,
}

/// A button's word and key, and how wide the button is with the key beside
/// its word, and with the key under it.
fn button_texts(
    shaper: &mut Shaper,
    word: &str,
    key: &str,
    word_colour: u32,
    key_colour: u32,
) -> (Vec<CardText>, i32, i32) {
    let word = shaper.line(word, AskFace::Button, look::BUTTON, word_colour);
    let key = shaper.line(key, AskFace::Key, look::KEY, key_colour);
    let beside = look::BUTTON_PAD * 2 + word.size.0 + look::KEY_GAP + key.size.0;
    let under = look::TALL_BUTTON_PAD * 2 + word.size.0.max(key.size.0);
    (vec![word, key], beside, under)
}

/// Sets a button's word with its key under it, in the middle of `rect`.
fn tall_button(rect: Rect, texts: Vec<CardText>) -> CardButton {
    let total: i32 = texts.iter().map(|text| text.size.1).sum();
    let mut y = rect.y + (rect.height - total) / 2;
    let texts = texts
        .into_iter()
        .map(|text| {
            let at = (rect.x + (rect.width - text.size.0) / 2, y);
            y += text.size.1;
            placed(text, at.0, at.1)
        })
        .collect();
    CardButton { rect, texts }
}

/// Sets a button's texts in the middle of `rect`, side by side.
fn button(rect: Rect, texts: Vec<CardText>) -> CardButton {
    let total: i32 =
        texts.iter().map(|text| text.size.0).sum::<i32>() + look::KEY_GAP * (texts.len() as i32 - 1).max(0);
    let mut x = rect.x + ((rect.width - total) / 2).max(0);
    let texts = texts
        .into_iter()
        .map(|text| {
            let y = rect.y + (rect.height - text.size.1) / 2;
            let at = x;
            x += text.size.0 + look::KEY_GAP;
            placed(text, at, y)
        })
        .collect();
    CardButton { rect, texts }
}

struct Answers {
    no: (&'static str, &'static str),
    yes: (&'static str, &'static str),
}

/// The foot: No and Yes at its right, each key beside its word, or under it
/// where they cannot sit side by side so; and "Let this thread act as
/// root…" at its left, on the same row where there is room, or else on a
/// row of its own below the answers.
fn lay_out_foot(shaper: &mut Shaper, width: i32, pad: i32, narrow: bool, answers: &Answers, allow: bool) -> Foot {
    let inner = (width - pad * 2).max(1);
    let foot_pad = if narrow { look::NARROW_FOOT_PAD } else { look::FOOT_PAD };
    let gap = if narrow { look::NARROW_FOOT_GAP } else { look::FOOT_GAP };
    let (no_texts, no_width, no_under) = button_texts(
        shaper,
        answers.no.0,
        answers.no.1,
        shaper.palette.no_text,
        shaper.palette.no_key,
    );
    let (yes_texts, yes_width, yes_under) =
        button_texts(shaper, answers.yes.0, answers.yes.1, colour::YES_TEXT, colour::YES_KEY);
    let answers_width = no_width + look::BUTTON_GAP + yes_width;
    let side_by_side = answers_width <= inner;
    let room = if side_by_side {
        inner - answers_width - look::BUTTON_GAP
    } else {
        0
    };
    let allow_text = allow.then(|| {
        shaper.text(
            look::ALLOW,
            AskFace::Button,
            look::ALLOW_TYPE,
            inner - look::ALLOW_PAD * 2,
            shaper.palette.allow_text,
        )
    });
    let allow_beside = allow_text
        .as_ref()
        .is_some_and(|text| text.size.0 + look::ALLOW_PAD * 2 <= room);

    let mut y = foot_pad;
    let (no, yes, row_height) = if side_by_side {
        let yes_rect = Rect::new(pad + inner - yes_width, y, yes_width, look::BUTTON_HEIGHT);
        let no_rect = Rect::new(
            yes_rect.x - look::BUTTON_GAP - no_width,
            y,
            no_width,
            look::BUTTON_HEIGHT,
        );
        (
            button(no_rect, no_texts),
            button(yes_rect, yes_texts),
            look::BUTTON_HEIGHT,
        )
    } else if no_under + look::BUTTON_GAP + yes_under <= inner {
        let share = inner * look::NARROW_NO_SHARE / 100;
        let no_w = no_under.max(share).min(inner - look::BUTTON_GAP - yes_under);
        let yes_w = inner - look::BUTTON_GAP - no_w;
        let no_rect = Rect::new(pad, y, no_w, look::TALL_BUTTON_HEIGHT);
        let yes_rect = Rect::new(pad + no_w + look::BUTTON_GAP, y, yes_w, look::TALL_BUTTON_HEIGHT);
        (
            tall_button(no_rect, no_texts),
            tall_button(yes_rect, yes_texts),
            look::TALL_BUTTON_HEIGHT,
        )
    } else {
        let no_rect = Rect::new(pad, y, inner, look::BUTTON_HEIGHT);
        let yes_rect = Rect::new(pad, y + look::BUTTON_HEIGHT + gap, inner, look::BUTTON_HEIGHT);
        (
            button(no_rect, no_texts),
            button(yes_rect, yes_texts),
            look::BUTTON_HEIGHT * 2 + gap,
        )
    };
    let mut allow_button = None;
    if let Some(text) = allow_text {
        let rect_width = (text.size.0 + look::ALLOW_PAD * 2).min(inner);
        let height = look::ALLOW_HEIGHT.max(text.size.1 + 6);
        let top = if allow_beside {
            y + (row_height - height) / 2
        } else {
            y + row_height + gap
        };
        let rect = Rect::new(pad - look::ALLOW_PAD, top, rect_width, height);
        allow_button = Some(button(rect, vec![text]));
        if !allow_beside {
            y += height + gap;
        }
    }
    y += row_height;
    Foot {
        height: y + foot_pad,
        no,
        yes,
        allow: allow_button,
    }
}

/// Where the scroll thumb runs, on the card.
fn thumb_track(layout: &CardLayout, card_width: i32) -> Rect {
    let viewport = layout.viewport;
    Rect::new(
        card_width - i32::midpoint(layout.pad, look::THUMB_WIDTH),
        viewport.y + 4,
        look::THUMB_WIDTH,
        (viewport.height - 8).max(look::THUMB_MIN),
    )
}

/// What the card shows as it is drawn now.
struct Drawn {
    scale_120: u32,
    size: (i32, i32),
    scroll_y: i32,
    max_scroll: i32,
    at_end: bool,
    ready: bool,
    progress: f32,
    hovered: Option<AskButton>,
}

/// Fades what scrolls into the card's ground over `height` pixels from the
/// edge at `y`, downwards when `down`.
fn fade(image: &mut Image, x: i32, width: i32, y: i32, height: i32, down: bool, card: u32) {
    for step in 0..height.max(0) {
        let strength = 1.0 - (step as f32 + 0.5) / height as f32;
        let alpha = (strength * 255.0).round() as u32;
        let row = if down { y + step } else { y - 1 - step };
        let ground = card & 0x00ff_ffff;
        let premultiplied = |channel: u32| ((((ground >> channel) & 0xff) * alpha + 127) / 255) << channel;
        let argb = (alpha << 24) | premultiplied(16) | premultiplied(8) | premultiplied(0);
        image.fill(Rect::new(x, row, width, 1), argb);
    }
}

fn draw_card(fonts: &mut TrustedFonts, layout: &CardLayout, p: &look::Palette, now: &Drawn) -> Image {
    let px = |logical: i32| -> i32 { ((i64::from(logical) * i64::from(now.scale_120) + 60) / 120) as i32 };
    let on_card = |rect: Rect| Rect::new(px(rect.x), px(rect.y), px(rect.width), px(rect.height));
    let (width, height) = (px(now.size.0).max(1), px(now.size.1).max(1));
    let card = Rect::new(0, 0, width, height);
    let radius = px(look::CARD_RADIUS);
    let edge = px(1).max(1);
    let inside = Rect::new(edge, edge, width - 2 * edge, height - 2 * edge);
    let mut image = Image::new(width, height);
    let mark = px(if layout.heavy { look::MARK_BAND } else { look::MARK_LINE });
    let below_mark = Rect::new(0, mark, width, height - mark);
    image.fill_rounded_in(
        card,
        radius,
        if layout.heavy { p.heavy_edge } else { p.edge },
        below_mark,
    );
    image.fill_rounded_in(inside, radius - edge, p.card, below_mark);

    let banded = layout.heavy && !layout.head_scrolls;
    if banded {
        let head = px(layout.head_height);
        image.fill_rounded_in(inside, radius - edge, p.band_ground, Rect::new(0, 0, width, head));
        image.fill(Rect::new(edge, head - edge, width - 2 * edge, edge), p.band_edge);
    }
    image.fill_rounded_in(card, radius, colour::AMBER, Rect::new(0, 0, width, mark));
    if p.mark_edge != colour::AMBER {
        image.fill_rounded_in(card, radius, p.mark_edge, Rect::new(0, mark - edge, width, edge));
    }
    if !layout.head_scrolls {
        let tile = on_card(layout.authority);
        let radius = px(look::MARK_RADIUS);
        draw_authority(&mut image, tile, radius);
        if p.mark_edge != colour::AMBER {
            image.stroke_rounded(tile, radius, edge, p.mark_edge);
        }
    }

    let viewport = on_card(layout.viewport);
    let scroll = px(now.scroll_y);
    let top = viewport.y;
    let content = Rect::new(edge, viewport.y, width - 2 * edge, viewport.height);
    for panel in &layout.panels {
        let rect = on_card(*panel);
        image.fill_rounded_in(
            Rect::new(rect.x, top + rect.y - scroll, rect.width, rect.height),
            px(look::ROWS_RADIUS),
            p.rows,
            content,
        );
    }
    for text in &layout.body {
        fonts.draw(
            &mut image,
            &text.shaped,
            (px(text.at.0), top + px(text.at.1)),
            viewport,
            scroll,
            text.colour,
        );
    }
    let (head_clip, head_top, head_scroll) = if layout.head_scrolls {
        (viewport, top, scroll)
    } else {
        (card, 0, 0)
    };
    if let Some(chip) = layout.count_chip {
        let rect = on_card(chip);
        image.fill_rounded_in(
            Rect::new(rect.x, head_top + rect.y - head_scroll, rect.width, rect.height),
            rect.height / 2,
            p.chip,
            head_clip,
        );
    }
    for text in &layout.head {
        fonts.draw(
            &mut image,
            &text.shaped,
            (px(text.at.0), head_top + px(text.at.1)),
            head_clip,
            head_scroll,
            text.colour,
        );
    }
    if now.max_scroll > 0 {
        let reach = px(look::FADE);
        if now.scroll_y > 0 {
            fade(&mut image, content.x, content.width, viewport.y, reach, true, p.card);
            if !banded && !layout.head_scrolls {
                image.fill(Rect::new(edge, viewport.y, width - 2 * edge, edge), p.divider);
            }
        }
        if !now.at_end {
            fade(
                &mut image,
                content.x,
                content.width,
                viewport.y + viewport.height,
                reach,
                false,
                p.card,
            );
        }
        let track = on_card(thumb_track(layout, now.size.0));
        image.fill_rounded(track, track.width / 2, p.thumb_track);
        let visible = layout.viewport.height.max(1);
        let total = layout.content_height.max(visible);
        let thumb_h = ((i64::from(track.height) * i64::from(visible)) / i64::from(total))
            .clamp(i64::from(px(look::THUMB_MIN)), i64::from(track.height)) as i32;
        let travel = (track.height - thumb_h).max(0);
        let thumb_y =
            track.y + ((i64::from(travel) * i64::from(now.scroll_y)) / i64::from(now.max_scroll.max(1))) as i32;
        image.fill_rounded(
            Rect::new(track.x, thumb_y, track.width, thumb_h),
            track.width / 2,
            p.thumb,
        );
    }

    image.fill(Rect::new(edge, px(layout.foot_top), width - 2 * edge, edge), p.divider);
    let button_radius = px(look::BUTTON_RADIUS);
    if let Some(allow) = &layout.allow {
        let rect = on_card(allow.rect);
        if now.hovered == Some(AskButton::Allow) {
            image.fill_rounded(rect, px(look::ALLOW_RADIUS), p.no_hover);
        }
        draw_texts(fonts, &mut image, &allow.texts, &px, card, None);
        for text in &allow.texts {
            let under = px(text.at.1 + text.size.1 - look::ALLOW_UNDERLINE);
            image.fill(Rect::new(px(text.at.0), under, px(text.size.0), edge), text.colour);
        }
    }
    let no = on_card(layout.no.rect);
    let no_ground = if now.hovered == Some(AskButton::No) {
        p.no_hover
    } else {
        p.no
    };
    image.fill_rounded(no, button_radius, no_ground);
    image.stroke_rounded(no, button_radius, edge, p.no_edge);
    draw_texts(fonts, &mut image, &layout.no.texts, &px, card, None);

    let yes = on_card(layout.yes.rect);
    let ready = now.ready;
    let hovered = now.hovered == Some(AskButton::Yes);
    let (ground, hover, fill, wash, rail, text, key) = if layout.heavy {
        (
            colour::HEAVY_YES,
            colour::HEAVY_YES_HOVER,
            p.heavy_yes_fill,
            p.heavy_yes_wash,
            p.heavy_yes_rail,
            colour::HEAVY_YES_TEXT,
            colour::HEAVY_YES_KEY,
        )
    } else {
        (
            colour::YES,
            colour::YES_HOVER,
            p.yes_fill,
            p.yes_wash,
            p.yes_rail,
            colour::YES_TEXT,
            colour::YES_KEY,
        )
    };
    if ready {
        image.fill_rounded(yes, button_radius, if hovered { hover } else { ground });
        draw_texts(fonts, &mut image, &layout.yes.texts, &px, card, Some((text, key)));
    } else {
        image.fill_rounded(yes, button_radius, wash);
        image.stroke_rounded(yes, button_radius, edge, p.yes_dim_edge);
        let bar = px(look::WAIT_BAR).max(2);
        let foot = Rect::new(yes.x, yes.y + yes.height - bar, yes.width, bar);
        image.fill_rounded_in(yes, button_radius, rail, foot);
        let filled = (yes.width as f32 * now.progress).round() as i32;
        image.fill_rounded_in(yes, button_radius, fill, Rect::new(yes.x, foot.y, filled, bar));
        draw_texts(
            fonts,
            &mut image,
            &layout.yes.texts,
            &px,
            card,
            Some((p.yes_dim_text, p.yes_dim_text)),
        );
    }
    let mut framed = layout.shadow.clone();
    framed.draw(&image, (px(look::SHADOW), px(look::SHADOW)));
    framed
}

/// A soft shadow for a card of `size` pixels, falling `drop` pixels below
/// it, in an image `margin` pixels larger on every side.
fn shadow(size: (i32, i32), margin: i32, drop: i32, radius: i32) -> Image {
    let mut image = Image::new(size.0 + 2 * margin, size.1 + 2 * margin);
    let layers = 12;
    for layer in 0..layers {
        let spread = margin * (layers - layer) / layers;
        image.fill_rounded(
            Rect::new(
                margin - spread,
                margin - spread + drop,
                size.0 + 2 * spread,
                size.1 + 2 * spread - drop,
            ),
            radius + spread,
            colour::SHADOW,
        );
    }
    image
}

fn draw_authority(image: &mut Image, rect: Rect, radius: i32) {
    image.fill_rounded(rect, radius, colour::AMBER);
    let unit = rect.width as f32 / 18.0;
    let at = |x: f32, y: f32, w: f32, h: f32| {
        Rect::new(
            rect.x + (x * unit).round() as i32,
            rect.y + (y * unit).round() as i32,
            (w * unit).round() as i32,
            (h * unit).round() as i32,
        )
    };
    let hole = at(6.0, 3.5, 6.0, 6.0);
    image.fill_rounded(hole, hole.width / 2, colour::KEYHOLE);
    image.fill_rounded(at(7.75, 7.0, 2.5, 7.0), (unit * 0.8).round() as i32, colour::KEYHOLE);
}

/// Draws a button's texts, in their own colours or in `colours`: the
/// word's, then the key's.
fn draw_texts(
    fonts: &mut TrustedFonts,
    image: &mut Image,
    texts: &[CardText],
    px: &dyn Fn(i32) -> i32,
    clip: Rect,
    colours: Option<(u32, u32)>,
) {
    for text in texts {
        let colour = match (colours, text.face) {
            (Some((_, key)), AskFace::Key) => key,
            (Some((word, _)), _) => word,
            (None, _) => text.colour,
        };
        fonts.draw(image, &text.shaped, (px(text.at.0), px(text.at.1)), clip, 0, colour);
    }
}
