use std::time::{Duration, Instant};

use fulcrum_sys::xkb::TYPED_ROOM;

#[cfg(any(test, feature = "test-support"))]
use crate::geometry::Rect;
use crate::{
    State,
    event_loop::TimerKey,
    log,
    model::identity_check::{CheckButton, CheckWords, Chord, IdentityCheck, MAX_PASSWORD_BYTES, Secret},
    seat::{ENTER, KEY_ESC},
};

const KEY_BACKSPACE: u32 = 14;
const REPLY_START: &[u8] = br#"{"reply":"password","password":""#;
const REPLY_END: &[u8] = br#""}"#;

impl State {
    pub(crate) fn open_identity_check(&mut self, connection: u64, words: CheckWords) -> Result<(), String> {
        if self.locked() {
            return Err("the desktop is locked".into());
        }
        if self.identity_check().is_some_and(|check| !check.was_left()) {
            return Err("another identity check is open".into());
        }
        if !self.ask_has_fonts() {
            return Err("no root-owned system font could be loaded".into());
        }
        log::info!("identity check opened id={connection}");
        self.set_identity_check_timer(None);
        self.set_identity_check(IdentityCheck::new(connection, words, self.ask_tone()));
        if self.identity_check_shows() {
            self.input_taken_by_ask();
        }
        Ok(())
    }

    pub(crate) fn identity_check_was_wrong(&mut self, connection: u64) -> Result<(), String> {
        let check = self
            .identity_check_mut()
            .filter(|check| check.connection() == connection && !check.waits_for_the_person())
            .ok_or("no password is being checked")?;
        check.was_wrong();
        Ok(())
    }

    pub(crate) fn identity_check_passed(&mut self, connection: u64) -> Result<(), String> {
        self.identity_check()
            .filter(|check| check.connection() == connection && !check.waits_for_the_person())
            .ok_or("no password is being checked")?;
        self.end_identity_check("passed");
        Ok(())
    }

    fn end_identity_check(&mut self, how: &str) {
        let showed = self.identity_check_shows();
        let Some(mut check) = self.take_identity_check() else {
            return;
        };
        log::info!("identity check {how} id={}", check.connection());
        if let Some(timer) = check.replace_timer(None) {
            self.cancel_timer(timer);
        }
        if showed {
            self.refresh_keyboard_focus();
            self.refresh_pointer_focus();
        }
        self.queue_redraw_all();
    }

