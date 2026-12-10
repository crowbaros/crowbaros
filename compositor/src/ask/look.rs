//! The ask card's look, named once: its fixed palette, which no theme
//! changes, its type, and its measures in logical pixels (ADR 0074).

use cosmic_text::Weight;

/// The palette of the card. Every colour is ARGB with straight channels.
pub(crate) mod colour {
    /// What dims a display, or the Agent's surface, behind an ask.
    pub(crate) const SCRIM: u32 = 0xc400_0000;
    /// The card's shadow, at its darkest.
    pub(crate) const SHADOW: u32 = 0x0900_0000;
    /// The card's ground.
    pub(crate) const CARD: u32 = 0xff10_161c;
    /// The card's edge, and the edge of a card that turns asks off.
    pub(crate) const EDGE: u32 = 0xff4b_5668;
    pub(crate) const HEAVY_EDGE: u32 = 0xff80_6a3e;
    /// The authority mark: the line across the head of a one-off act's
    /// card, and the band across the head of an ask that turns asks off.
    pub(crate) const AMBER: u32 = 0xffe8_a838;
    /// The head of a card under the amber band, and the line at its foot.
    pub(crate) const BAND_GROUND: u32 = 0xff33_2d20;
    pub(crate) const BAND_EDGE: u32 = 0xff5a_4a2a;
    /// The title, and the headings of sections and of a batch's acts.
    pub(crate) const TITLE: u32 = 0xfff4_f8fa;
    /// Sentences and lines of words.
    pub(crate) const TEXT: u32 = 0xffdc_e5eb;
    /// A row's label, and keys.
    pub(crate) const MUTED: u32 = 0xffa3_b4c1;
    /// The line beneath the title, and the count of asks waiting, on the
    /// card and over the band.
    pub(crate) const ASKED_FOR: u32 = 0xffd0_dae1;
    pub(crate) const BAND_ASKED_FOR: u32 = 0xffe4_d9c3;
    /// The lines of a section of an ask that turns asks off.
    pub(crate) const SECTION_LINE: u32 = 0xffc5_ced6;
    /// "Let this thread act as root…".
    pub(crate) const ALLOW_TEXT: u32 = 0xffa3_b4c1;
    /// The ground of an act's rows.
    pub(crate) const ROWS: u32 = 0xff0a_0f14;
    /// A row's value.
    pub(crate) const VALUE: u32 = 0xffee_f3f6;
    /// The line above the foot, and under the head while the act scrolls.
    pub(crate) const DIVIDER: u32 = 0xff2a_343f;
    /// The scroll thumb, and the track it runs in.
    pub(crate) const THUMB: u32 = 0xff7d_8d9a;
    pub(crate) const THUMB_TRACK: u32 = 0xff1c_242c;
    /// No; "Let this thread act as root…" takes No's hover alone.
    pub(crate) const NO: u32 = 0xff1c_252e;
    pub(crate) const NO_HOVER: u32 = 0xff26_323d;
    pub(crate) const NO_EDGE: u32 = 0xff3e_4c59;
    pub(crate) const NO_TEXT: u32 = 0xfff4_f8fa;
    pub(crate) const NO_KEY: u32 = 0xffc8_d2da;
    /// The chip the count of asks waiting sits on.
    pub(crate) const CHIP: u32 = 0xff26_323d;
    /// Yes on a one-off act: green, ready.
    pub(crate) const YES: u32 = 0xff1a_7350;
    pub(crate) const YES_HOVER: u32 = 0xff13_5c3e;
    pub(crate) const YES_TEXT: u32 = 0xffff_ffff;
    pub(crate) const YES_KEY: u32 = 0xffcf_eedf;
    /// Yes before the wait ends: a faint wash of its own colour in a faint
    /// outline, with a bar along its foot that fills as the wait runs, green
    /// on a one-off act and amber on an ask that turns asks off.
    pub(crate) const YES_DIM_TEXT: u32 = 0xffb3_bdc8;
    pub(crate) const YES_DIM_EDGE: u32 = 0xff26_2d38;
    pub(crate) const YES_WASH: u32 = 0xff11_221f;
    pub(crate) const HEAVY_YES_WASH: u32 = 0xff2a_271f;
    /// The rail the bar fills along.
    pub(crate) const YES_RAIL: u32 = 0xff1f_3b31;
    pub(crate) const HEAVY_YES_RAIL: u32 = 0xff4a_3e22;
    pub(crate) const YES_FILL: u32 = 0xff2f_bf85;
    /// Yes on an ask that turns asks off: amber, ready.
    pub(crate) const HEAVY_YES: u32 = 0xffe8_a838;
    pub(crate) const HEAVY_YES_HOVER: u32 = 0xfff2_b850;
    pub(crate) const HEAVY_YES_TEXT: u32 = 0xff1a_1206;
    pub(crate) const HEAVY_YES_KEY: u32 = 0xff2a_1e05;
    pub(crate) const HEAVY_YES_FILL: u32 = 0xffe8_a838;
}

