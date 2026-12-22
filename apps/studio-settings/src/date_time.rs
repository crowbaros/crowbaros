// SPDX-License-Identifier: MIT
//! The machine's time zone and clock sync, behind the [`ClockBackend`] port.

use crowbar_actions::time_format::{self, TimeFormat, TimeFormatChoice, TimeFormatPaths};
use crowbar_actions::time_zone::{self, ClockStatus, CurrentZone, TimeZonePaths, Zone};
use crowbar_actions::zone_suggestions::{self, ZoneSuggestionsPaths, ZoneSuggestionsSetArgs};
use std::time::{SystemTime, UNIX_EPOCH};

/// What the Date & Time page reads and changes.
pub(crate) trait ClockBackend: Send + Sync {
    /// The time now, in Unix seconds.
    fn now(&self) -> i64;
    fn current(&self) -> CurrentZone;
    fn zones(&self) -> Result<Vec<Zone>, String>;
    fn sync(&self) -> Result<ClockStatus, String>;
    fn set_zone(&self, zone: &str) -> Result<(), String>;
    fn set_time_format(&self, format: TimeFormat) -> Result<(), String>;
    /// Whether a network in another time zone is looked up and suggested.
    fn suggestions(&self) -> Result<bool, String>;
    fn set_suggestions(&self, enabled: bool) -> Result<(), String>;
}

pub(crate) struct SystemClockBackend(TimeZonePaths);

impl Default for SystemClockBackend {
    fn default() -> Self {
        Self(TimeZonePaths::system())
    }
}

impl ClockBackend for SystemClockBackend {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_secs()).ok())
            .unwrap_or_default()
    }

    fn current(&self) -> CurrentZone {
        self.0.current()
    }

    fn zones(&self) -> Result<Vec<Zone>, String> {
        self.0.all().map_err(|e| e.message)
    }

    fn sync(&self) -> Result<ClockStatus, String> {
        time_zone::clock_status().map_err(|e| e.message)
    }

    fn set_zone(&self, zone: &str) -> Result<(), String> {
        time_zone::set(zone).map(drop).map_err(|e| e.message)
    }

    fn set_time_format(&self, format: TimeFormat) -> Result<(), String> {
        TimeFormatPaths::for_user()
            .and_then(|paths| time_format::set(&paths, &TimeFormatChoice { format }))
            .map(drop)
            .map_err(|e| e.message)
    }

    fn suggestions(&self) -> Result<bool, String> {
        ZoneSuggestionsPaths::for_user()
            .and_then(|paths| zone_suggestions::get(&paths))
            .map(|saved| saved.enabled)
            .map_err(|e| e.message)
    }

    fn set_suggestions(&self, enabled: bool) -> Result<(), String> {
        ZoneSuggestionsPaths::for_user()
            .and_then(|paths| zone_suggestions::set(&paths, &ZoneSuggestionsSetArgs { enabled }))
            .map(drop)
            .map_err(|e| e.message)
    }
}

/// The time on clocks `utc_offset_minutes` ahead of UTC.
pub(crate) fn time_at(format: TimeFormat, now: i64, utc_offset_minutes: i32) -> String {
    chrono::DateTime::from_timestamp(now + i64::from(utc_offset_minutes) * 60, 0)
        .map_or_else(String::new, |at| time_format::clock(format, &at))
}

/// How long ago `then` was, in the largest unit that fits.
pub(crate) fn ago(now: i64, then: i64) -> String {
    let seconds = (now - then).max(0);
    let count = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => count(seconds / 60, "minute"),
        3600..86400 => count(seconds / 3600, "hour"),
        _ => count(seconds / 86400, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zones_time_wraps_at_midnight_either_way() {
        let noon = 1_797_940_800;
        for (offset, twelve, twenty_four) in [
            (0, "12:00 PM", "12:00"),
            (14 * 60, "2:00 AM", "02:00"),
            (-13 * 60, "11:00 PM", "23:00"),
            (330, "5:30 PM", "17:30"),
        ] {
            assert_eq!(time_at(TimeFormat::TwelveHour, noon, offset), twelve);
            assert_eq!(time_at(TimeFormat::TwentyFourHour, noon, offset), twenty_four);
        }
    }

    #[test]
    fn an_age_never_reads_as_zero_of_a_unit_and_a_future_time_is_now() {
        for seconds in 0..200_000 {
            let text = ago(seconds, 0);
            assert!(!text.starts_with('0'), "{seconds} {text}");
            assert_eq!(
                text.starts_with("1 "),
                text.contains(" ago") && !text.contains("s ago"),
                "{text}"
            );
        }
        assert_eq!(ago(0, 500), "just now");
        assert_eq!(ago(59, 0), "just now");
        assert_eq!(ago(3599, 0), "59 minutes ago");
        assert_eq!(ago(172_800, 0), "2 days ago");
    }
}
