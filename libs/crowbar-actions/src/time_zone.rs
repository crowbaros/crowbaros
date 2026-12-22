// SPDX-License-Identifier: MIT
//! The machine's time zone and clock as OS actions (`time-zone get`,
//! `time-zone list`, `time-zone set`, `clock status`).
//!
//! The zone is the link at `/etc/localtime` into the zones the system ships.
//! Anyone reads it. `time-zone set` goes to Base's root helper, which takes
//! the person's own program on the desktop at its word and raises Fulcrum's
//! ask for a thread. `clock status` reads what chrony says of the clock.

use crate::chrony;
use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::root_helper::RootAct;
pub use crowbar_ipc::root_helper::TimeZoneChange;
use crowbar_ipc::time_zone::{LOCALTIME, UTC, ZONEINFO_DIR, is_valid_zone_name, linked_zone, read_zone};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest search `time-zone list` takes, in characters.
pub const MAX_SEARCH_CHARS: usize = 64;

/// Empty arguments object for `time-zone get`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZoneGetArgs {}

/// Arguments for `time-zone list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZoneListArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
}

/// Arguments for `time-zone set`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZoneSetArgs {
    pub zone: String,
}

/// Empty arguments object for `clock status`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockStatusArgs {}

/// The machine's time zone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentZone {
    /// The zone's name, or `None` when `/etc/localtime` names none.
    pub zone: Option<String>,
    /// Minutes its clocks are ahead of UTC now, or behind when negative.
    pub utc_offset_minutes: Option<i32>,
}

/// One time zone the person can choose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    /// The name `time-zone set` takes, as `Europe/Paris`.
    pub zone: String,
    pub city: String,
    /// The country the city is in, empty for UTC.
    pub country: String,
    /// What part of the country the zone covers, when it has several.
    pub region: String,
    pub utc_offset_minutes: i32,
}

/// The time zones `time-zone list` found, by city.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneList {
    pub zones: Vec<Zone>,
}

/// Whether the clock is right.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockStatus {
    /// Whether the clock follows a time server that still answers.
    pub synced: bool,
    /// When a time server last set or confirmed the clock, in Unix seconds.
    pub last_sync: Option<i64>,
}

/// Where the zones and the machine's link to one are.
#[derive(Clone, Debug)]
pub struct TimeZonePaths {
    zoneinfo: PathBuf,
    localtime: PathBuf,
}

impl TimeZonePaths {
    /// The system's own.
    pub fn system() -> Self {
        Self::at(ZONEINFO_DIR, LOCALTIME)
    }

    pub fn at(zoneinfo: impl Into<PathBuf>, localtime: impl Into<PathBuf>) -> Self {
        Self {
            zoneinfo: zoneinfo.into(),
            localtime: localtime.into(),
        }
    }

    /// The machine's time zone.
    pub fn current(&self) -> CurrentZone {
        let zone = linked_zone(&self.localtime);
        let utc_offset_minutes = zone.as_deref().and_then(|zone| self.utc_offset_minutes(zone, now()));
        CurrentZone {
            zone,
            utc_offset_minutes,
        }
    }

    /// Minutes that clocks in `zone` are ahead of UTC at `at`, in Unix
    /// seconds, or `None` when the system has no such zone.
    pub fn utc_offset_minutes(&self, zone: &str, at: i64) -> Option<i32> {
        let bytes = read_zone(&self.zoneinfo, zone)?;
        let zone = jiff::tz::TimeZone::tzif(zone, &bytes).ok()?;
        let at = jiff::Timestamp::from_second(at).ok()?;
        Some(zone.to_offset(at).seconds().div_euclid(60))
    }

