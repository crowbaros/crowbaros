use crate::store::WaitRecord;
use crowbar_ipc::time_zone::{LOCALTIME, UTC, ZONEINFO_DIR, linked_zone, read_zone};
use crowbar_protocol::lever::{WaitCalendar, WaitDay, WaitWire};
use crowbar_protocol::time_format::{SavedTimeFormat, TimeFormat};
use jiff::civil::{Date, DateTime, Time};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Calendar {
    pub(super) rule: WaitCalendar,
    pub(super) zone: String,
    through: Option<Date>,
}

impl Calendar {
    pub(super) fn parse(at: &str, weekdays: Option<&Value>, clock: &Clock) -> Result<Self, String> {
        let bad_time = "Give a local time of day in HH:MM, such as 09:00.";
        let (hour, minute) = at.split_once(':').ok_or(bad_time)?;
        let two_digits = |s: &str| {
            (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse::<u8>().ok())
                .flatten()
        };
        let hour = two_digits(hour).filter(|h| *h < 24).ok_or(bad_time)?;
        let minute = two_digits(minute).filter(|m| *m < 60).ok_or(bad_time)?;
        let days = match weekdays {
            None => WaitDay::ALL.to_vec(),
            Some(value) => {
                let bad_days =
                    "Give 'weekdays' as a list of one to seven different days, such as [\"monday\", \"friday\"].";
                let days = value
                    .as_array()
                    .filter(|days| (1..=7).contains(&days.len()))
                    .ok_or(bad_days)?;
                let mut selected = Vec::new();
                for day in days {
                    let day = serde_json::from_value::<WaitDay>(day.clone()).map_err(|_| bad_days)?;
                    if selected.contains(&day) {
                        return Err(bad_days.into());
                    }
                    selected.push(day);
                }
                WaitDay::ALL.into_iter().filter(|d| selected.contains(d)).collect()
            }
        };
        Ok(Self {
            rule: WaitCalendar {
                hour,
                minute,
                weekdays: days,
            },
            zone: clock.zone_name()?.to_owned(),
            through: None,
        })
    }

    pub(super) fn read(spec: &Value) -> Option<Self> {
        let calendar: Self = serde_json::from_value(spec.get("calendar")?.clone()).ok()?;
        let days = &calendar.rule.weekdays;
        let sorted = WaitDay::ALL.into_iter().filter(|d| days.contains(d));
        (calendar.rule.hour < 24 && calendar.rule.minute < 60 && !days.is_empty() && sorted.eq(days.iter().copied()))
            .then_some(calendar)
    }

    fn occurrence(&self, day: Date, zone: &TimeZone) -> Option<i64> {
        let time = Time::new(self.rule.hour as i8, self.rule.minute as i8, 0, 0).ok()?;
        let instant = zone.to_timestamp(day.to_datetime(time)).ok()?;
        (zone.to_datetime(instant).date() == day).then_some(instant.as_second())
    }

    pub(super) fn next(&self, after: i64, zone: &TimeZone) -> Option<i64> {
        let day = zone.to_datetime(Timestamp::from_second(after).ok()?).date();
        self.next_from(day, zone, Some(after))
    }

    fn next_from(&self, mut day: Date, zone: &TimeZone, after: Option<i64>) -> Option<i64> {
        if let Some(through) = self.through
            && day <= through
        {
            day = through.tomorrow().ok()?;
        }
        for _ in 0..=2 * WaitDay::ALL.len() {
            let weekday = WaitDay::ALL[day.weekday().to_monday_zero_offset() as usize];
            if self.rule.weekdays.contains(&weekday)
                && let Some(at) = self.occurrence(day, zone)
                && after.is_none_or(|limit| at > limit)
            {
                return Some(at);
            }
            day = day.tomorrow().ok()?;
        }
        None
    }

    fn schedule(&mut self, record: &mut WaitRecord, after: i64, clock: &Clock) -> Result<(), String> {
        let next = self
            .next(after, clock.zone()?)
            .ok_or("The calendar has no next time.")?;
        clock.zone_name()?.clone_into(&mut self.zone);
        let mut spec: Value = serde_json::from_str(&record.spec).map_err(|e| e.to_string())?;
        spec["calendar"] = json!(self);
        record.spec = spec.to_string();
        record.next_at = Some(next);
        Ok(())
    }

    pub(super) fn refresh_schedule(
        &mut self,
        record: &mut WaitRecord,
        now: i64,
        clock: &Clock,
    ) -> Result<bool, String> {
        if record.pending.is_some() {
            return Ok(false);
        }
        let changed = self.zone != clock.zone_name()?;
        if changed {
            let mut from = clock.zone_since(record.created_at, now);
            let previous = zone_named(&self.zone);
            if let Some(lifted) = record.lifted_at
                && lifted < from
                && let Some(zone) = &previous
            {
                if record.next_at.is_some_and(|due| due <= lifted) {
                    let old = Clock {
                        zone: Some(zone.clone()),
                        ..clock.clone()
                    };
                    self.advance(record, lifted, &old)?;
                }
                record.lifted_at = None;
            }
            if let Some(at) = record.next_at.filter(|at| *at <= now)
                && let Ok(instant) = Timestamp::from_second(at)
                && let Some(previous) = previous
                && let Some(due) = self.next_from(previous.to_datetime(instant).date(), clock.zone()?, None)
            {
                from = from.min(due);
            }
            self.schedule(record, from.saturating_sub(1), clock)?;
        }
        if let Some(lifted) = record.lifted_at
            && record.next_at.is_some_and(|due| due <= lifted)
        {
            self.advance(record, lifted, clock)?;
            return Ok(true);
        }
        Ok(changed)
    }

