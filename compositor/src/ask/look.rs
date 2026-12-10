//! The ask card's look, named once: its fixed palette, which no theme
//! changes, its type, and its measures in logical pixels (ADR 0074).

use cosmic_text::Weight;

/// The palette of the card. Every colour is ARGB with straight channels.
pub(crate) mod colour {
    /// What dims a display, or the Agent's surface, behind an ask.
    pub(crate) const SCRIM: u32 = 0x9e00_0000;
    /// The card's ground.
    pub(crate) const CARD: u32 = 0xff10_161c;
    /// The card's edge.
    pub(crate) const EDGE: u32 = 0xff2c_3843;
    /// The authority mark: the line across the head of a one-off act's
    /// card, and the band across the head of an ask that turns asks off.
    pub(crate) const AMBER: u32 = 0xffe8_a838;
    /// The head of a card under the amber band.
    pub(crate) const BAND_GROUND: u32 = 0xff1f_1a0f;
    /// The title, and the headings of sections and of a batch's acts.
    pub(crate) const TITLE: u32 = 0xfff4_f8fa;
    /// Sentences and lines of words.
    pub(crate) const TEXT: u32 = 0xffdc_e5eb;
    /// The line beneath the title, a row's label, keys, and the hint.
    pub(crate) const MUTED: u32 = 0xffa3_b4c1;
    /// The ground of an act's rows.
    pub(crate) const ROWS: u32 = 0xff0a_0f14;
    /// A row's value.
    pub(crate) const VALUE: u32 = 0xffee_f3f6;
    /// The line above the foot.
    pub(crate) const DIVIDER: u32 = 0xff23_2d37;
    /// The scroll thumb.
    pub(crate) const THUMB: u32 = 0xff5c_6f7f;
    /// No, and "Let this thread act as root…".
    pub(crate) const NO: u32 = 0xff1c_252e;
    pub(crate) const NO_HOVER: u32 = 0xff26_323d;
    pub(crate) const NO_EDGE: u32 = 0xff3e_4c59;
    pub(crate) const NO_TEXT: u32 = 0xfff4_f8fa;
    /// Yes on a one-off act: green, ready.
    pub(crate) const YES: u32 = 0xff1b_7f57;
    pub(crate) const YES_HOVER: u32 = 0xff20_9365;
    pub(crate) const YES_TEXT: u32 = 0xffff_ffff;
    pub(crate) const YES_KEY: u32 = 0xffcf_eedf;
    /// Yes on a one-off act before the wait ends: dim, filling as it runs.
    pub(crate) const YES_DIM: u32 = 0xff16_2620;
    pub(crate) const YES_FILL: u32 = 0xff1f_4a38;
    pub(crate) const YES_DIM_TEXT: u32 = 0xffa9_c4b7;
    /// Yes on an ask that turns asks off: amber, ready.
    pub(crate) const HEAVY_YES: u32 = 0xffe8_a838;
    pub(crate) const HEAVY_YES_HOVER: u32 = 0xfff2_b850;
    pub(crate) const HEAVY_YES_TEXT: u32 = 0xff1a_1206;
    pub(crate) const HEAVY_YES_KEY: u32 = 0xff4a_3610;
    /// Yes on an ask that turns asks off before the wait ends.
    pub(crate) const HEAVY_YES_DIM: u32 = 0xff2a_2212;
    pub(crate) const HEAVY_YES_FILL: u32 = 0xff5a_4518;
    pub(crate) const HEAVY_YES_DIM_TEXT: u32 = 0xffd8_c49a;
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
pub(crate) const ASKED_FOR: Type = sans(13.0, 18.0, Weight::NORMAL);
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
pub(crate) const HINT_TYPE: Type = sans(12.0, 16.0, Weight::NORMAL);
pub(crate) const ALLOW_TYPE: Type = sans(13.0, 18.0, Weight::SEMIBOLD);

/// The smallest text on the card, in logical pixels (#707's floor).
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
pub(crate) const MARK_BAND: i32 = 6;
/// Above the title, below the mark.
pub(crate) const HEAD_TOP: i32 = 20;
/// Between the title and the line beneath it.
pub(crate) const TITLE_GAP: i32 = 4;
/// Below the line beneath the title, before the act.
pub(crate) const HEAD_BOTTOM: i32 = 16;
/// Between the line beneath the title and the count of asks waiting.
pub(crate) const COUNT_GAP: i32 = 12;
/// Between a sentence and the rows under it.
pub(crate) const SENTENCE_GAP: i32 = 12;
/// Inside the ground of the rows.
pub(crate) const ROWS_PAD: i32 = 12;
pub(crate) const ROWS_RADIUS: i32 = 8;
/// Between rows.
pub(crate) const ROW_GAP: i32 = 6;
/// Between a label above its value, on a narrow card.
pub(crate) const STACK_GAP: i32 = 2;
/// Between a label's column and its value.
pub(crate) const LABEL_GAP: i32 = 16;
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
/// Below the act, inside the part of the card that scrolls.
pub(crate) const BODY_BOTTOM: i32 = 20;
/// The least height of the part of the card that scrolls.
pub(crate) const MIN_BODY: i32 = 48;
/// Around the foot.
pub(crate) const FOOT_PAD: i32 = 16;
/// Between the hint and the buttons, and between rows of buttons.
pub(crate) const FOOT_GAP: i32 = 10;
pub(crate) const BUTTON_HEIGHT: i32 = 36;
/// A button whose key is set under its word, on a narrow card.
pub(crate) const TALL_BUTTON_HEIGHT: i32 = 48;
/// The side padding of a button whose key is under its word.
pub(crate) const TALL_BUTTON_PAD: i32 = 12;
pub(crate) const BUTTON_RADIUS: i32 = 8;
pub(crate) const BUTTON_PAD: i32 = 16;
/// Between a button's word and its key.
pub(crate) const KEY_GAP: i32 = 8;
/// Between buttons side by side.
pub(crate) const BUTTON_GAP: i32 = 10;
/// The scroll thumb's width, and its room from the card's edge.
pub(crate) const THUMB_WIDTH: i32 = 4;
pub(crate) const THUMB_INSET: i32 = 6;
pub(crate) const THUMB_MIN: i32 = 24;

/// The words of the foot.
pub(crate) const NO_WORD: &str = "No";
pub(crate) const NO_KEY: &str = "Esc";
pub(crate) const YES_WORD: &str = "Yes";
pub(crate) const YES_KEY: &str = "Ctrl+Alt+Enter";
pub(crate) const HINT: &str = "Scroll to the end to answer.";
pub(crate) const ALLOW: &str = "Let this thread act as root\u{2026}";

/// The count of asks waiting behind the one that shows.
pub(crate) fn waiting(count: usize) -> Option<String> {
    (count > 0).then(|| format!("{count} more waiting"))
}
