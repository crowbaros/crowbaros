// SPDX-License-Identifier: MIT
//! The person's choice of 12-hour or 24-hour time, and the one way a time of day is written for them.

use crate::ActionError;
use crate::settings_store::{self, StoreSpec};
use chrono::Timelike;
pub use crowbar_protocol::launcher::TimeFormat;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[cfg(test)]
mod tests;

pub(crate) const FILE_NAME: &str = "time-format.json";
const LOCK_NAME: &str = "time-format.lock";

const STORE: StoreSpec = StoreSpec {
    title: "Time format settings",
    noun: "time format settings",
    temp_prefix: "time-format",
    max_bytes: 4 * 1024,
    expected_schema: 1,
    write_denied_hint: None,
    save_failed_hint: None,
    lock_conflict_msg: "Another time format save is in progress. Try again.",
};

/// Write a time of day as the person reads it: `3:05 PM` or `15:05`.
pub fn clock(format: TimeFormat, at: &impl Timelike) -> String {
    written(format, at, "")
}

/// [`clock`] to the second: `3:05:09 PM` or `15:05:09`.
pub fn clock_with_seconds(format: TimeFormat, at: &impl Timelike) -> String {
    written(format, at, &format!(":{:02}", at.second()))
}

fn written(format: TimeFormat, at: &impl Timelike, seconds: &str) -> String {
    let minute = at.minute();
    match format {
        TimeFormat::TwelveHour => {
            let (afternoon, hour) = at.hour12();
            let half = if afternoon { "PM" } else { "AM" };
            format!("{hour}:{minute:02}{seconds} {half}")
        }
        TimeFormat::TwentyFourHour => format!("{:02}:{minute:02}{seconds}", at.hour()),
    }
}

/// Storage belongs to the person, including when the launcher reads it for the shell.
#[derive(Clone)]
pub struct TimeFormatPaths {
    pub(crate) dir: PathBuf,
}

impl TimeFormatPaths {
    pub fn for_user() -> Result<Self, ActionError> {
        Ok(Self::in_dir(settings_store::user_crowbar_config_dir()?))
    }

    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }
}

/// The reply to both actions and the arguments to [`set`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeFormatChoice {
    pub format: TimeFormat,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeFormatGetArgs {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema_version: u32,
    format: TimeFormat,
}

/// The saved choice, or 12-hour before the first save.
pub fn get(paths: &TimeFormatPaths) -> Result<TimeFormatChoice, ActionError> {
    let saved = settings_store::load_bounded_json(
        &STORE,
        &paths.dir.join(FILE_NAME),
        |saved: &Saved| saved.schema_version,
        |_| Ok(()),
    )?;
    Ok(TimeFormatChoice {
        format: saved.map_or_else(TimeFormat::default, |saved| saved.format),
    })
}

/// Save the choice. A file this version cannot read is left as it was.
pub fn set(paths: &TimeFormatPaths, choice: &TimeFormatChoice) -> Result<TimeFormatChoice, ActionError> {
    let _lock = settings_store::open_and_acquire_lock(&STORE, &paths.dir, &paths.dir.join(LOCK_NAME))?;
    if get(paths)? != *choice {
        let saved = Saved {
            schema_version: STORE.expected_schema,
            format: choice.format,
        };
        let bytes =
            serde_json::to_vec(&saved).map_err(|_| ActionError::internal("Cannot encode time format settings."))?;
        crowbar_fs::write_private_atomic(&paths.dir.join(FILE_NAME), &bytes)
            .map_err(|error| settings_store::write_error(&STORE, &paths.dir, error))?;
    }
    Ok(*choice)
}
