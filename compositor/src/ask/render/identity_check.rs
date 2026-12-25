use super::{Answers, AskFace, AskOutputInfo, Foot, Shaper, draw_texts, lay_out_foot, look, placed, shadow};
use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::{
        ask::CardText,
        identity_check::{CheckButton, CheckCard, CheckLook, CheckPlace, CheckStage, CheckWords},
    },
    text::{TrustedFonts, sanitize_for_ask},
};

const ANSWERS: Answers = Answers {
    no: (look::CANCEL_WORD, look::NO_KEY),
    yes: (look::CONTINUE_WORD, look::CONTINUE_KEY),
};

impl State {
    pub(in crate::ask) fn ask_has_fonts(&mut self) -> bool {
        self.asks.fonts().has_fonts()
    }

    pub(in crate::ask) fn identity_check_place(&self) -> Option<CheckPlace> {
        let shown_on = self.asks.identity_check()?.place().map(|place| place.number);
        let AskOutputInfo {
            number,
            origin,
            logical_size,
            scale_120,
            ..
        } = self.whole_output_info(shown_on)?;
        Some(CheckPlace {
            number,
            origin,
            logical_size,
            scale_120,
        })
    }

    pub(in crate::ask) fn draw_identity_check(&mut self, place: Option<CheckPlace>) {
        let serial = self.asks.next_serial();
        let Some(check) = self.asks.identity_check_mut() else {
            return;
        };
        let kept = check.take_shadow(place);
        let (words, tone, look) = (check.words().clone(), check.tone(), check.look());
        let ready = check.may_continue();
        let palette = look::palette(tone);
        let fonts = self.asks.fonts();
        let card = place.map(|place| {
            let mut shaper = Shaper {
                palette,
                fonts,
                scale: f32::from(place.scale_120 as u16) / 120.0,
                machine: Vec::new(),
            };
            let layout = lay_out(&mut shaper, &words, look, place.logical_size);
            let local = Rect::new(
                ((place.logical_size.0 - layout.size.0) / 2).max(0),
                ((place.logical_size.1 - layout.size.1) / 2).max(0),
                layout.size.0,
                layout.size.1,
            );
            let on_desktop = |rect: Rect| {
                Rect::new(
                    place.origin.0 + local.x + rect.x,
                    place.origin.1 + local.y + rect.y,
                    rect.width,
                    rect.height,
                )
            };
            let shadow = kept.unwrap_or_else(|| draw_shadow(layout.size, place.scale_120));
            CheckCard {
                rect_local: local,
                continue_desktop: on_desktop(layout.foot.yes.rect),
                cancel_desktop: on_desktop(layout.foot.no.rect),
                image: draw(fonts, &layout, palette, look, ready, place.scale_120, &shadow),
                shadow,
                serial,
                #[cfg(any(test, feature = "test-support"))]
                texts: layout
                    .texts
                    .iter()
                    .chain(&layout.foot.no.texts)
                    .chain(&layout.foot.yes.texts)
                    .map(|text| {
                        let rect = Rect::new(text.at.0, text.at.1, text.size.0, text.size.1);
                        (text.shaped.text(), on_desktop(rect), text.font_size)
                    })
                    .collect(),
                #[cfg(any(test, feature = "test-support"))]
                dots: layout.dots,
            }
        });
        if let Some(check) = self.asks.identity_check_mut() {
            check.show(place, card);
        }
    }
}

struct Layout {
    size: (i32, i32),
    person: Rect,
    texts: Vec<CardText>,
    well: Option<Rect>,
    field: Rect,
    dots: usize,
    foot_top: i32,
    foot: Foot,
}

#[derive(Clone, Copy)]
struct Fit {
    narrow: bool,
    says: bool,
    sentence: bool,
}

impl Fit {
    fn from_roomiest(narrow: bool) -> [Self; 4] {
        let whole = Self {
            narrow,
            says: true,
            sentence: true,
        };
        let small = Self { narrow: true, ..whole };
        let quiet = Self { says: false, ..small };
        let least = Self {
            sentence: false,
            ..quiet
        };
        [whole, small, quiet, least]
    }
}

fn lay_out(shaper: &mut Shaper, words: &CheckWords, look: CheckLook, region: (i32, i32)) -> Layout {
    let margin = if region.0 < look::NARROW_REGION {
        look::NARROW_MARGIN
    } else {
        look::MARGIN
    };
    let width = look::CARD_WIDTH.min(region.0 - margin * 2).max(1);
    let room = region.1 - look::NARROW_MARGIN * 2;
    let [whole, small, quiet, least] = Fit::from_roomiest(width < look::NARROW_CARD);
    for fit in [whole, small, quiet] {
        let layout = lay_out_at(shaper, words, look, width, fit);
        if layout.size.1 <= room {
            return layout;
        }
    }
    lay_out_at(shaper, words, look, width, least)
}

