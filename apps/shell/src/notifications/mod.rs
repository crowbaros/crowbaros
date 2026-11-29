// SPDX-License-Identifier: MIT
//! An app's notifications, drawn by the shell (ADR 0041).
//!
//! The person's notification service (`base/notify`) owns the notification
//! name on their session bus and connects to a socket here that only the
//! person's account may reach. It sends each notification as a frame
//! ([`crowbar_ipc::notifications`]); the shell draws it as a plain-text card
//! at the top right, under the bar, and answers when the card goes away.
//!
//! A card is never an ask: it has no buttons and no actions, takes no
//! keyboard, and a click only dismisses it. At most three are shown. Nothing
//! is shown while the desktop is locked, what arrives then is dropped, and
//! nothing is kept.

mod link;
mod view;

pub use link::{Link, start_from_env};
pub use view::{CardsView, Place, close_all, connection_ended, dismiss, follow_agent, receive};

use crowbar_ipc::notifications::{MAX_APP_NAME, MAX_BODY, MAX_SUMMARY, Urgency, clamp_timeout, clean_text};
use std::time::Duration;

/// The most cards shown at once.
pub const MAX_CARDS: usize = 3;

/// One card the shell shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    /// How long it stays, or `None` until it is clicked.
    pub timeout: Option<Duration>,
    /// Which showing of this card it is, so a timer from an earlier one
    /// closes nothing.
    pub seq: u64,
}

/// What [`Cards::show`] did: the card's showing, how long it stays, and the
/// cards it pushed out.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub seq: u64,
    pub timeout: Option<Duration>,
    pub pushed_out: Vec<u32>,
}

/// The cards shown, newest first.
#[derive(Debug, Default)]
pub struct Cards {
    shown: Vec<Card>,
    seq: u64,
}

impl Cards {
    pub fn shown(&self) -> &[Card] {
        &self.shown
    }

    /// Shows a card, or replaces the one with its ID where it stands. The
    /// text is bounded and cleaned again, and the timeout clamped, whatever
    /// the service sent. A fourth card pushes out the oldest that is not
    /// critical, or the oldest of all when all are.
    pub fn show(
        &mut self,
        id: u32,
        app: &str,
        summary: &str,
        body: &str,
        urgency: Urgency,
        timeout_ms: Option<u64>,
    ) -> Shown {
        self.seq = self.seq.wrapping_add(1);
        let timeout = clamp_timeout(urgency, timeout_ms);
        let card = Card {
            id,
            app: clean_text(app, MAX_APP_NAME, false),
            summary: clean_text(summary, MAX_SUMMARY, false),
            body: clean_text(body, MAX_BODY, true),
            urgency,
            timeout,
            seq: self.seq,
        };
        let mut pushed_out = Vec::new();
        if let Some(existing) = self.shown.iter_mut().find(|c| c.id == id) {
            *existing = card;
        } else {
            self.shown.insert(0, card);
            while self.shown.len() > MAX_CARDS {
                let oldest = self
                    .shown
                    .iter()
                    .rposition(|c| c.urgency != Urgency::Critical)
                    .unwrap_or(self.shown.len() - 1);
                pushed_out.push(self.shown.remove(oldest).id);
            }
        }
        Shown {
            seq: self.seq,
            timeout,
            pushed_out,
        }
    }

    fn remove(&mut self, id: u32, seq: Option<u64>) -> bool {
        let before = self.shown.len();
        self.shown.retain(|c| c.id != id || seq.is_some_and(|seq| c.seq != seq));
        self.shown.len() != before
    }

    /// Removes the card if this showing of it is still up: its time ran out.
    pub fn expire(&mut self, id: u32, seq: u64) -> bool {
        self.remove(id, Some(seq))
    }

    /// Removes the card, whichever showing it is: the person clicked it, or
    /// the app closed it.
    pub fn close(&mut self, id: u32) -> bool {
        self.remove(id, None)
    }

