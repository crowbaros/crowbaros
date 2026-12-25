// SPDX-License-Identifier: MIT

use super::*;
use crate::ErrorKind;
use crate::watch::TimeFormatWatcher;
use chrono::NaiveTime;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::Duration;

fn choice(format: TimeFormat) -> TimeFormatChoice {
    TimeFormatChoice { format }
}

fn time(minutes: u32, second: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(minutes / 60, minutes % 60, second).unwrap()
}

#[test]
fn every_minute_of_the_day_reads_back_and_follows_the_style() {
    for format in TimeFormat::ALL {
        let mut seen = HashSet::new();
        for minutes in 0..1440 {
            let text = clock(format, &time(minutes, 0));
            let (digits, half) = match format {
                TimeFormat::TwelveHour => {
                    let (digits, half) = text.split_once(' ').unwrap();
                    (digits, Some(half))
                }
                TimeFormat::TwentyFourHour => (text.as_str(), None),
            };
            let (hour, minute) = digits.split_once(':').unwrap();
            assert_eq!(minute.len(), 2, "{text}");
            let shown: u32 = hour.parse().unwrap();
            let hour = match half {
                Some(half) => {
                    assert!((1..=12).contains(&shown) && !hour.starts_with('0'), "{text}");
                    assert!(matches!(half, "AM" | "PM"), "{text}");
                    shown % 12 + if half == "PM" { 12 } else { 0 }
                }
                None => {
                    assert_eq!(hour.len(), 2, "{text}");
                    shown
                }
            };
            assert_eq!(hour * 60 + minute.parse::<u32>().unwrap(), minutes, "{text}");
            assert!(seen.insert(text));
        }
    }
}

#[test]
fn seconds_follow_the_minutes_and_change_nothing_else() {
    for format in TimeFormat::ALL {
        for minutes in 0..1440 {
            for second in [0, 9, 59] {
                let at = time(minutes, second);
                let full = clock_with_seconds(format, &at);
                let (start, end) = full.split_at(full.rfind(':').unwrap());
                assert_eq!(&end[1..3], format!("{second:02}"));
                assert_eq!(format!("{start}{}", &end[3..]), clock(format, &at));
            }
        }
    }
}

#[test]
fn the_two_styles_read_as_designed() {
    let at = time(15 * 60 + 5, 9);
    assert_eq!(clock(TimeFormat::TwelveHour, &at), "3:05 PM");
    assert_eq!(clock(TimeFormat::TwentyFourHour, &at), "15:05");
    assert_eq!(clock_with_seconds(TimeFormat::TwelveHour, &at), "3:05:09 PM");
    assert_eq!(clock_with_seconds(TimeFormat::TwentyFourHour, &at), "15:05:09");
    assert_eq!(clock(TimeFormat::TwelveHour, &time(0, 0)), "12:00 AM");
    assert_eq!(clock(TimeFormat::TwelveHour, &time(720, 0)), "12:00 PM");
}

#[test]
fn reading_creates_nothing_and_a_choice_is_private_and_lasts() {
    let home = tempfile::tempdir().unwrap();
    let paths = TimeFormatPaths::in_dir(home.path().join("settings"));
    assert_eq!(get(&paths).unwrap().format, TimeFormat::TwelveHour);
    assert!(!paths.dir.exists());
    for format in TimeFormat::ALL.into_iter().chain(TimeFormat::ALL).rev() {
        assert_eq!(set(&paths, &choice(format)).unwrap(), choice(format));
        assert_eq!(
            get(&TimeFormatPaths::in_dir(paths.dir.clone())).unwrap(),
            choice(format)
        );
        let mode = fs::metadata(paths.dir.join(FILE_NAME)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_file_this_version_cannot_read_is_reported_and_left_alone() {
    let home = tempfile::tempdir().unwrap();
    let paths = TimeFormatPaths::in_dir(home.path().to_owned());
    let file = paths.dir.join(FILE_NAME);
    for bytes in [
        r#"{"schema_version":2,"format":"12-hour"}"#,
        r#"{"schema_version":1,"format":"13-hour"}"#,
        r#"{"schema_version":1,"format":"12-hour","zone":"UTC"}"#,
        r#"{"schema_version":1}"#,
        "broken",
        &" ".repeat(4097),
    ] {
        fs::write(&file, bytes).unwrap();
        for result in [get(&paths), set(&paths, &choice(TimeFormat::TwentyFourHour))] {
            assert_eq!(result.unwrap_err().kind, ErrorKind::CorruptState, "{bytes}");
        }
        assert_eq!(fs::read(&file).unwrap(), bytes.as_bytes());
    }
}

#[test]
fn a_subscriber_hears_the_first_save_each_change_and_a_recovery() {
    let home = tempfile::tempdir().unwrap();
    let paths = TimeFormatPaths::in_dir(home.path().join("settings"));
    let (tx, rx) = mpsc::channel();
    let _watch = TimeFormatWatcher::spawn_with(paths.clone(), move |next| tx.send(next).is_ok()).unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(next(), Ok(TimeFormat::TwelveHour));
    for format in TimeFormat::ALL.into_iter().chain(TimeFormat::ALL).rev().take(3) {
        set(&paths, &choice(format)).unwrap();
        assert_eq!(next(), Ok(format));
    }
    let file = paths.dir.join(FILE_NAME);
    crowbar_fs::write_private_atomic(&file, b"broken").unwrap();
    assert_eq!(next().unwrap_err().kind, ErrorKind::CorruptState);
    fs::remove_file(&file).unwrap();
    assert_eq!(next(), Ok(TimeFormat::TwelveHour));
}

#[test]
fn a_subscriber_hears_the_file_renamed_away_and_back() {
    let home = tempfile::tempdir().unwrap();
    let paths = TimeFormatPaths::in_dir(home.path().join("settings"));
    set(&paths, &choice(TimeFormat::TwentyFourHour)).unwrap();
    let (tx, rx) = mpsc::channel();
    let _watch = TimeFormatWatcher::spawn_with(paths.clone(), move |next| tx.send(next).is_ok()).unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(next(), Ok(TimeFormat::TwentyFourHour));
    let file = paths.dir.join(FILE_NAME);
    let kept = paths.dir.join("kept.json");
    fs::rename(&file, &kept).unwrap();
    assert_eq!(next(), Ok(TimeFormat::TwelveHour));
    fs::rename(&kept, &file).unwrap();
    assert_eq!(next(), Ok(TimeFormat::TwentyFourHour));
}
