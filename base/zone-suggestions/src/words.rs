// SPDX-License-Identifier: MIT
//! What the cards say.

use crate::plan::{Offer, Stale};
use crowbar_actions::time_zone::city;

const DAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

/// A card's summary and body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Words {
    pub(crate) summary: String,
    pub(crate) body: String,
}

fn local_minutes(at: u64, offset: i32) -> i64 {
    i64::try_from(at / 60).unwrap_or_default() + i64::from(offset)
}

fn time_of_day(at: u64, offset: i32) -> String {
    let minutes = local_minutes(at, offset).rem_euclid(24 * 60);
    let (hour, minute) = (minutes / 60, minutes % 60);
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// The offer, at `at`, where the offered zone's clocks are `there` minutes
/// ahead of UTC and the machine's are `here`. The day is named where the two
/// have different ones.
pub(crate) fn offer(offer: &Offer, at: u64, there: i32, here: i32) -> Words {
    let day = |offset| local_minutes(at, offset).div_euclid(24 * 60);
    let time = |offset| {
        let time = time_of_day(at, offset);
        if day(there) == day(here) {
            time
        } else {
            format!("{time} {}", DAYS[day(offset).rem_euclid(7) as usize])
        }
    };
    let (to, from) = (city(&offer.to), city(&offer.from));
    Words {
        summary: format!("Switch to {to} time?"),
        body: format!(
            "It is {} in {to}, where this network seems to be, and {} in {from}.",
            time(there),
            time(here)
        ),
    }
}

fn unchanged(why: &str) -> Words {
    Words {
        summary: "The time zone was not changed".into(),
        body: why.into(),
    }
}

pub(crate) fn stale(why: Stale) -> Words {
    unchanged(match why {
        Stale::Network => "This machine is no longer on the network the time zone was offered for.",
        Stale::Zone => "It was changed after this one was offered.",
    })
}

pub(crate) fn failed(why: &str) -> Words {
    unchanged(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use proptest::prelude::*;

    const NOON_FRIDAY: u64 = 1_767_355_200;

    fn from_to(from: &str, to: &str) -> Offer {
        Offer {
            network: Memory::new(&[1]).name([192, 0, 2, 1], &[1; 6]),
            from: from.into(),
            to: to.into(),
        }
    }

    #[test]
    fn the_card_shows_both_times_and_names_the_days_when_they_differ() {
        let words = offer(&from_to("America/New_York", "Europe/Paris"), NOON_FRIDAY, 60, -300);
        assert_eq!(words.summary, "Switch to Paris time?");
        assert_eq!(
            words.body,
            "It is 1:00 PM in Paris, where this network seems to be, and 7:00 AM in New York."
        );
        let words = offer(&from_to("America/New_York", "Pacific/Auckland"), NOON_FRIDAY, 780, -300);
        assert_eq!(
            words.body,
            "It is 1:00 AM Saturday in Auckland, where this network seems to be, and 7:00 AM Friday in New York."
        );
    }

    #[test]
    fn midnight_and_noon_are_twelve() {
        for (minutes, text) in [
            (0, "12:00 AM"),
            (5, "12:05 AM"),
            (11 * 60 + 59, "11:59 AM"),
            (12 * 60, "12:00 PM"),
            (15 * 60 + 5, "3:05 PM"),
            (23 * 60 + 59, "11:59 PM"),
        ] {
            assert_eq!(time_of_day(NOON_FRIDAY - 12 * 3600 + minutes * 60, 0), text);
        }
    }

    proptest! {
        #[test]
        fn a_time_reads_back_as_the_minute_it_was(at in 0u64..4_000_000_000, offset in -720i32..=840) {
            let text = time_of_day(at, offset);
            let (clock, half) = text.split_once(' ').unwrap();
            let (hour, minute) = clock.split_once(':').unwrap();
            let (hour, minute): (i64, i64) = (hour.parse().unwrap(), minute.parse().unwrap());
            prop_assert!((1..=12).contains(&hour));
            let read = (hour % 12 + if half == "PM" { 12 } else { 0 }) * 60 + minute;
            prop_assert_eq!(read, (at as i64 / 60 + i64::from(offset)).rem_euclid(1440));
        }
    }
}
