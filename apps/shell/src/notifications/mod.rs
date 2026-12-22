// SPDX-License-Identifier: MIT
//! An app's notifications, drawn by the shell.
//!
//! The person's notification service (`base/notify`) owns the notification
//! name on their session bus and connects to a socket here that only the
//! person's account, and the shell's own, may reach. It sends each
//! notification as a frame ([`crowbar_protocol::notifications`]); the shell draws
//! it as a plain-text card at the top right, under the bar, and answers when
//! the card goes away.
//!
//! A card is never an ask. It may have up to two buttons, and pressing one
//! only tells the app which. It takes no keyboard, and a click anywhere else
//! on it only dismisses it. At most three are shown, and a
//! critical one stays until it is clicked. Nothing is shown while the
//! desktop is locked, what arrives then is dropped, and nothing is kept.

mod link;

#[cfg(test)]
pub(crate) use link::start;
pub(crate) use link::{Event, Link, start_from_env};

use crowbar_protocol::notifications::{
    CardAction, CloseReason, MAX_APP_NAME, MAX_BODY, MAX_SUMMARY, Urgency, card_actions, clamp_timeout, clean_text,
};
use std::time::Duration;

/// The size of the cards' layer and its distance from the right edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) top: f32,
    pub(crate) right: f32,
}

/// The most cards shown at once.
pub(crate) const MAX_CARDS: usize = 3;

/// One card the shell shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Card {
    pub(crate) id: u32,
    pub(crate) app: String,
    pub(crate) summary: String,
    pub(crate) body: String,
    pub(crate) urgency: Urgency,
    /// How long it stays, or `None` until it is clicked.
    pub(crate) timeout: Option<Duration>,
    pub(crate) actions: Vec<CardAction>,
    /// Which showing of this card it is, so a timer from an earlier one
    /// closes nothing.
    pub(crate) seq: u64,
}

/// What [`Cards::show`] did: the card's showing, its app's name as shown,
/// how long it stays, and the card it pushed out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) seq: u64,
    pub(crate) app: String,
    pub(crate) timeout: Option<Duration>,
    pub(crate) pushed_out: Option<u32>,
}

/// Why the shell takes a card down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hide {
    Expired,
    Dismissed,
    /// The app closed it.
    Closed,
    /// A newer card took its place.
    PushedOut,
    Locked,
}

impl Hide {
    /// What the app is told.
    pub(crate) fn reason(self) -> CloseReason {
        match self {
            Self::Expired => CloseReason::Expired,
            Self::Dismissed => CloseReason::Dismissed,
            Self::Closed => CloseReason::Closed,
            Self::PushedOut | Self::Locked => CloseReason::Undefined,
        }
    }

    /// The word the shell's log gives it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Expired => "expired",
            Self::Dismissed => "dismissed",
            Self::Closed => "closed",
            Self::PushedOut => "pushed-out",
            Self::Locked => "locked",
        }
    }
}

/// The cards shown, newest first.
#[derive(Debug, Default)]
pub(crate) struct Cards {
    shown: Vec<Card>,
    seq: u64,
    /// The connection of the service the cards came from, which hears
    /// when they go.
    from: u64,
}

impl Cards {
    pub(crate) fn shown(&self) -> &[Card] {
        &self.shown
    }