/// One role of text on the card: its size and line height in logical
/// pixels, its weight, and its face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Type {
    pub(crate) size: f32,
    pub(crate) line: f32,
    pub(crate) weight: Weight,
    pub(crate) mono: bool,
}

const fn sans(size: f32, line: f32, weight: Weight) -> Type {
    Type {
        size,
        line,
        weight,
        mono: false,
    }
}

pub(crate) const TITLE: Type = sans(20.0, 26.0, Weight::BOLD);
pub(crate) const NARROW_TITLE: Type = sans(16.0, 22.0, Weight::BOLD);
pub(crate) const ASKED_FOR: Type = sans(14.0, 20.0, Weight::NORMAL);
pub(crate) const NARROW_ASKED_FOR: Type = sans(12.0, 16.0, Weight::NORMAL);
/// The count of asks waiting, on its chip.
pub(crate) const COUNT: Type = sans(12.0, 16.0, Weight::SEMIBOLD);
/// The first sentence of an ask that turns asks off.
pub(crate) const LEAD: Type = sans(16.0, 24.0, Weight::NORMAL);
pub(crate) const SENTENCE: Type = sans(14.0, 21.0, Weight::NORMAL);
pub(crate) const HEADING: Type = sans(14.0, 20.0, Weight::SEMIBOLD);
pub(crate) const LABEL: Type = sans(12.0, 19.0, Weight::SEMIBOLD);
pub(crate) const WORDS: Type = sans(14.0, 19.0, Weight::NORMAL);
pub(crate) const MACHINE: Type = Type {
    size: 13.0,
    line: 19.0,
    weight: Weight::NORMAL,
    mono: true,
};
pub(crate) const BUTTON: Type = sans(14.0, 18.0, Weight::SEMIBOLD);
pub(crate) const KEY: Type = sans(12.0, 18.0, Weight::NORMAL);
pub(crate) const ALLOW_TYPE: Type = sans(13.0, 18.0, Weight::NORMAL);

/// The smallest text on the card, in logical pixels (#707's floor).
#[cfg(test)]
pub(crate) const SMALLEST_TEXT: f32 = 12.0;

