use crate::model::{
    ask_act::AskTone,
    identity_check::{CheckLook, CheckStage},
};
use cosmic_text::Weight;

pub(super) fn palette(tone: AskTone) -> &'static Palette {
    match tone {
        AskTone::Dark => &DARK,
        AskTone::Light => &LIGHT,
        AskTone::Neutral => &NEUTRAL,
    }
}

pub(super) mod colour {
    pub(crate) const SCRIM: u32 = 0xc400_0000;
    pub(crate) const SHADOW: u32 = 0x0900_0000;
    pub(crate) const AMBER: u32 = 0xffe8_a838;
    pub(crate) const KEYHOLE: u32 = 0xff33_2d20;
    pub(crate) const YES: u32 = 0xff1a_7350;
    pub(crate) const YES_HOVER: u32 = 0xff13_5c3e;
    pub(crate) const YES_TEXT: u32 = 0xffff_ffff;
    pub(crate) const YES_KEY: u32 = 0xffcf_eedf;
    pub(crate) const HEAVY_YES: u32 = 0xffe8_a838;
    pub(crate) const HEAVY_YES_HOVER: u32 = 0xfff2_b850;
    pub(crate) const HEAVY_YES_TEXT: u32 = 0xff1a_1206;
    pub(crate) const HEAVY_YES_KEY: u32 = 0xff2a_1e05;
}

pub(super) struct Palette {
    pub(super) card: u32,
    pub(super) edge: u32,
    pub(super) heavy_edge: u32,
    pub(super) mark_edge: u32,
    pub(super) band_ground: u32,
    pub(super) band_edge: u32,
    pub(super) title: u32,
    pub(super) text: u32,
    pub(super) muted: u32,
    pub(super) asked_for: u32,
    pub(super) band_asked_for: u32,
    pub(super) section_line: u32,
    pub(super) allow_text: u32,
    pub(super) rows: u32,
    pub(super) value: u32,
    pub(super) divider: u32,
    pub(super) thumb: u32,
    pub(super) thumb_track: u32,
    pub(super) no: u32,
    pub(super) no_hover: u32,
    pub(super) no_edge: u32,
    pub(super) no_text: u32,
    pub(super) no_key: u32,
    pub(super) chip: u32,
    pub(super) yes_dim_text: u32,
    pub(super) yes_dim_edge: u32,
    pub(super) yes_wash: u32,
    pub(super) heavy_yes_wash: u32,
    pub(super) yes_rail: u32,
    pub(super) heavy_yes_rail: u32,
    pub(super) yes_fill: u32,
    pub(super) heavy_yes_fill: u32,
    pub(super) alert: u32,
}

pub(super) const DARK: Palette = Palette {
    card: 0xff10_161c,
    edge: 0xff4b_5668,
    heavy_edge: 0xff80_6a3e,
    mark_edge: colour::AMBER,
    band_ground: 0xff33_2d20,
    band_edge: 0xff5a_4a2a,
    title: 0xfff4_f8fa,
    text: 0xffdc_e5eb,
    muted: 0xffa3_b4c1,
    asked_for: 0xffd0_dae1,
    band_asked_for: 0xffe4_d9c3,
    section_line: 0xffc5_ced6,
    allow_text: 0xffa3_b4c1,
    rows: 0xff0a_0f14,
    value: 0xffee_f3f6,
    divider: 0xff2a_343f,
    thumb: 0xff7d_8d9a,
    thumb_track: 0xff1c_242c,
    no: 0xff1c_252e,
    no_hover: 0xff26_323d,
    no_edge: 0xff3e_4c59,
    no_text: 0xfff4_f8fa,
    no_key: 0xffc8_d2da,
    chip: 0xff26_323d,
    yes_dim_text: 0xffb3_bdc8,
    yes_dim_edge: 0xff26_2d38,
    yes_wash: 0xff11_221f,
    heavy_yes_wash: 0xff2a_271f,
    yes_rail: 0xff1f_3b31,
    heavy_yes_rail: 0xff4a_3e22,
    yes_fill: 0xff2f_bf85,
    heavy_yes_fill: 0xffe8_a838,
    alert: 0xffff_8a80,
};