    /// Every zone the person can choose, by city: UTC and each one in the
    /// system's table that the system also ships.
    pub fn all(&self) -> Result<Vec<Zone>, ActionError> {
        let read = |name: &str| {
            std::fs::read_to_string(self.zoneinfo.join(name))
                .map_err(|e| ActionError::unavailable(format!("The system's time zones cannot be read: {e}")))
        };
        let countries = read("iso3166.tab")?;
        let countries: HashMap<&str, &str> = rows(&countries)
            .filter_map(|row| Some((*row.first()?, *row.get(1)?)))
            .collect();
        let table = read("zone.tab")?;
        let at = now();
        let utc = [vec!["", "", UTC]];
        let mut zones: Vec<Zone> = rows(&table)
            .chain(utc)
            .filter_map(|row| {
                let zone = *row.get(2)?;
                Some(Zone {
                    zone: zone.to_owned(),
                    city: city(zone),
                    country: countries.get(row.first()?).copied().unwrap_or_default().to_owned(),
                    region: row.get(3).copied().unwrap_or_default().to_owned(),
                    utc_offset_minutes: self.utc_offset_minutes(zone, at)?,
                })
            })
            .collect();
        zones.sort_by(|a, b| (&a.city, &a.zone).cmp(&(&b.city, &b.zone)));
        Ok(zones)
    }
}

fn rows(table: &str) -> impl Iterator<Item = Vec<&str>> {
    table
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or_default()
}