    /// Shows a card, or replaces the one with its ID where it stands. The
    /// text is bounded and cleaned again, and the timeout clamped, whatever
    /// the service sent. A fourth card pushes out the oldest that is not
    /// critical. With three critical cards up, a new card is not shown and
    /// this returns `None`: a critical card stays until it is clicked.
    pub(crate) fn show(
        &mut self,
        id: u32,
        app: &str,
        summary: &str,
        body: &str,
        urgency: Urgency,
        timeout_ms: Option<u64>,
    ) -> Option<Shown> {
        let replaces = self.shown.iter().position(|c| c.id == id);
        let oldest = match replaces {
            None if self.shown.len() >= MAX_CARDS => {
                Some(self.shown.iter().rposition(|c| c.urgency != Urgency::Critical)?)
            }
            _ => None,
        };
        self.seq = self.seq.wrapping_add(1);
        let timeout = clamp_timeout(urgency, timeout_ms);
        let card = Card {
            id,
            app: clean_text(app, MAX_APP_NAME, false),
            summary: clean_text(summary, MAX_SUMMARY, false),
            body: clean_text(body, MAX_BODY, true),
            urgency,
            timeout,
            actions: Vec::new(),
            seq: self.seq,
        };
        let shown = Shown {
            seq: self.seq,
            app: card.app.clone(),
            timeout,
            pushed_out: oldest.map(|at| self.shown.remove(at).id),
        };
        match replaces {
            Some(at) => self.shown[at] = card,
            None => self.shown.insert(0, card),
        }
        Some(shown)
    }

    /// Gives the showing `seq` its buttons, bounded and cleaned again.
    pub(crate) fn add_buttons(&mut self, seq: u64, actions: &[CardAction]) {
        if let Some(card) = self.shown.iter_mut().find(|card| card.seq == seq) {
            card.actions = card_actions(actions.iter().map(|a| (a.key.as_str(), a.label.as_str())));
        }
    }

    fn remove(&mut self, id: u32, seq: Option<u64>) -> bool {
        let before = self.shown.len();
        self.shown.retain(|c| c.id != id || seq.is_some_and(|seq| c.seq != seq));
        self.shown.len() != before
    }

    /// Removes only the showing that was clicked or expired.
    pub(crate) fn remove_showing(&mut self, id: u32, seq: u64) -> bool {
        self.remove(id, Some(seq))
    }

    /// The app closed the card by ID.
    pub(crate) fn close(&mut self, id: u32) -> bool {
        self.remove(id, None)
    }

    /// The connection of the service the cards came from.
    pub(crate) fn from(&self) -> u64 {
        self.from
    }

    /// The service the next cards come from. The shell takes the last
    /// one's cards down before a new one's come.
    pub(crate) fn set_from(&mut self, number: u64) {
        self.from = number;
    }