const LIGHT: Palette = Palette {
    card: 0xfff7_f8fb,
    edge: 0xff85_8e9b,
    heavy_edge: 0xff93_6c30,
    mark_edge: 0xff93_6c30,
    band_ground: 0xffff_f0d2,
    band_edge: 0xffe2_c891,
    title: 0xff17_1d28,
    text: 0xff25_3041,
    muted: 0xff4d_5868,
    asked_for: 0xff39_4555,
    band_asked_for: 0xff59_4424,
    section_line: 0xff37_4151,
    allow_text: 0xff37_4151,
    rows: 0xffe9_edf4,
    value: 0xff19_2231,
    divider: 0xffd9_dfe8,
    thumb: 0xff65_7082,
    thumb_track: 0xffdd_e2ea,
    no: 0xffe6_ebf1,
    no_hover: 0xffd6_dde7,
    no_edge: 0xffbd_c6d3,
    no_text: 0xff17_202e,
    no_key: 0xff44_5165,
    chip: 0xffe2_e7ed,
    yes_dim_text: 0xff4b_5461,
    yes_dim_edge: 0xffc9_d1d8,
    yes_wash: 0xffe1_eee7,
    heavy_yes_wash: 0xfffc_f1db,
    yes_rail: 0xffa9_c8b9,
    heavy_yes_rail: 0xffda_c18a,
    yes_fill: 0xff1a_7350,
    heavy_yes_fill: 0xff97_5e0b,
    alert: 0xffb3_261e,
};

const NEUTRAL: Palette = Palette {
    card: 0xff1c_1c1c,
    edge: 0xff58_5858,
    title: 0xfff6_f6f6,
    text: 0xffe4_e4e4,
    muted: 0xffb9_b9b9,
    asked_for: 0xffd7_d7d7,
    section_line: 0xffd3_d3d3,
    allow_text: 0xffb9_b9b9,
    rows: 0xff12_1212,
    value: 0xfff3_f3f3,
    divider: 0xff34_3434,
    thumb: 0xff92_9292,
    thumb_track: 0xff29_2929,
    no: 0xff30_3030,
    no_hover: 0xff38_3838,
    no_edge: 0xff5d_5d5d,
    no_text: 0xfff6_f6f6,
    no_key: 0xffd5_d5d5,
    chip: 0xff33_3333,
    yes_dim_text: 0xffc1_c1c1,
    yes_dim_edge: 0xff36_3636,
    yes_wash: 0xff19_2821,
    ..DARK
};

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

pub(crate) const PERSON_SIZE: i32 = 36;
pub(crate) const NARROW_PERSON_SIZE: i32 = 28;
pub(crate) const PERSON_GAP: i32 = 14;
pub(crate) const CHECK_GAP: i32 = 16;
pub(crate) const NARROW_CHECK_GAP: i32 = 8;
pub(crate) const FIELD_LABEL_GAP: i32 = 4;
pub(crate) const FIELD_HEIGHT: i32 = 40;
pub(crate) const NARROW_FIELD_HEIGHT: i32 = 32;
pub(crate) const FIELD_PAD: i32 = 12;
pub(crate) const FIELD_RING: i32 = 2;
pub(crate) const QUIET_RING: i32 = 1;
pub(crate) const DOT: i32 = 8;
pub(crate) const DOT_STEP: i32 = 14;
pub(crate) const MAX_DOTS: usize = 22;
pub(crate) const CARET: (i32, i32) = (2, 20);
pub(crate) const STATUS: Type = sans(12.0, 18.0, Weight::SEMIBOLD);
pub(crate) const STATUS_GAP: i32 = 6;
pub(crate) const STATUS_BOTTOM: i32 = 10;
pub(crate) const NARROW_STATUS_BOTTOM: i32 = 4;
pub(crate) const MAX_SAYS: usize = 160;

pub(crate) const SAYS_LABEL: &str = "The request says";
pub(crate) const PASSWORD_LABEL: &str = "Your CrowbarOS password";
pub(crate) const CANCEL_WORD: &str = "Cancel";
pub(crate) const CONTINUE_WORD: &str = "Continue";
pub(crate) const CONTINUE_KEY: &str = "Enter";

pub(crate) fn check_title(app: &str) -> String {
    format!("{app} wants to check that it\u{2019}s you")
}

pub(crate) fn check_status(app: &str, look: CheckLook) -> Option<String> {
    let words = match look {
        CheckLook {
            stage: CheckStage::Left,
            ..
        } => return Some(format!("{app} stopped asking.")),
        CheckLook {
            stage: CheckStage::Checking,
            ..
        } => "Checking\u{2026}",
        CheckLook {
            wrong: true,
            caps_lock: true,
            ..
        } => "Wrong password. Caps Lock is on.",
        CheckLook { wrong: true, .. } => "Wrong password. Try again.",
        CheckLook { caps_lock: true, .. } => "Caps Lock is on.",
        _ => return None,
    };
    Some(words.to_owned())
}