/// The widest card, and the tallest: past it the act scrolls.
pub(crate) const CARD_WIDTH: i32 = 520;
pub(crate) const CARD_HEIGHT: i32 = 640;
/// Room between the card and the edge of what it dims: the person's ask,
/// and a thread's over the Agent's surface.
pub(crate) const MARGIN: i32 = 24;
pub(crate) const THREAD_MARGIN: i32 = 12;
/// The room around a card in a region narrower than `NARROW_REGION`.
pub(crate) const NARROW_MARGIN: i32 = 8;
pub(crate) const NARROW_REGION: i32 = 300;
pub(crate) const CARD_RADIUS: i32 = 12;
/// The card's side padding, and on a narrow card.
pub(crate) const PAD: i32 = 24;
pub(crate) const NARROW_PAD: i32 = 12;
/// Below this width a card is narrow.
pub(crate) const NARROW_CARD: i32 = 360;
/// The line, and the band, across the head of the card.
pub(crate) const MARK_LINE: i32 = 3;
pub(crate) const MARK_BAND: i32 = 5;
/// Above the title, below the mark, and on a narrow card.
pub(crate) const HEAD_TOP: i32 = 20;
pub(crate) const NARROW_HEAD_TOP: i32 = 10;
/// Between the title and the line beneath it.
pub(crate) const TITLE_GAP: i32 = 4;
/// Below the line beneath the title, before the act, and on a narrow card.
pub(crate) const HEAD_BOTTOM: i32 = 16;
pub(crate) const NARROW_HEAD_BOTTOM: i32 = 8;
/// Above the act, under the band of a card that turns asks off.
pub(crate) const BAND_GAP: i32 = 16;
/// Between the title, the count's chip, and the authority mark.
pub(crate) const COUNT_GAP: i32 = 12;
/// The count's chip: its height, its side padding, and the room above it
/// where it has no room beside the title.
pub(crate) const CHIP_HEIGHT: i32 = 22;
pub(crate) const CHIP_PAD: i32 = 9;
pub(crate) const CHIP_GAP: i32 = 6;
/// Between a sentence and the rows under it.
pub(crate) const SENTENCE_GAP: i32 = 12;
/// Inside the ground of the rows, and on a narrow card.
pub(crate) const ROWS_PAD: i32 = 12;
pub(crate) const NARROW_ROWS_PAD: i32 = 8;
pub(crate) const ROWS_RADIUS: i32 = 8;
/// Between rows.
pub(crate) const ROW_GAP: i32 = 6;
/// Between a label above its value, on a narrow card.
pub(crate) const STACK_GAP: i32 = 2;
/// Between a label's column and its value, and the least width of the
/// labels' column.
pub(crate) const LABEL_GAP: i32 = 16;
pub(crate) const LABEL_COLUMN: i32 = 80;
/// How far a label beside its value sits below the value's top, so the
/// two share a baseline.
pub(crate) const LABEL_DROP: i32 = 1;
/// Below this width of rows, a label stacks above its value.
pub(crate) const ROWS_SIDE_BY_SIDE: i32 = 300;
/// Between the acts of a batch, and between sections.
pub(crate) const GROUP_GAP: i32 = 20;
pub(crate) const SECTION_GAP: i32 = 16;
/// Below a heading.
pub(crate) const HEADING_GAP: i32 = 6;
/// Between the lines of a section.
pub(crate) const LINE_GAP: i32 = 4;
/// From a bullet to its line.
pub(crate) const BULLET_INDENT: i32 = 16;
/// Below the act, inside the part of the card that scrolls, and on a
/// narrow card.
pub(crate) const BODY_BOTTOM: i32 = 20;
pub(crate) const NARROW_BODY_BOTTOM: i32 = 8;
/// The least height of the part of the card that scrolls.
pub(crate) const MIN_BODY: i32 = 48;
/// Around the foot, and on a narrow card.
pub(crate) const FOOT_PAD: i32 = 16;
pub(crate) const NARROW_FOOT_PAD: i32 = 10;
/// Between rows of the foot, and on a narrow card.
pub(crate) const FOOT_GAP: i32 = 10;
pub(crate) const NARROW_FOOT_GAP: i32 = 6;
pub(crate) const BUTTON_HEIGHT: i32 = 36;
/// A button whose key is set under its word, on a narrow card.
pub(crate) const TALL_BUTTON_HEIGHT: i32 = 38;
/// The side padding of a button whose key is under its word.
pub(crate) const TALL_BUTTON_PAD: i32 = 8;
/// The least share of a narrow foot No takes, in hundredths; Yes, with
/// its longer key, takes the rest.
pub(crate) const NARROW_NO_SHARE: i32 = 38;
pub(crate) const BUTTON_RADIUS: i32 = 8;
pub(crate) const BUTTON_PAD: i32 = 16;
/// Between a button's word and its key.
pub(crate) const KEY_GAP: i32 = 8;
/// Between buttons side by side.
pub(crate) const BUTTON_GAP: i32 = 10;
/// "Let this thread act as root…": its height, its side padding, and how
/// far its underline sits above the foot of its line.
pub(crate) const ALLOW_HEIGHT: i32 = 28;
pub(crate) const ALLOW_UNDERLINE: i32 = 1;
pub(crate) const ALLOW_PAD: i32 = 10;
pub(crate) const ALLOW_RADIUS: i32 = 6;
/// How far the fades at the scrolling act's edges reach.
pub(crate) const FADE: i32 = 24;
/// How much of the fade, at the edge, hides what scrolls entirely, so no
/// text meets the line at the edge.
pub(crate) const FADE_SOLID: i32 = 4;
/// The scroll thumb's width.
pub(crate) const THUMB_WIDTH: i32 = 6;
pub(crate) const THUMB_MIN: i32 = 24;

/// The bar along Yes's foot that fills through the half-second wait.
pub(crate) const WAIT_BAR: i32 = 3;
/// The authority mark at the head's right: its size and corner, and the
/// keyhole cut from it.
pub(crate) const MARK_SIZE: i32 = 18;
pub(crate) const MARK_RADIUS: i32 = 5;
/// Around the card, the room its shadow takes, and how far down the shadow
/// falls.
pub(crate) const SHADOW: i32 = crate::model::ask::CARD_SHADOW;
pub(crate) const SHADOW_DROP: i32 = 6;

