// SPDX-License-Identifier: MIT
//! What the cards say.

use crate::plan::{Offer, Stale};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use crowbar_actions::time_format::{TimeFormat, clock};
use crowbar_actions::time_zone::city;

/// A card's summary and body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Words {
    pub(crate) summary: String,
    pub(crate) body: String,
}

fn local(at: u64, offset: i32) -> NaiveDateTime {
    let utc = i64::try_from(at).ok().and_then(|at| DateTime::from_timestamp(at, 0));
    utc.unwrap_or_default().naive_utc() + TimeDelta::minutes(offset.into())
}

/// The offer, at `at`, where the offered zone's clocks are `there` minutes
/// ahead of UTC and the machine's are `here`. The day is named where the two
/// have different ones.
pub(crate) fn offer(offer: &Offer, at: u64, there: i32, here: i32, format: TimeFormat) -> Words {
    let (there, here) = (local(at, there), local(at, here));
    let time = |local: NaiveDateTime| {
        let time = clock(format, &local);
        if there.date() == here.date() {
            time
        } else {
            format!("{time} {}", local.format("%A"))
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
    use chrono::{Datelike, Timelike, Weekday};
    use proptest::prelude::*;

    const NOON_FRIDAY: u64 = 1_767_355_200;

    fn from_to(from: &str, to: &str) -> Offer {
        Offer {
            network: Memory::new(&[1]).name([192, 0, 2, 1], &[1; 6]),
            from: from.into(),
            to: to.into(),
        }
    }

    fn body(to: &str, there: i32, format: TimeFormat) -> String {
        offer(&from_to("America/New_York", to), NOON_FRIDAY, there, -300, format).body
    }

    #[test]
    fn the_card_shows_both_times_as_the_person_reads_them_and_names_the_days_when_they_differ() {
        use TimeFormat::{TwelveHour, TwentyFourHour};
        let paris = offer(
            &from_to("America/New_York", "Europe/Paris"),
            NOON_FRIDAY,
            60,
            -300,
            TwelveHour,
        );
        assert_eq!(paris.summary, "Switch to Paris time?");
        assert_eq!(
            paris.body,
            "It is 1:00 PM in Paris, where this network seems to be, and 7:00 AM in New York."
        );
        assert_eq!(
            body("Europe/Paris", 60, TwentyFourHour),
            "It is 13:00 in Paris, where this network seems to be, and 07:00 in New York."
        );
        assert_eq!(
            body("Pacific/Auckland", 780, TwelveHour),
            "It is 1:00 AM Saturday in Auckland, where this network seems to be, and 7:00 AM Friday in New York."
        );
        assert_eq!(
            body("Pacific/Auckland", 780, TwentyFourHour),
            "It is 01:00 Saturday in Auckland, where this network seems to be, and 07:00 Friday in New York."
        );
    }

    proptest! {
        #[test]
        fn a_zones_minute_and_day_are_utcs_moved_by_its_offset(at in 0u64..4_000_000_000, offset in -720i32..=840) {
            let local = local(at, offset);
            let minutes = at as i64 / 60 + i64::from(offset);
            prop_assert_eq!(i64::from(local.hour() * 60 + local.minute()), minutes.rem_euclid(1440));
            let thursday = minutes.div_euclid(1440).rem_euclid(7) == 0;
            prop_assert_eq!(local.weekday() == Weekday::Thu, thursday);
        }
    }
}