    pub(super) fn advance(&mut self, record: &mut WaitRecord, now: i64, clock: &Clock) -> Result<(), String> {
        let day = clock.local(now).ok_or("The clock is out of range.")?.date();
        let passed = if self.occurrence(day, clock.zone()?).is_some_and(|at| at <= now) {
            day
        } else {
            day.yesterday().map_err(|e| e.to_string())?
        };
        let due = record
            .pending
            .as_deref()
            .and_then(|event| serde_json::from_str::<Value>(event).ok())
            .and_then(|event| serde_json::from_value::<Date>(event["date"].clone()).ok())
            .or_else(|| record.next_at.and_then(|at| clock.local(at)).map(DateTime::date));
        self.through = self.through.max(due).max(Some(passed));
        self.schedule(record, now, clock)
    }
}

fn zone_named(name: &str) -> Option<TimeZone> {
    if name == UTC {
        return Some(TimeZone::UTC);
    }
    let bytes = read_zone(Path::new(ZONEINFO_DIR), name)?;
    TimeZone::tzif(name, &bytes).ok()
}

#[derive(Clone)]
pub(super) struct Clock {
    zone: Option<TimeZone>,
    pub(super) localtime: PathBuf,
    format_path: Option<PathBuf>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            zone: Some(TimeZone::UTC),
            localtime: PathBuf::from(LOCALTIME),
            format_path: None,
        }
    }
}

impl Clock {
    pub(super) fn set_home(&mut self, home: &Path) {
        self.format_path = Some(crowbar_fs::person_config_dir(home).join(SavedTimeFormat::FILE_NAME));
    }

    pub(super) fn format(&self) -> TimeFormat {
        self.format_path
            .as_deref()
            .and_then(|path| crowbar_fs::read_regular_bounded(path, SavedTimeFormat::MAX_BYTES).ok())
            .and_then(|bytes| serde_json::from_slice::<SavedTimeFormat>(&bytes).ok())
            .filter(|saved| saved.schema_version == SavedTimeFormat::SCHEMA)
            .map_or_default(|saved| saved.format)
    }

    pub(super) fn zone(&self) -> Result<&TimeZone, &'static str> {
        self.zone
            .as_ref()
            .ok_or("Lever could not read the machine's time zone.")
    }

    pub(super) fn zone_name(&self) -> Result<&str, &'static str> {
        Ok(self.zone()?.iana_name().unwrap_or(UTC))
    }

    fn zone_since(&self, created: i64, now: i64) -> i64 {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(&self.localtime)
            .ok()
            .filter(std::fs::Metadata::is_symlink)
            .map_or(now, |link| link.mtime().max(created.saturating_add(1)).min(now))
    }

    pub(super) fn refresh(&mut self) -> bool {
        let name = linked_zone(&self.localtime);
        if self.zone_name().ok() == name.as_deref() {
            return false;
        }
        let available = self.zone.is_some();
        self.zone = name.as_deref().and_then(zone_named);
        available || self.zone.is_some()
    }

    pub(super) fn local(&self, at: i64) -> Option<DateTime> {
        Some(self.zone.as_ref()?.to_datetime(Timestamp::from_second(at).ok()?))
    }

    pub(super) fn session_wait(&self, wait: &WaitWire) -> WaitWire {
        let mut clock = self.clone();
        clock.refresh();
        let format = clock.format();
        let mut wire = wait.clone();
        wire.note = wait.display_note(|at| {
            if clock.zone.is_some() {
                clock.stamp_in(at, false, format)
            } else {
                "local time unavailable".into()
            }
        });
        wire
    }

    pub(super) fn stamp(&self, at: i64, seconds: bool) -> String {
        self.stamp_in(at, seconds, self.format())
    }

    fn stamp_in(&self, at: i64, seconds: bool, format: TimeFormat) -> String {
        let Some(local) = self.local(at) else {
            return "a time outside the calendar".into();
        };
        let time = format.clock(
            local.hour() as u32,
            local.minute() as u32,
            seconds.then_some(local.second() as u32),
        );
        format!("{time} on {}", local.date())
    }

    pub(super) fn once(&self, at: i64) -> String {
        if self.zone.is_some() {
            format!("At {}", self.stamp(at, false))
        } else {
            "Local time unavailable".into()
        }
    }

    pub(super) fn label(&self, record: &WaitRecord, calendar: Option<&Calendar>) -> String {
        if let Some(calendar) = calendar {
            return calendar.rule.label(self.format());
        }
        if record.kind == "time"
            && !record.repeat
            && let Some(at) = record.next_at
        {
            let mut clock = self.clone();
            clock.refresh();
            return clock.once(at);
        }
        record.what.clone()
    }

    pub(super) fn event(&self, pending: &str, at: i64, now: i64) -> String {
        let late = now.saturating_sub(at).max(0);
        let local = self.zone.as_ref().map(|_| self.stamp(now, true));
        let mut details = serde_json::from_str::<serde_json::Map<String, Value>>(pending).unwrap_or_default();
        details.remove("date");
        details.insert("time".into(), json!(self.zone.as_ref().map(|_| self.stamp(at, true))));
        details.insert("now".into(), json!(local));
        details.insert("delivered_at".into(), json!(now));
        details.insert("late_by_seconds".into(), json!(late));
        let event = Value::Object(details);
        let status = if now < at {
            "The clock moved back after this reminder came.".into()
        } else if late == 0 {
            "This reminder is on time.".into()
        } else {
            format!("This reminder is {} late.", lateness(late))
        };
        let clock = local.map_or_else(
            || "Local time is unavailable.".into(),
            |time| format!("The local time is {time}."),
        );
        format!("{event}\n{clock} {status}")
    }
}