    /// Removes every card, and says which.
    pub(crate) fn clear(&mut self) -> Vec<u32> {
        self.shown.drain(..).map(|c| c.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(cards: &mut Cards, id: u32, urgency: Urgency) -> Shown {
        cards.show(id, "app", "summary", "body", urgency, None).expect("shown")
    }

    fn ids(cards: &Cards) -> Vec<u32> {
        cards.shown().iter().map(|c| c.id).collect()
    }

    #[test]
    fn at_most_three_are_shown_newest_first_and_the_oldest_goes() {
        let mut cards = Cards::default();
        for id in 1..=3 {
            assert_eq!(show(&mut cards, id, Urgency::Normal).pushed_out, None);
        }
        assert_eq!(ids(&cards), [3, 2, 1]);
        assert_eq!(show(&mut cards, 4, Urgency::Normal).pushed_out, Some(1));
        assert_eq!(ids(&cards), [4, 3, 2]);
    }

    #[test]
    fn a_critical_card_is_never_pushed_out() {
        let mut cards = Cards::default();
        show(&mut cards, 1, Urgency::Critical);
        show(&mut cards, 2, Urgency::Normal);
        show(&mut cards, 3, Urgency::Low);
        assert_eq!(show(&mut cards, 4, Urgency::Normal).pushed_out, Some(2));
        assert_eq!(ids(&cards), [4, 3, 1]);
        let mut cards = Cards::default();
        for id in 1..=3 {
            show(&mut cards, id, Urgency::Critical);
        }
        assert_eq!(cards.show(4, "a", "s", "", Urgency::Critical, None), None);
        assert_eq!(cards.show(5, "a", "s", "", Urgency::Low, None), None);
        assert_eq!(ids(&cards), [3, 2, 1]);
        assert!(cards.show(2, "a", "new", "", Urgency::Critical, None).is_some());
        assert_eq!(cards.shown()[1].summary, "new");
    }

    #[test]
    fn a_flood_never_holds_more_than_three() {
        let mut cards = Cards::default();
        let mut out = 0;
        for id in 0..10_000 {
            out += usize::from(show(&mut cards, id, Urgency::Normal).pushed_out.is_some());
        }
        assert_eq!(cards.shown().len(), MAX_CARDS);
        assert_eq!(out, 10_000 - MAX_CARDS);
    }

    #[test]
    fn a_replacement_stays_in_place_and_an_earlier_timer_closes_nothing() {
        let mut cards = Cards::default();
        let first = show(&mut cards, 1, Urgency::Normal);
        show(&mut cards, 2, Urgency::Normal);
        let again = cards.show(1, "app", "new", "", Urgency::Normal, Some(12_000)).unwrap();
        assert_eq!(again.pushed_out, None);
        assert_eq!(again.timeout, Some(Duration::from_secs(12)));
        assert_eq!(ids(&cards), [2, 1]);
        assert_eq!(cards.shown()[1].summary, "new");
        assert!(!cards.remove_showing(1, first.seq));
        assert!(cards.remove_showing(1, again.seq));
        assert_eq!(ids(&cards), [2]);
    }

    #[test]
    fn cards_last_as_long_as_their_urgency_says_within_bounds() {
        let mut cards = Cards::default();
        let s = Duration::from_secs;
        let mut stays = |id, urgency, ms| cards.show(id, "a", "s", "", urgency, ms).unwrap().timeout;
        assert_eq!(stays(1, Urgency::Normal, None), Some(s(8)));
        assert_eq!(stays(2, Urgency::Low, None), Some(s(5)));
        assert_eq!(stays(3, Urgency::Normal, Some(u64::MAX)), Some(s(30)));
        assert_eq!(stays(4, Urgency::Critical, Some(1000)), None);
    }

    #[test]
    fn what_the_service_sent_is_cleaned_and_bounded_again() {
        let mut cards = Cards::default();
        let shown = cards
            .show(
                1,
                &"n".repeat(500),
                "line\none\u{1b}[2J",
                &"b".repeat(50_000),
                Urgency::Normal,
                None,
            )
            .unwrap();
        let card = &cards.shown()[0];
        assert_eq!(shown.app, card.app);
        assert_eq!(card.app.chars().count(), MAX_APP_NAME);
        assert_eq!(card.summary, "line one[2J");
        assert_eq!(card.body.chars().count(), MAX_BODY);
    }

    #[test]
    fn a_replacement_has_only_the_buttons_it_was_given() {
        let button = |label: &str| CardAction {
            key: label.into(),
            label: format!("{label}\u{202e}"),
        };
        let mut cards = Cards::default();
        let first = show(&mut cards, 1, Urgency::Normal);
        cards.add_buttons(first.seq, &["Switch", "Keep", "More"].map(button));
        let labels: Vec<&str> = cards.shown()[0].actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["Switch", "Keep"]);
        let again = show(&mut cards, 1, Urgency::Normal);
        assert!(cards.shown()[0].actions.is_empty());
        cards.add_buttons(first.seq, &[button("Late")]);
        assert!(cards.shown()[0].actions.is_empty(), "an earlier showing's buttons");
        assert!(cards.remove_showing(1, again.seq));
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

    #[test]
    fn each_hide_tells_the_app_the_specs_reason() {
        assert_eq!(Hide::Expired.reason(), CloseReason::Expired);
        assert_eq!(Hide::Dismissed.reason(), CloseReason::Dismissed);
        assert_eq!(Hide::Closed.reason(), CloseReason::Closed);
        assert_eq!(Hide::PushedOut.reason(), CloseReason::Undefined);
        assert_eq!(Hide::Locked.reason(), CloseReason::Undefined);
    }
}
