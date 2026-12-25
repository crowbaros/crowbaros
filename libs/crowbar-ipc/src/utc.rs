// SPDX-License-Identifier: MIT
//! A moment as its date and time of day in UTC, written as fourteen digits,
//! `YYYYMMDDHHMMSS`: the form sudo's `NOTAFTER` and an update's snapshot
//! label are made of.

/// `seconds`, a Unix time, as `YYYYMMDDHHMMSS`.
pub fn compact(seconds: u64) -> String {
    let of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(seconds / 86_400);
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}{:02}",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// The Unix time `digits` names, when they are ones [`compact`] writes.
pub fn from_compact(digits: &str) -> Option<u64> {
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let field = |range: std::ops::Range<usize>| digits[range].parse::<u64>().ok();
    let (year, month, day) = (field(0..4)?, field(4..6)?, field(6..8)?);
    let (hour, minute, second) = (field(8..10)?, field(10..12)?, field(12..14)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59
    {
        return None;
    }
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    (compact(seconds) == digits).then_some(seconds)
}

fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year / 400;
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn known_moments_are_written_as_their_date_and_time() {
        for (seconds, digits) in [
            (0, "19700101000000"),
            (951_827_696, "20000229123456"),
            (1_798_211_100, "20261225150500"),
        ] {
            assert_eq!(compact(seconds), digits);
            assert_eq!(from_compact(digits), Some(seconds));
        }
        for digits in [
            "",
            "20260229000000",
            "20261325150500",
            "20261225240000",
            "2026122515050x",
        ] {
            assert_eq!(from_compact(digits), None, "{digits}");
        }
    }

    proptest! {
        #[test]
        fn every_moment_reads_back_as_itself(seconds in 0..253_402_300_800_u64) {
            prop_assert_eq!(from_compact(&compact(seconds)), Some(seconds));
        }
    }
}
