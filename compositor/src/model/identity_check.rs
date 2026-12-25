use std::time::{Duration, Instant};

use fulcrum_sys::{
    secret::wipe,
    xkb::{Composer, TYPED_ROOM},
};

use crate::{event_loop::TimerId, geometry::Rect, image::Image, model::ask_act::AskTone};

pub(crate) const MAX_PASSWORD_BYTES: usize = 1024;
const LEFT_AFTER_A_KEY: Duration = Duration::from_secs(3);
const LEFT_AT_MOST: Duration = Duration::from_secs(10);

pub(crate) struct Secret {
    bytes: Box<[u8]>,
    length: usize,
}

impl Secret {
    pub(crate) fn with_room(room: usize) -> Self {
        Self {
            bytes: vec![0; room].into_boxed_slice(),
            length: 0,
        }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.length == 0
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> bool {
        let end = self.length + bytes.len();
        let Some(room) = self.bytes.get_mut(self.length..end) else {
            return false;
        };
        room.copy_from_slice(bytes);
        self.length = end;
        true
    }

    fn characters(&self) -> usize {
        self.bytes().iter().filter(|byte| **byte & 0xc0 != 0x80).count()
    }

    fn pop_character(&mut self) {
        let start = self.bytes().iter().rposition(|byte| byte & 0xc0 != 0x80).unwrap_or(0);
        wipe(&mut self.bytes[start..self.length]);
        self.length = start;
    }

    fn clear(&mut self) {
        wipe(&mut self.bytes);
        self.length = 0;
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckWords {
    pub(crate) app: String,
    pub(crate) sentence: String,
    pub(crate) says: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chord {
    Plain,
    Ctrl,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckButton {
    Continue,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckStage {
    Typing,
    Checking,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CheckLook {
    pub(crate) stage: CheckStage,
    pub(crate) wrong: bool,
    pub(crate) caps_lock: bool,
    pub(crate) characters: usize,
    pub(crate) hovered: Option<CheckButton>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CheckPlace {
    pub(crate) number: u64,
    pub(crate) origin: (i32, i32),
    pub(crate) logical_size: (i32, i32),
    pub(crate) scale_120: u32,
}

pub(crate) struct CheckCard {
    pub(crate) rect_local: Rect,
    pub(crate) continue_desktop: Rect,
    pub(crate) cancel_desktop: Rect,
    pub(crate) shadow: Image,
    pub(crate) image: Image,
    pub(crate) serial: u64,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) texts: Vec<(String, Rect, f32)>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) dots: usize,
}

pub(crate) struct IdentityCheck {
    connection: u64,
    words: CheckWords,
    tone: AskTone,
    typed: Secret,
    composer: Option<Composer>,
    look: CheckLook,
    pressed: Option<CheckButton>,
    seen: bool,
    closes_by: Option<Instant>,
    timer: Option<TimerId>,
    place: Option<CheckPlace>,
    card: Option<CheckCard>,
    drawn: Option<CheckLook>,
}

impl IdentityCheck {
    pub(crate) fn new(connection: u64, words: CheckWords, tone: AskTone) -> Self {
        Self {
            connection,
            words,
            tone,
            typed: Secret::with_room(MAX_PASSWORD_BYTES),
            composer: Composer::new(),
            look: CheckLook {
                stage: CheckStage::Typing,
                wrong: false,
                caps_lock: false,
                characters: 0,
                hovered: None,
            },
            pressed: None,
            seen: false,
            closes_by: None,
            timer: None,
            place: None,
            card: None,
            drawn: None,
        }
    }

    pub(crate) fn connection(&self) -> u64 {
        self.connection
    }

    pub(crate) fn words(&self) -> &CheckWords {
        &self.words
    }

    pub(crate) fn tone(&self) -> AskTone {
        self.tone
    }

    pub(crate) fn look(&self) -> CheckLook {
        self.look
    }

    pub(crate) fn waits_for_the_person(&self) -> bool {
        self.look.stage == CheckStage::Typing
    }

    pub(crate) fn was_left(&self) -> bool {
        self.look.stage == CheckStage::Left
    }

    pub(crate) fn leave(&mut self) {
        self.erase_all();
        self.look.stage = CheckStage::Left;
    }

    pub(crate) fn was_seen(&self) -> bool {
        self.seen
    }

    pub(crate) fn set_seen(&mut self) {
        self.seen = true;
    }

    pub(crate) fn shows_that_it_was_left(&mut self, now: Instant) {
        self.closes_by = Some(now + LEFT_AT_MOST);
    }

    pub(crate) fn closes_in(&self, now: Instant) -> Duration {
        self.closes_by.map_or(LEFT_AFTER_A_KEY, |end| {
            end.saturating_duration_since(now).min(LEFT_AFTER_A_KEY)
        })
    }

    pub(crate) fn may_continue(&self) -> bool {
        self.waits_for_the_person() && !self.typed.is_empty()
    }

    pub(crate) fn take_composer(&mut self) -> Option<Composer> {
        self.composer.take()
    }

    pub(crate) fn return_composer(&mut self, composer: Option<Composer>) {
        self.composer = composer;
    }

    pub(crate) fn type_text(&mut self, text: &mut [u8; TYPED_ROOM], length: usize) {
        let is_text = std::str::from_utf8(&text[..length]).is_ok_and(|text| !text.chars().any(char::is_control));
        if length > 0 && is_text && self.waits_for_the_person() && self.typed.push(&text[..length]) {
            self.edited();
        }
        wipe(text);
    }

    pub(crate) fn erase_character(&mut self) {
        self.typed.pop_character();
        self.edited();
    }

    pub(crate) fn erase_all(&mut self) {
        self.typed.clear();
        self.edited();
    }

    fn edited(&mut self) {
        if let Some(composer) = &mut self.composer {
            composer.reset();
        }
        self.look.characters = self.typed.characters();
        self.look.wrong = false;
    }

    pub(crate) fn submit(&mut self) -> Option<Secret> {
        if !self.may_continue() {
            return None;
        }
        let password = std::mem::replace(&mut self.typed, Secret::with_room(MAX_PASSWORD_BYTES));
        self.edited();
        self.look.stage = CheckStage::Checking;
        Some(password)
    }

    pub(crate) fn was_wrong(&mut self) {
        self.look.stage = CheckStage::Typing;
        self.look.wrong = true;
    }

    pub(crate) fn set_caps_lock(&mut self, on: bool) {
        self.look.caps_lock = on;
    }

    pub(crate) fn hidden(&mut self) {
        let wrong = self.look.wrong;
        self.erase_all();
        self.look.wrong = wrong;
        self.look.hovered = None;
        self.pressed = None;
    }

    pub(crate) fn button_at(&self, x: i32, y: i32) -> Option<CheckButton> {
        let card = self.card.as_ref()?;
        if card.continue_desktop.contains(x, y) {
            Some(CheckButton::Continue)
        } else if card.cancel_desktop.contains(x, y) {
            Some(CheckButton::Cancel)
        } else {
            None
        }
    }

    pub(crate) fn hover(&mut self, button: Option<CheckButton>) {
        self.look.hovered = button;
    }

    pub(crate) fn press(&mut self, button: Option<CheckButton>) {
        self.pressed = button;
    }

    pub(crate) fn release(&mut self, button: Option<CheckButton>) -> Option<CheckButton> {
        self.pressed.take().filter(|pressed| Some(*pressed) == button)
    }

    pub(crate) fn timer(&self) -> Option<TimerId> {
        self.timer
    }

    pub(crate) fn replace_timer(&mut self, timer: Option<TimerId>) -> Option<TimerId> {
        std::mem::replace(&mut self.timer, timer)
    }

    pub(crate) fn place(&self) -> Option<CheckPlace> {
        self.place
    }

    pub(crate) fn is_drawn_at(&self, place: Option<CheckPlace>) -> bool {
        self.place == place && self.drawn == Some(self.look)
    }

    pub(crate) fn show(&mut self, place: Option<CheckPlace>, card: Option<CheckCard>) {
        self.place = place;
        self.card = card;
        self.drawn = Some(self.look);
    }

    pub(crate) fn take_shadow(&mut self, place: Option<CheckPlace>) -> Option<Image> {
        self.card.take().filter(|_| self.place == place).map(|card| card.shadow)
    }

    pub(crate) fn card(&self) -> Option<&CheckCard> {
        self.card.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check() -> IdentityCheck {
        let words = CheckWords {
            app: "App".into(),
            sentence: "Sentence.".into(),
            says: None,
        };
        IdentityCheck::new(1, words, AskTone::Dark)
    }

    fn type_character(check: &mut IdentityCheck, character: char) {
        let mut text = [0; TYPED_ROOM];
        let length = character.encode_utf8(&mut text).len();
        check.type_text(&mut text, length);
        assert_eq!(text, [0; TYPED_ROOM]);
    }

    #[test]
    fn the_field_holds_what_was_typed_and_nothing_stays_of_what_was_erased() {
        const CHARACTERS: [char; 8] = ['a', '"', '\\', '\u{e9}', '\u{4e2d}', '\u{1f426}', '\n', '\u{85}'];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as usize % below
        };
        for round in 0..40 {
            let mut check = check();
            let mut expected = String::new();
            for _ in 0..next(1200) {
                match next(if round % 2 == 0 { 12 } else { 400 }) {
                    0 => {
                        check.erase_all();
                        expected.clear();
                    }
                    1 | 2 => {
                        check.erase_character();
                        expected.pop();
                    }
                    _ => {
                        let character = CHARACTERS[next(CHARACTERS.len())];
                        type_character(&mut check, character);
                        if !character.is_control() && expected.len() + character.len_utf8() <= MAX_PASSWORD_BYTES {
                            expected.push(character);
                        }
                    }
                }
                assert_eq!(check.typed.bytes(), expected.as_bytes());
                assert_eq!(check.look().characters, expected.chars().count());
                assert!(check.typed.bytes[expected.len()..].iter().all(|byte| *byte == 0));
            }
            let submitted = check.submit();
            assert_eq!(submitted.is_some(), !expected.is_empty());
            assert_eq!(submitted.as_ref().map_or(&[][..], Secret::bytes), expected.as_bytes());
            assert!(check.typed.bytes.iter().all(|byte| *byte == 0));
            assert_eq!(check.look().characters, 0);
        }
    }

    #[test]
    fn what_a_key_left_in_the_buffer_is_wiped_though_it_typed_nothing() {
        let mut check = check();
        check.was_wrong();
        let mut text = [b'c'; TYPED_ROOM];
        check.type_text(&mut text, 0);
        assert_eq!(text, [0; TYPED_ROOM]);
        assert_eq!((check.look().characters, check.look().wrong), (0, true));
    }

    #[test]
    fn a_left_card_waits_three_seconds_after_a_key_and_ten_in_all() {
        let start = Instant::now();
        for between in (0..=3500).step_by(50).map(Duration::from_millis) {
            let mut check = check();
            check.leave();
            check.shows_that_it_was_left(start);
            let mut key = start;
            while between < check.closes_in(key) && !between.is_zero() {
                key += between;
                assert!(key < start + LEFT_AT_MOST, "{between:?}");
            }
            let closes = key + check.closes_in(key);
            assert!(closes <= start + LEFT_AT_MOST, "{between:?}");
            assert!(
                closes == key + LEFT_AFTER_A_KEY || closes == start + LEFT_AT_MOST,
                "{between:?}"
            );
        }
    }

    #[test]
    fn nothing_is_typed_while_a_password_is_checked() {
        let mut check = check();
        type_character(&mut check, 'a');
        assert!(check.submit().is_some());
        type_character(&mut check, 'b');
        assert_eq!(check.look().characters, 0);
        assert!(check.submit().is_none());
        check.was_wrong();
        assert!(check.look().wrong);
        type_character(&mut check, 'c');
        assert_eq!((check.look().characters, check.look().wrong), (1, false));
    }
}