    /// Removes every card, and says which.
    pub fn clear(&mut self) -> Vec<u32> {
        self.shown.drain(..).map(|c| c.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(cards: &mut Cards, id: u32, urgency: Urgency) -> Shown {
        cards.show(id, "app", "summary", "body", urgency, None)
    }

    fn ids(cards: &Cards) -> Vec<u32> {
        cards.shown().iter().map(|c| c.id).collect()
    }

    #[test]
    fn at_most_three_are_shown_newest_first_and_the_oldest_goes() {
        let mut cards = Cards::default();
        for id in 1..=3 {
            assert!(show(&mut cards, id, Urgency::Normal).pushed_out.is_empty());
        }
        assert_eq!(ids(&cards), [3, 2, 1]);
        assert_eq!(show(&mut cards, 4, Urgency::Normal).pushed_out, [1]);
        assert_eq!(ids(&cards), [4, 3, 2]);
    }

    #[test]
    fn a_critical_card_is_pushed_out_only_when_all_are_critical() {
        let mut cards = Cards::default();
        show(&mut cards, 1, Urgency::Critical);
        show(&mut cards, 2, Urgency::Normal);
        show(&mut cards, 3, Urgency::Low);
        assert_eq!(show(&mut cards, 4, Urgency::Normal).pushed_out, [2]);
        assert_eq!(ids(&cards), [4, 3, 1]);
        let mut cards = Cards::default();
        for id in 1..=3 {
            show(&mut cards, id, Urgency::Critical);
        }
        assert_eq!(show(&mut cards, 4, Urgency::Critical).pushed_out, [1]);
    }

    #[test]
    fn a_flood_never_holds_more_than_three() {
        let mut cards = Cards::default();
        let mut out = 0;
        for id in 0..10_000 {
            out += show(&mut cards, id, Urgency::Normal).pushed_out.len();
        }
        assert_eq!(cards.shown().len(), MAX_CARDS);
        assert_eq!(out, 10_000 - MAX_CARDS);
    }

    #[test]
    fn a_replacement_stays_in_place_and_an_earlier_timer_closes_nothing() {
        let mut cards = Cards::default();
        let first = show(&mut cards, 1, Urgency::Normal);
        show(&mut cards, 2, Urgency::Normal);
        let again = cards.show(1, "app", "new", "", Urgency::Normal, Some(12_000));
        assert!(again.pushed_out.is_empty());
        assert_eq!(again.timeout, Some(Duration::from_secs(12)));
        assert_eq!(ids(&cards), [2, 1]);
        assert_eq!(cards.shown()[1].summary, "new");
        assert!(!cards.expire(1, first.seq));
        assert!(cards.expire(1, again.seq));
        assert_eq!(ids(&cards), [2]);
    }

    #[test]
    fn cards_last_as_long_as_their_urgency_says_within_bounds() {
        let mut cards = Cards::default();
        let s = Duration::from_secs;
        assert_eq!(cards.show(1, "a", "s", "", Urgency::Normal, None).timeout, Some(s(8)));
        assert_eq!(cards.show(2, "a", "s", "", Urgency::Low, None).timeout, Some(s(5)));
        assert_eq!(
            cards.show(3, "a", "s", "", Urgency::Normal, Some(u64::MAX)).timeout,
            Some(s(30))
        );
        assert_eq!(cards.show(4, "a", "s", "", Urgency::Critical, Some(1000)).timeout, None);
    }

    #[test]
    fn what_the_service_sent_is_cleaned_and_bounded_again() {
        let mut cards = Cards::default();
        cards.show(
            1,
            &"n".repeat(500),
            "line\none\u{1b}[2J",
            &"b".repeat(50_000),
            Urgency::Normal,
            None,
        );
        let card = &cards.shown()[0];
        assert_eq!(card.app.chars().count(), MAX_APP_NAME);
        assert_eq!(card.summary, "line one[2J");
        assert_eq!(card.body.chars().count(), MAX_BODY);
    }

    #[test]
    fn closing_and_clearing() {
        let mut cards = Cards::default();
        show(&mut cards, 1, Urgency::Normal);
        show(&mut cards, 2, Urgency::Critical);
        assert!(cards.close(1));
        assert!(!cards.close(1));
        assert_eq!(cards.clear(), [2]);
        assert!(cards.shown().is_empty());
    }
}