fn lateness(seconds: i64) -> String {
    [
        (seconds / 86_400, "day"),
        (seconds / 3600 % 24, "hour"),
        (seconds / 60 % 60, "minute"),
        (seconds % 60, "second"),
    ]
    .into_iter()
    .filter(|(n, _)| *n != 0)
    .map(|(n, unit)| format!("{n} {unit}{}", if n == 1 { "" } else { "s" }))
    .collect::<Vec<_>>()
    .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::later::schedule::parse_rfc3339;
    use proptest::prelude::*;

    fn zone(name: &str) -> Clock {
        Clock {
            zone: zone_named(name),
            ..Clock::default()
        }
    }

    fn utc(when: &str) -> i64 {
        parse_rfc3339(when).unwrap()
    }

    proptest! {
        #[test]
        fn calendar_times_follow_weekdays_across_skipped_and_repeated_hours(
            minute in 0_i64..60,
            weekdays in 1_u8..128,
            seconds in 0_i64..86400,
        ) {
            let clock = zone("America/New_York");
            for (sunday, before, after, transition_hour) in [
                ("2024-03-10T00:00Z", 5, 4, 2),
                ("2024-11-03T00:00Z", 4, 5, 1),
            ] {
                let midnight = utc(sunday);
                for (mask, hour) in [(weekdays | 64, transition_hour), (weekdays, 9)] {
                    let days = WaitDay::ALL.into_iter().enumerate().filter_map(|(i, day)| {
                        (mask & (1 << i) != 0).then_some(day)
                    }).collect::<Vec<_>>();
                    let calendar = Calendar::parse(&format!("{hour:02}:{minute:02}"), Some(&json!(days)), &clock).unwrap();
                    let mut from = midnight - 86_400 + seconds;
                    for day in -1_i64..=8 {
                        let index = (day + 6).rem_euclid(7);
                        let offset = if day < 0 || day == 0 && hour <= transition_hour { before } else { after };
                        let expected = midnight + 86400 * day + 3600 * (hour + offset) + 60 * minute;
                        if mask & (1 << index) != 0 && expected > from {
                            prop_assert_eq!(calendar.next(from, clock.zone().unwrap()), Some(expected));
                            prop_assert_eq!(calendar.next(expected - 1, clock.zone().unwrap()), Some(expected));
                            prop_assert!(calendar.next(expected, clock.zone().unwrap()).unwrap() > expected + 3600);
                            from = expected;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn nine_stays_nine_on_a_short_day_and_a_long_day() {
        let clock = zone("America/New_York");
        let calendar = Calendar::parse("09:00", None, &clock).unwrap();
        for (yesterday, hours) in [("2024-03-09T14:00Z", 23), ("2024-11-02T13:00Z", 25)] {
            let at = utc(yesterday);
            let next = calendar.next(at, clock.zone().unwrap()).unwrap();
            assert_eq!(next - at, hours * 3600);
            assert_eq!(clock.local(next).unwrap().hour(), 9);
            assert_eq!(calendar.next(next, clock.zone().unwrap()), Some(next + 86_400));
        }
    }

    #[test]
    fn a_gap_moves_by_its_size_and_a_missing_date_does_not_change_the_weekday() {
        let clock = zone("Australia/Lord_Howe");
        let calendar = Calendar::parse("02:15", None, &clock).unwrap();
        let next = calendar.next(utc("2024-10-05T14:00Z"), clock.zone().unwrap()).unwrap();
        assert_eq!(next, utc("2024-10-05T15:45Z"));
        assert_eq!(clock.stamp(next, false), "2:45 AM on 2024-10-06");
        let clock = zone("Pacific/Apia");
        let calendar = Calendar::parse("09:00", Some(&json!(["friday"])), &clock).unwrap();
        assert_eq!(
            calendar.next(utc("2011-12-23T19:00Z"), clock.zone().unwrap()),
            Some(utc("2012-01-05T19:00Z"))
        );
    }
}
