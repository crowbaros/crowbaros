// SPDX-License-Identifier: MIT

use super::printable;
use crate::time_zone::{ClockStatus, CurrentZone, TimeZoneChange, ZoneList};
use serde_json::Value;

fn raw(output: &Value) -> String {
    serde_json::to_string_pretty(output).unwrap_or_default()
}

fn offset(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

pub(super) fn current(output: &Value) -> String {
    let Ok(current) = serde_json::from_value::<CurrentZone>(output.clone()) else {
        return raw(output);
    };
    match (current.zone, current.utc_offset_minutes) {
        (Some(zone), Some(minutes)) => format!("{} ({})", printable(&zone), offset(minutes)),
        (Some(zone), None) => printable(&zone),
        (None, _) => "/etc/localtime names no time zone.".to_owned(),
    }
}

pub(super) fn list(output: &Value) -> String {
    let Ok(list) = serde_json::from_value::<ZoneList>(output.clone()) else {
        return raw(output);
    };
    if list.zones.is_empty() {
        return "No time zone matches.".to_owned();
    }
    list.zones
        .iter()
        .map(|zone| {
            let place = [&zone.country, &zone.region]
                .into_iter()
                .filter(|part| !part.is_empty())
                .map(|part| printable(part))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{}\t{}\t{place}",
                printable(&zone.zone),
                offset(zone.utc_offset_minutes)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn changed(output: &Value) -> String {
    serde_json::from_value::<TimeZoneChange>(output.clone()).map_or_else(
        |_| raw(output),
        |changed| format!("The time zone is {}.", printable(&changed.zone)),
    )
}

pub(super) fn clock(output: &Value) -> String {
    let Ok(clock) = serde_json::from_value::<ClockStatus>(output.clone()) else {
        return raw(output);
    };
    let last = clock
        .last_sync
        .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
        .map(|at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S %:z"));
    match (clock.synced, last) {
        (true, Some(last)) => format!("The clock is synced. Last synced {last}."),
        (_, Some(last)) => format!("The clock is not synced. Last synced {last}."),
        (_, None) => "The clock has not synced yet.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_zone_reads_with_its_distance_from_utc() {
        for (minutes, text) in [
            (0, "UTC+00:00"),
            (330, "UTC+05:30"),
            (-210, "UTC-03:30"),
            (-30, "UTC-00:30"),
        ] {
            assert_eq!(
                current(&json!({"zone":"Area/City","utc_offset_minutes":minutes})),
                format!("Area/City ({text})")
            );
        }
    }

    #[test]
    fn a_clock_that_never_synced_says_so() {
        assert_eq!(
            clock(&json!({"synced":false,"last_sync":null})),
            "The clock has not synced yet."
        );
    }
}