fn lay_out_at(shaper: &mut Shaper, words: &CheckWords, look: CheckLook, width: i32, fit: Fit) -> Layout {
    let palette = shaper.palette;
    let narrow = fit.narrow;
    let pick = |wide: i32, small: i32| if narrow { small } else { wide };
    let pad = pick(look::PAD, look::NARROW_PAD);
    let gap = pick(look::CHECK_GAP, look::NARROW_CHECK_GAP);
    let inner = (width - pad * 2).max(1);
    let size = pick(look::PERSON_SIZE, look::NARROW_PERSON_SIZE);
    let person = Rect::new(pad, pad, size, size);
    let mut texts = Vec::new();

    let beside = pad + size + look::PERSON_GAP;
    let column = (pad + inner - beside).max(1);
    let title = shaper.text(
        &look::check_title(&words.app),
        AskFace::Title,
        if narrow { look::NARROW_TITLE } else { look::TITLE },
        column,
        palette.title,
    );
    let title_top = pad + ((size - title.size.1) / 2).max(0);
    let mut y = title_top + title.size.1;
    texts.push(placed(title, beside, title_top));
    if fit.sentence {
        y += look::TITLE_GAP;
        let sentence = shaper.text(&words.sentence, AskFace::Words, look::SENTENCE, column, palette.text);
        let height = sentence.size.1;
        texts.push(placed(sentence, beside, y));
        y += height;
    }
    y = y.max(person.y + person.height);

    let mut well = None;
    if let Some(says) = words.says.as_deref().filter(|_| fit.says) {
        y += gap;
        let top = y;
        let rows_pad = pick(look::ROWS_PAD, look::NARROW_ROWS_PAD);
        let line = (inner - rows_pad * 2).max(1);
        y += rows_pad;
        for (text, face, kind, colour) in [
            (look::SAYS_LABEL.to_owned(), AskFace::Label, look::LABEL, palette.muted),
            (cut(says), AskFace::Words, look::WORDS, palette.value),
        ] {
            let text = shaper.text(&text, face, kind, line, colour);
            let height = text.size.1;
            texts.push(placed(text, pad + rows_pad, y));
            y += height;
        }
        y += rows_pad;
        well = Some(Rect::new(pad, top, inner, y - top));
    }

    y += gap;
    let label = shaper.text(
        look::PASSWORD_LABEL,
        AskFace::Label,
        look::LABEL,
        inner,
        palette.asked_for,
    );
    let label_height = label.size.1;
    texts.push(placed(label, pad, y));
    y += label_height + look::FIELD_LABEL_GAP;
    let field = Rect::new(pad, y, inner, pick(look::FIELD_HEIGHT, look::NARROW_FIELD_HEIGHT));
    y += field.height + look::STATUS_GAP;
    if let Some(words) = look::check_status(&words.app, look) {
        let colour = if look.wrong { palette.alert } else { palette.asked_for };
        let status = shaper.text(&words, AskFace::Words, look::STATUS, inner, colour);
        texts.push(placed(status, pad, y));
    }
    let status_height = look::check_statuses(&words.app)
        .iter()
        .map(|status| {
            shaper
                .text(status, AskFace::Words, look::STATUS, inner, palette.asked_for)
                .size
                .1
        })
        .max()
        .unwrap_or(0);
    let foot_top = y + status_height + pick(look::STATUS_BOTTOM, look::NARROW_STATUS_BOTTOM);

    let mut foot = lay_out_foot(shaper, width, pad, narrow, &ANSWERS, false);
    for button in [&mut foot.no, &mut foot.yes] {
        button.rect.y += foot_top;
        for text in &mut button.texts {
            text.at.1 += foot_top;
        }
    }
    let dots_room = (field.width - look::FIELD_PAD * 2 - look::CARET.0).max(0) / look::DOT_STEP;
    Layout {
        size: (width, foot_top + foot.height),
        person,
        texts,
        well,
        field,
        dots: look
            .characters
            .min(look::MAX_DOTS)
            .min(usize::try_from(dots_room).unwrap_or(0)),
        foot_top,
        foot,
    }
}

fn cut(says: &str) -> String {
    let shown = sanitize_for_ask(says);
    if shown.chars().count() <= look::MAX_SAYS {
        return shown;
    }
    let mut kept: String = shown.chars().take(look::MAX_SAYS - 1).collect();
    kept.push('\u{2026}');
    kept
}

fn to_pixels(logical: i32, scale_120: u32) -> i32 {
    ((i64::from(logical) * i64::from(scale_120) + 60) / 120) as i32
}