pub(crate) fn check_statuses(app: &str) -> Vec<String> {
    let mut all = Vec::new();
    for stage in [CheckStage::Typing, CheckStage::Checking, CheckStage::Left] {
        for (wrong, caps_lock) in [(false, false), (true, false), (false, true), (true, true)] {
            let look = CheckLook {
                stage,
                wrong,
                caps_lock,
                characters: 0,
                hovered: None,
            };
            all.extend(check_status(app, look));
        }
    }
    all.dedup();
    all
}

/// The count of asks waiting behind the one that shows.
pub(crate) fn waiting(count: usize) -> Option<String> {
    (count > 0).then(|| format!("{count} more waiting"))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::image::contrast;

    #[test]
    fn every_text_meets_4_5_to_1_and_the_title_and_values_7_to_1_on_their_grounds() {
        use colour::*;
        let at_least = |least: f64, pairs: &[(&str, u32, u32)]| {
            for (what, text, ground) in pairs {
                let ratio = contrast(*text, *ground);
                assert!(ratio >= least, "{what}: {ratio:.2} to 1, under {least}");
            }
        };
        for p in [&DARK, &LIGHT, &NEUTRAL] {
            at_least(
                7.0,
                &[
                    ("the title", p.title, p.card),
                    ("the title over the band", p.title, p.band_ground),
                    ("a value", p.value, p.rows),
                ],
            );
            at_least(
                4.5,
                &[
                    ("a heading", p.title, p.card),
                    ("a sentence", p.text, p.card),
                    ("a sentence over the band", p.text, p.band_ground),
                    ("the line beneath the title", p.muted, p.card),
                    ("the line beneath the title over the band", p.muted, p.band_ground),
                    ("a label", p.muted, p.rows),
                    ("No", p.no_text, p.no),
                    ("No, hovered", p.no_text, p.no_hover),
                    ("No's key", p.no_key, p.no),
                    ("No's key, hovered", p.no_key, p.no_hover),
                    ("Yes", YES_TEXT, YES),
                    ("Yes, hovered", YES_TEXT, YES_HOVER),
                    ("Yes's key", YES_KEY, YES),
                    ("Yes's key, hovered", YES_KEY, YES_HOVER),
                    ("Yes, dim", p.yes_dim_text, p.yes_wash),
                    ("the heavier Yes, dim", p.yes_dim_text, p.heavy_yes_wash),
                    ("the line beneath the title", p.asked_for, p.card),
                    ("the count of asks waiting, on its chip", p.asked_for, p.chip),
                    (
                        "the line beneath the title over the band",
                        p.band_asked_for,
                        p.band_ground,
                    ),
                    ("a line of a section", p.section_line, p.card),
                    ("Let this thread act as root…", p.allow_text, p.card),
                    ("Let this thread act as root…, hovered", p.allow_text, p.no_hover),
                    ("the line beneath the title on a short card", p.band_asked_for, p.card),
                    ("what went wrong with a password", p.alert, p.card),
                    ("Continue", p.card, p.title),
                    ("Continue, hovered", p.card, p.text),
                    ("Continue, dim", p.yes_dim_text, p.chip),
                    ("the heavier Yes", HEAVY_YES_TEXT, HEAVY_YES),
                    ("the heavier Yes, hovered", HEAVY_YES_TEXT, HEAVY_YES_HOVER),
                    ("the heavier Yes's key", HEAVY_YES_KEY, HEAVY_YES),
                    ("the heavier Yes's key, hovered", HEAVY_YES_KEY, HEAVY_YES_HOVER),
                ],
            );
            at_least(
                3.0,
                &[
                    ("scroll thumb", p.thumb, p.thumb_track),
                    ("the password's field", p.title, p.card),
                    ("the password's dots", p.title, p.rows),
                    ("the person mark", p.asked_for, p.chip),
                    ("keyhole", KEYHOLE, AMBER),
                    ("authority mark", p.mark_edge, p.card),
                    ("authority mark over the band", p.mark_edge, p.band_ground),
                    ("wait bar", p.yes_fill, p.yes_rail),
                    ("the heavier wait bar", p.heavy_yes_fill, p.heavy_yes_rail),
                ],
            );
        }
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
            STATUS,
        ] {
            assert!(kind.size >= SMALLEST_TEXT, "{kind:?}");
            assert!(kind.line >= kind.size, "{kind:?}");
        }
    }
}