/// Machine words the asks of Fulcrum's own name in their sentences, set in
/// monospace.
pub(crate) const MACHINE_WORDS: &[&str] = &["sudo"];

/// The words of the foot.
pub(crate) const NO_WORD: &str = "No";
pub(crate) const NO_KEY: &str = "Esc";
pub(crate) const YES_WORD: &str = "Yes";
pub(crate) const YES_KEY: &str = "Ctrl+Alt+Enter";
pub(crate) const ALLOW: &str = "Let this thread act as root\u{2026}";

/// The count of asks waiting behind the one that shows.
pub(crate) fn waiting(count: usize) -> Option<String> {
    (count > 0).then(|| format!("{count} more waiting"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast ratio of two opaque colours.
    fn contrast(a: u32, b: u32) -> f64 {
        let luminance = |argb: u32| {
            let channel = |shift: u32| {
                let c = f64::from((argb >> shift) & 0xff) / 255.0;
                if c <= 0.039_28 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        };
        let (light, dark) = {
            let (x, y) = (luminance(a), luminance(b));
            if x > y { (x, y) } else { (y, x) }
        };
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn every_text_meets_4_5_to_1_and_the_title_and_values_7_to_1_on_their_grounds() {
        use colour::*;
        let at_least = |least: f64, pairs: &[(&str, u32, u32)]| {
            for (what, text, ground) in pairs {
                let ratio = contrast(*text, *ground);
                assert!(ratio >= least, "{what}: {ratio:.2} to 1, under {least}");
            }
        };
        at_least(
            7.0,
            &[
                ("the title", TITLE, CARD),
                ("the title over the band", TITLE, BAND_GROUND),
                ("a value", VALUE, ROWS),
            ],
        );
        at_least(
            4.5,
            &[
                ("a heading", TITLE, CARD),
                ("a sentence", TEXT, CARD),
                ("a sentence over the band", TEXT, BAND_GROUND),
                ("the line beneath the title", MUTED, CARD),
                ("the line beneath the title over the band", MUTED, BAND_GROUND),
                ("a label", MUTED, ROWS),
                ("No", NO_TEXT, NO),
                ("No, hovered", NO_TEXT, NO_HOVER),
                ("No's key", NO_KEY, NO),
                ("No's key, hovered", NO_KEY, NO_HOVER),
                ("Yes", YES_TEXT, YES),
                ("Yes, hovered", YES_TEXT, YES_HOVER),
                ("Yes's key", YES_KEY, YES),
                ("Yes's key, hovered", YES_KEY, YES_HOVER),
                ("Yes, dim", YES_DIM_TEXT, YES_WASH),
                ("the heavier Yes, dim", YES_DIM_TEXT, HEAVY_YES_WASH),
                ("the line beneath the title", ASKED_FOR, CARD),
                ("the count of asks waiting, on its chip", ASKED_FOR, CHIP),
                ("the line beneath the title over the band", BAND_ASKED_FOR, BAND_GROUND),
                ("a line of a section", SECTION_LINE, CARD),
                ("Let this thread act as root…", ALLOW_TEXT, CARD),
                ("Let this thread act as root…, hovered", ALLOW_TEXT, NO_HOVER),
                ("the line beneath the title over the band", MUTED, BAND_GROUND),
                ("the heavier Yes", HEAVY_YES_TEXT, HEAVY_YES),
                ("the heavier Yes, hovered", HEAVY_YES_TEXT, HEAVY_YES_HOVER),
                ("the heavier Yes's key", HEAVY_YES_KEY, HEAVY_YES),
                ("the heavier Yes's key, hovered", HEAVY_YES_KEY, HEAVY_YES_HOVER),
            ],
        );
    }

    #[test]
    fn no_text_on_the_card_is_under_12_logical_pixels() {
        for kind in [
            TITLE,
            NARROW_TITLE,
            ASKED_FOR,
            NARROW_ASKED_FOR,
            COUNT,
            LEAD,
            SENTENCE,
            HEADING,
            LABEL,
            WORDS,
            MACHINE,
            BUTTON,
            KEY,
            ALLOW_TYPE,
        ] {
            assert!(kind.size >= SMALLEST_TEXT, "{kind:?}");
            assert!(kind.line >= kind.size, "{kind:?}");
        }
    }
}