fn draw_shadow(card: (i32, i32), scale_120: u32) -> Image {
    let px = |logical: i32| to_pixels(logical, scale_120);
    shadow(
        (px(card.0).max(1), px(card.1).max(1)),
        px(look::SHADOW),
        px(look::SHADOW_DROP),
        px(look::CARD_RADIUS),
    )
}

fn draw(
    fonts: &mut TrustedFonts,
    layout: &Layout,
    p: &look::Palette,
    look: CheckLook,
    ready: bool,
    scale_120: u32,
    shadow: &Image,
) -> Image {
    let px = |logical: i32| to_pixels(logical, scale_120);
    let on_card = |rect: Rect| Rect::new(px(rect.x), px(rect.y), px(rect.width), px(rect.height));
    let card = Rect::new(0, 0, px(layout.size.0).max(1), px(layout.size.1).max(1));
    let edge = px(1).max(1);
    let radius = px(look::CARD_RADIUS);
    let mut image = Image::new(card.width, card.height);
    image.fill_rounded(card, radius, p.card);
    image.stroke_rounded(card, radius, edge, p.edge);
    draw_person(&mut image, on_card(layout.person), edge, p);
    if let Some(well) = layout.well {
        image.fill_rounded(on_card(well), px(look::ROWS_RADIUS), p.rows);
    }
    draw_field(&mut image, layout, p, look, &px);
    draw_texts(fonts, &mut image, &layout.texts, &px, card, None);

    image.fill(
        Rect::new(edge, px(layout.foot_top), card.width - 2 * edge, edge),
        p.divider,
    );
    let button_radius = px(look::BUTTON_RADIUS);
    let hovered = |button: CheckButton| look.hovered == Some(button);
    let cancel = on_card(layout.foot.no.rect);
    let ground = if hovered(CheckButton::Cancel) { p.no_hover } else { p.no };
    image.fill_rounded(cancel, button_radius, ground);
    image.stroke_rounded(cancel, button_radius, edge, p.no_edge);
    draw_texts(fonts, &mut image, &layout.foot.no.texts, &px, card, None);
    let (ground, words) = match (ready, hovered(CheckButton::Continue)) {
        (false, _) => (p.chip, p.yes_dim_text),
        (true, false) => (p.title, p.card),
        (true, true) => (p.text, p.card),
    };
    image.fill_rounded(on_card(layout.foot.yes.rect), button_radius, ground);
    let colours = Some((words, words));
    draw_texts(fonts, &mut image, &layout.foot.yes.texts, &px, card, colours);

    let margin = px(look::SHADOW);
    let mut framed = shadow.clone();
    framed.draw(&image, (margin, margin));
    framed
}

fn draw_field(image: &mut Image, layout: &Layout, p: &look::Palette, look: CheckLook, px: &dyn Fn(i32) -> i32) {
    let on_card = |rect: Rect| Rect::new(px(rect.x), px(rect.y), px(rect.width), px(rect.height));
    let radius = px(look::BUTTON_RADIUS);
    let typing = look.stage == CheckStage::Typing;
    let (ring, colour) = match (typing, look.wrong) {
        (false, _) => (look::QUIET_RING, p.no_edge),
        (true, true) => (look::FIELD_RING, p.alert),
        (true, false) => (look::FIELD_RING, p.title),
    };
    let field = on_card(layout.field);
    image.fill_rounded(field, radius, p.rows);
    image.stroke_rounded(field, radius, px(ring).max(1), colour);
    let at = |dots: usize, width: i32, height: i32| {
        on_card(Rect::new(
            layout.field.x + look::FIELD_PAD + look::DOT_STEP * dots as i32,
            layout.field.y + (layout.field.height - height) / 2,
            width,
            height,
        ))
    };
    for dot in 0..layout.dots {
        let dot = at(dot, look::DOT, look::DOT);
        image.fill_rounded(dot, dot.width / 2, p.title);
    }
    if typing {
        image.fill(at(layout.dots, look::CARET.0, look::CARET.1), p.title);
    }
}

fn draw_person(image: &mut Image, mark: Rect, edge: i32, p: &look::Palette) {
    image.fill_rounded(mark, mark.width / 2, p.chip);
    image.stroke_rounded(mark, mark.width / 2, edge, p.no_edge);
    let part = |x: i32, y: i32, width: i32, height: i32| {
        Rect::new(
            mark.x + mark.width * x / 36,
            mark.y + mark.height * y / 36,
            mark.width * width / 36,
            mark.height * height / 36,
        )
    };
    let head = part(13, 8, 10, 10);
    image.fill_rounded(head, head.width / 2, p.asked_for);
    let shoulders = part(9, 20, 18, 18);
    image.fill_rounded_in(shoulders, shoulders.width / 2, p.asked_for, part(9, 20, 18, 8));
}
