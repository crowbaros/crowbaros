// SPDX-License-Identifier: MIT

use super::{ActionError, AppearancePaths, error, valid_revision};
use chrono::{Datelike, Days, Local, NaiveDate, NaiveTime, Timelike, Weekday};
use crowbar_theme::store::HistoryEntry;
use serde::{Deserialize, Serialize};

pub(crate) const HISTORY_PAGE_SIZE: usize = 30;
const HISTORY_PAGE_BYTES: usize = 192 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceHistoryArgs {
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub before: Option<u64>,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub on: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub at: Option<String>,
    #[serde(default)]
    pub agent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LookupStatus {
    Missing,
    Single,
    Choose,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryLookup {
    pub on: Option<String>,
    pub at: Option<String>,
    pub agent: bool,
    pub current_revision: u64,
    pub total: usize,
    pub status: LookupStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub next_before: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookup: Option<HistoryLookup>,
}

fn day(text: &str, today: NaiveDate) -> Result<NaiveDate, ActionError> {
    let date = match text.to_ascii_lowercase().as_str() {
        "today" => Some(today),
        "yesterday" => today.pred_opt(),
        name if name.len() >= 6
            && let Ok(weekday) = name.parse::<Weekday>() =>
        {
            today.checked_sub_days(Days::new(today.weekday().days_since(weekday).into()))
        }
        _ => NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .ok()
            .filter(|date| (1..=9999).contains(&date.year()) && date.to_string() == text),
    };
    date.ok_or_else(|| {
        ActionError::invalid_input(
            "Choose a local date as YYYY-MM-DD, today, yesterday or a full weekday name such as Friday.",
        )
    })
}

fn minute(text: &str) -> Result<NaiveTime, ActionError> {
    NaiveTime::parse_from_str(text, "%H:%M")
        .ok()
        .filter(|time| time.format("%H:%M").to_string() == text)
        .ok_or_else(|| ActionError::invalid_input("Use a local time from 00:00 to 23:59 as HH:MM."))
}

impl AppearanceHistoryArgs {
    fn read(&self, paths: &AppearancePaths) -> Result<HistoryPage, ActionError> {
        if let Some(before) = self.before {
            valid_revision(before)?;
        }
        let date = self
            .on
            .as_deref()
            .map(|on| day(on, Local::now().date_naive()))
            .transpose()?;
        let time = self.at.as_deref().map(minute).transpose()?;
        if time.is_some() && date.is_none() {
            return Err(ActionError::invalid_input(
                "Choose a day with 'on' when looking up a time.",
            ));
        }
        let store = paths.theme_store();
        if date.is_none() && !self.agent {
            let (entries, next_before) = store
                .appearance_history_page(self.before, HISTORY_PAGE_SIZE)
                .map_err(error)?;
            return Ok(HistoryPage {
                entries,
                next_before,
                lookup: None,
            });
        }
        let found = store
            .search_appearance_history(self.before, HISTORY_PAGE_SIZE, |entry| {
                (!self.agent || entry.from_agent)
                    && date.is_none_or(|on| {
                        entry.local_time.is_some_and(|local| {
                            local.date_naive() == on && time.is_none_or(|at| local.time().with_second(0) == Some(at))
                        })
                    })
            })
            .map_err(error)?;
        let status = match found.total {
            0 => LookupStatus::Missing,
            _ if found.entries.is_empty() => LookupStatus::End,
            1 => LookupStatus::Single,
            _ => LookupStatus::Choose,
        };
        Ok(HistoryPage {
            lookup: Some(HistoryLookup {
                on: date.map(|on| on.to_string()),
                at: self.at.clone(),
                agent: self.agent,
                current_revision: found.current_revision,
                total: found.total,
                status,
            }),
            entries: found.entries,
            next_before: found.next_before,
        })
    }
}

/// List local changes or find retained choices without opening images or acquiring the writer lock.
pub fn history(paths: &AppearancePaths, args: &AppearanceHistoryArgs) -> Result<HistoryPage, ActionError> {
    let mut page = args.read(paths)?;
    let mut bytes = 0;
    for (index, entry) in page.entries.iter().enumerate() {
        bytes += serde_json::to_vec_pretty(entry)
            .map_err(|e| ActionError::internal(e.to_string()))?
            .len();
        if bytes > HISTORY_PAGE_BYTES && index > 0 {
            page.entries.truncate(index);
            page.next_before = page.entries.last().map(|entry| entry.revision);
            break;
        }
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_recent_weekday_includes_today_and_crosses_month_and_year_boundaries() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        for (request, expected) in [
            ("today", "2027-01-01"),
            ("Friday", "2027-01-01"),
            ("YESTERDAY", "2026-12-31"),
            ("Thursday", "2026-12-31"),
            ("Wednesday", "2026-12-30"),
            ("tuesday", "2026-12-29"),
            ("Monday", "2026-12-28"),
            ("Sunday", "2026-12-27"),
            ("Saturday", "2026-12-26"),
            ("2024-02-29", "2024-02-29"),
        ] {
            assert_eq!(day(request, today).unwrap().to_string(), expected);
        }
        for request in [
            "2024-2-29",
            "2023-02-29",
            "0000-01-01",
            "Fri",
            "friday ",
            "yesterday morning",
        ] {
            assert!(day(request, today).is_err(), "{request}");
        }
    }
}