/// The city a zone is named for: `America/New_York` is New York.
pub fn city(zone: &str) -> String {
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

/// The zones that hold every word of `search` in their city, country, region
/// or name, those whose city starts with it first.
pub fn search<'a>(zones: &'a [Zone], search: &str) -> Vec<&'a Zone> {
    let folded = search.replace('_', " ").to_lowercase();
    let words: Vec<&str> = folded.split_whitespace().collect();
    let mut found: Vec<&Zone> = zones
        .iter()
        .filter(|zone| {
            let text = format!(
                "{} {} {} {} {}",
                zone.city,
                zone.country,
                zone.region,
                zone.zone,
                zone.zone.replace('_', " ")
            )
            .to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .collect();
    let start = words.join(" ");
    found.sort_by_key(|zone| !zone.city.to_lowercase().starts_with(&start));
    found
}

/// Lists the zones that match (`time-zone list`).
pub fn list(paths: &TimeZonePaths, args: &TimeZoneListArgs) -> Result<ZoneList, ActionError> {
    let zones = paths.all()?;
    let Some(text) = args.search.as_deref() else {
        return Ok(ZoneList { zones });
    };
    if text.chars().count() > MAX_SEARCH_CHARS {
        return Err(ActionError::invalid_input(format!(
            "A time zone search takes at most {MAX_SEARCH_CHARS} characters."
        )));
    }
    Ok(ZoneList {
        zones: search(&zones, text).into_iter().cloned().collect(),
    })
}

/// Changes the machine's time zone (`time-zone set`).
pub fn set(zone: &str) -> Result<TimeZoneChange, ActionError> {
    set_at(&root_helper::default_socket_path(), zone)
}

/// Same as [`set`] targeting an explicit root helper socket path.
pub fn set_at(socket: &Path, zone: &str) -> Result<TimeZoneChange, ActionError> {
    if !is_valid_zone_name(zone) {
        return Err(ActionError::invalid_input(format!(
            "Invalid time zone '{}': use a name from time-zone list, as Europe/Paris.",
            zone.escape_default()
        )));
    }
    let value = root_helper::run_acts_streaming(socket, &[RootAct::time_zone_set(zone)], |_, _| {})?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable time-zone set result from root helper: {e}")))
}

/// Reads whether the clock is right (`clock status`).
pub fn clock_status() -> Result<ClockStatus, ActionError> {
    let unavailable = |why: String| ActionError::unavailable(format!("The clock's sync cannot be read: {why}"));
    let output = Command::new(chrony::PROGRAM_PATH)
        .args(chrony::STATE_ARGS)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| unavailable(e.to_string()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        let said = [text.trim(), String::from_utf8_lossy(&output.stderr).trim()].join(" ");
        return Err(unavailable(format!(
            "chronyc ended with {}: {}",
            output.status,
            said.trim()
        )));
    }
    let state = chrony::read_state(&text).ok_or_else(|| unavailable("chrony's answer is not one.".into()))?;
    Ok(ClockStatus {
        synced: state.synced,
        last_sync: state.last_sync,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::os::unix::fs::symlink;

    const JANUARY: i64 = 1_767_225_600;
    const JULY: i64 = 1_782_864_000;

    fn system() -> Option<TimeZonePaths> {
        Path::new(ZONEINFO_DIR)
            .join("zone.tab")
            .is_file()
            .then(TimeZonePaths::system)
    }

    fn zone(city: &str, country: &str, region: &str, zone: &str) -> Zone {
        Zone {
            zone: zone.into(),
            city: city.into(),
            country: country.into(),
            region: region.into(),
            utc_offset_minutes: 0,
        }
    }

    fn sample() -> Vec<Zone> {
        vec![
            zone("New York", "United States", "Eastern (most areas)", "America/New_York"),
            zone("Paris", "France", "", "Europe/Paris"),
            zone("Stockholm", "Sweden", "", "Europe/Stockholm"),
            zone("York Factory", "Canada", "", "America/York_Factory"),
        ]
    }

    fn found(text: &str) -> Vec<String> {
        search(&sample(), text).into_iter().map(|z| z.zone.clone()).collect()
    }

    #[test]
    fn a_search_finds_a_city_a_country_a_region_or_a_name() {
        assert_eq!(found("sweden"), ["Europe/Stockholm"]);
        assert_eq!(found("eastern"), ["America/New_York"]);
        assert_eq!(found("New_York"), ["America/New_York"]);
        assert_eq!(found("europe par"), ["Europe/Paris"]);
        assert_eq!(found("york"), ["America/York_Factory", "America/New_York"]);
        assert!(found("mars").is_empty());
    }

    proptest! {
        #[test]
        fn a_search_only_ever_narrows_and_more_words_never_widen_it(a in "[a-zA-Z_]{0,6}", b in "[a-zA-Z_]{0,6}") {
            let zones = sample();
            let one = search(&zones, &a);
            let both = search(&zones, &format!("{a} {b}"));
            prop_assert!(one.len() <= zones.len());
            prop_assert!(both.iter().all(|zone| one.contains(zone)));
        }
    }

    #[test]
    fn every_zone_offered_is_one_that_can_be_set() {
        let Some(paths) = system() else { return };
        let zones = paths.all().unwrap();
        assert!(zones.len() > 300, "{}", zones.len());
        assert!(zones.iter().any(|zone| zone.zone == UTC));
        for zone in &zones {
            assert!(is_valid_zone_name(&zone.zone), "{}", zone.zone);
            assert!(!zone.city.is_empty());
            assert!((-12 * 60..=14 * 60).contains(&zone.utc_offset_minutes), "{zone:?}");
        }
    }

    #[test]
    fn a_zones_offset_follows_its_summer_time() {
        let Some(paths) = system() else { return };
        for (zone, january, july) in [
            ("UTC", 0, 0),
            ("Europe/Paris", 60, 120),
            ("America/New_York", -300, -240),
            ("Asia/Kolkata", 330, 330),
            ("Australia/Sydney", 660, 600),
        ] {
            assert_eq!(paths.utc_offset_minutes(zone, JANUARY), Some(january), "{zone}");
            assert_eq!(paths.utc_offset_minutes(zone, JULY), Some(july), "{zone}");
        }
        assert_eq!(paths.utc_offset_minutes("Mars/Olympus", JANUARY), None);
    }

    #[test]
    fn the_current_zone_is_the_one_the_link_names() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("localtime");
        symlink(Path::new(ZONEINFO_DIR).join("Asia/Kolkata"), &link).unwrap();
        let current = TimeZonePaths::at(ZONEINFO_DIR, &link).current();
        assert_eq!(current.zone.as_deref(), Some("Asia/Kolkata"));
        if system().is_some() {
            assert_eq!(current.utc_offset_minutes, Some(330));
        }
    }

    #[test]
    fn a_name_that_is_no_zones_is_refused_before_the_root_helper_is_asked() {
        let socket = Path::new("/nonexistent/crowbar-root-helper.sock");
        for name in ["", "../etc/passwd", "right/UTC", "-UTC", "Europe/Paris "] {
            let err = set_at(socket, name).unwrap_err();
            assert_eq!(err.kind, crate::error::ErrorKind::InvalidInput, "{name:?}");
        }
    }
}