    pub(super) fn cancel_identity_check(&mut self, how: &str) {
        let Some(check) = self.identity_check() else {
            return;
        };
        if !check.was_left() {
            self.answer_authority(check.connection(), r#"{"reply":"cancelled"}"#);
        }
        self.end_identity_check(how);
    }

    fn submit_password(&mut self) {
        let Some(check) = self.identity_check_mut() else {
            return;
        };
        let connection = check.connection();
        if let Some(password) = check.submit() {
            self.answer_authority_in_secret(connection, password_reply(&password).bytes());
        }
    }

    pub(crate) fn identity_check_key(&mut self, key: u32, chord: Chord) {
        if self.identity_check().is_some_and(IdentityCheck::was_left) {
            if key == KEY_ESC || ENTER.contains(&key) {
                self.end_identity_check("closed by the person");
            } else {
                self.close_left_identity_check_later();
            }
            return;
        }
        match (key, chord) {
            (KEY_ESC, _) => self.cancel_identity_check("cancelled"),
            _ if !self.identity_check_is_seen() => {}
            (KEY_BACKSPACE, Chord::Ctrl) => self.erase_from_identity_check(IdentityCheck::erase_all),
            (KEY_BACKSPACE, Chord::Plain) => {
                self.erase_from_identity_check(IdentityCheck::erase_character);
                let delay = self.input_config().repeat_delay;
                self.repeat_erasing_in(Duration::from_millis(u64::try_from(delay).unwrap_or(0)));
            }
            (enter, Chord::Plain) if ENTER.contains(&enter) => self.submit_password(),
            (_, Chord::Plain) => self.type_into_identity_check(key),
            _ => {}
        }
    }

    fn type_into_identity_check(&mut self, key: u32) {
        let Some(mut composer) = self.identity_check_mut().map(IdentityCheck::take_composer) else {
            return;
        };
        let mut text = [0; TYPED_ROOM];
        let length = self.key_types(key, composer.as_mut(), &mut text);
        if let Some(check) = self.identity_check_mut() {
            check.return_composer(composer);
            check.type_text(&mut text, length);
        }
    }

    fn erase_from_identity_check(&mut self, erase: fn(&mut IdentityCheck)) {
        if let Some(check) = self.identity_check_mut()
            && check.waits_for_the_person()
        {
            erase(check);
        }
    }

    fn repeat_erasing_in(&mut self, wait: Duration) {
        let repeats = self.input_config().repeat_rate > 0;
        self.set_identity_check_timer(repeats.then_some((wait, TimerKey::IdentityCheckRepeat)));
    }

    fn set_identity_check_timer(&mut self, timer: Option<(Duration, TimerKey)>) {
        let timer = timer.map(|(wait, key)| self.set_timer(Instant::now() + wait, key));
        let before = match self.identity_check_mut() {
            Some(check) => check.replace_timer(timer),
            None => timer,
        };
        if let Some(before) = before {
            self.cancel_timer(before);
        }
    }

    fn identity_check_timer_ran_out(&mut self) -> bool {
        let Some(timer) = self.identity_check().and_then(IdentityCheck::timer) else {
            return false;
        };
        if self.timer_is_set(timer) {
            return false;
        }
        if let Some(check) = self.identity_check_mut() {
            check.replace_timer(None);
        }
        true
    }

    pub(crate) fn identity_check_repeats(&mut self) {
        if !self.identity_check_timer_ran_out() || !self.identity_check_shows() || !self.key_withheld(KEY_BACKSPACE) {
            return;
        }
        self.erase_from_identity_check(IdentityCheck::erase_character);
        let rate = u64::try_from(self.input_config().repeat_rate).unwrap_or(1).max(1);
        self.repeat_erasing_in(Duration::from_millis(1000 / rate));
    }

    pub(super) fn left_identity_check_shows(&mut self) {
        if let Some(check) = self.identity_check_mut().filter(|check| check.was_left()) {
            check.shows_that_it_was_left(Instant::now());
            self.close_left_identity_check_later();
        }
    }

    fn close_left_identity_check_later(&mut self) {
        if let Some(check) = self.identity_check() {
            let wait = check.closes_in(Instant::now());
            self.set_identity_check_timer(Some((wait, TimerKey::IdentityCheckLeft)));
        }
    }

    pub(crate) fn identity_check_left_long_enough(&mut self) {
        if self.identity_check_timer_ran_out() && self.identity_check_shows() {
            self.end_identity_check("closed");
        }
    }

    pub(super) fn identity_check_pointer_motion(&mut self) {
        let hovered = self.identity_check_button_under_pointer();
        if let Some(check) = self.identity_check_mut() {
            check.hover(hovered);
        }
    }

    pub(super) fn identity_check_pointer_button(&mut self, pressed: bool) {
        let button = self.identity_check_button_under_pointer();
        let Some(check) = self.identity_check_mut() else {
            return;
        };
        if pressed {
            check.press(button);
            return;
        }
        match check.release(button) {
            Some(CheckButton::Continue) => self.submit_password(),
            Some(CheckButton::Cancel) => self.cancel_identity_check("cancelled"),
            None => {}
        }
    }

    fn identity_check_button_under_pointer(&self) -> Option<CheckButton> {
        if !self.identity_check_is_seen() {
            return None;
        }
        let (x, y) = self.pointer_at();
        self.identity_check()?.button_at(x.floor() as i32, y.floor() as i32)
    }

    pub(crate) fn identity_check_track(&mut self) {
        let Some(check) = self.identity_check() else {
            return;
        };
        if !check.was_left() && !self.authority_connected(check.connection()) {
            log::info!("identity check left by the unlock helper id={}", check.connection());
            if !check.was_seen() {
                self.end_identity_check("left before it was seen");
                return;
            }
            if let Some(check) = self.identity_check_mut() {
                check.leave();
            }
            self.left_identity_check_shows();
        }
        let caps_lock = self.caps_lock();
        let place = self.identity_check_place();
        if let Some(check) = self.identity_check_mut() {
            check.set_caps_lock(caps_lock);
            if place.is_none() {
                check.hidden();
            }
            if !check.is_drawn_at(place) {
                self.draw_identity_check(place);
                self.queue_redraw_all();
            }
        }
        if self.identity_check_is_seen()
            && let Some(check) = self.identity_check_mut()
        {
            check.set_seen();
        }
    }
}

/// An identity check's card as it shows, for tests.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct IdentityCheckTestState {
    /// Whether the card shows now, with no ask in front of it.
    pub shows: bool,
    /// Every text on the card, where it is on the desktop, and its type size
    /// in logical pixels.
    pub texts: Vec<(String, Rect, f32)>,
    /// How many dots the field shows.
    pub dots: usize,
    pub card_rect: Rect,
    pub continue_rect: Rect,
    pub cancel_rect: Rect,
}

#[cfg(any(test, feature = "test-support"))]
impl State {
    /// The identity check that is open, once its card is drawn.
    #[doc(hidden)]
    pub fn identity_check_for_tests(&self) -> Option<IdentityCheckTestState> {
        let check = self.identity_check()?;
        let (card, place) = (check.card()?, check.place()?);
        let local = card.rect_local;
        Some(IdentityCheckTestState {
            shows: self.identity_check_shows(),
            texts: card.texts.clone(),
            dots: card.dots,
            card_rect: Rect::new(
                place.origin.0 + local.x,
                place.origin.1 + local.y,
                local.width,
                local.height,
            ),
            continue_rect: card.continue_desktop,
            cancel_rect: card.cancel_desktop,
        })
    }
}

fn password_reply(password: &Secret) -> Secret {
    let mut reply = Secret::with_room(REPLY_START.len() + 2 * MAX_PASSWORD_BYTES + REPLY_END.len());
    reply.push(REPLY_START);
    for byte in password.bytes() {
        if matches!(byte, b'"' | b'\\') {
            reply.push(b"\\");
        }
        reply.push(&[*byte]);
    }
    reply.push(REPLY_END);
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        control::MAX_FRAME,
        json::{Value, parse_object},
    };

    #[test]
    fn any_password_reaches_the_unlock_helper_as_it_was_typed_and_fits_a_frame() {
        for typed in [
            "crowbar".to_string(),
            r#"a "quoted" \ word\"#.to_string(),
            "\u{e9}\u{4e2d}\u{1f426}".to_string(),
            "\"".repeat(MAX_PASSWORD_BYTES),
        ] {
            let mut password = Secret::with_room(MAX_PASSWORD_BYTES);
            assert!(password.push(typed.as_bytes()));
            let reply = password_reply(&password);
            assert!(reply.bytes().len() <= MAX_FRAME, "{}", reply.bytes().len());
            let read = parse_object(std::str::from_utf8(reply.bytes()).unwrap()).unwrap();
            assert_eq!(read["password"], Value::String(typed));
            assert_eq!(read["reply"], Value::String("password".into()));
        }
    }
}
