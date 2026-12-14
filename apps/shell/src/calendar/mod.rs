// SPDX-License-Identifier: MIT
//! Month calendar grid math and co-located bar clock popover view.

pub(crate) mod view;

#[cfg(test)]
mod interaction_tests;

pub(crate) use view::{CalendarPopover, toggle};

use chrono::{Datelike, Local, NaiveDate};

pub(crate) const WEEKDAY_HEADERS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
pub(crate) const TIMER_PRESETS_SECS: [u32; 4] = [60, 300, 600, 1500];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CalendarCell {
    pub(crate) date: NaiveDate,
    pub(crate) in_month: bool,
    pub(crate) is_today: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CalendarMonth {
    pub(crate) year: i32,
    pub(crate) month: u32,
}

impl CalendarMonth {
    pub(crate) fn current() -> Self {
        let today = Local::now().date_naive();
        Self {
            year: today.year(),
            month: today.month(),
        }
    }

    pub(crate) fn prev(self) -> Self {
        if self.month <= 1 {
            Self {
                year: self.year - 1,
                month: 12,
            }
        } else {
            Self {
                year: self.year,
                month: self.month - 1,
            }
        }
    }

    pub(crate) fn next(self) -> Self {
        if self.month >= 12 {
            Self {
                year: self.year + 1,
                month: 1,
            }
        } else {
            Self {
                year: self.year,
                month: self.month + 1,
            }
        }
    }

    pub(crate) fn title(self) -> String {
        let name = match self.month {
            1 => "January",
            2 => "February",
            3 => "March",
            4 => "April",
            5 => "May",
            6 => "June",
            7 => "July",
            8 => "August",
            9 => "September",
            10 => "October",
            11 => "November",
            12 => "December",
            _ => "Month",
        };
        format!("{name} {}", self.year)
    }
}

/// Builds a Sunday-first month calendar with six complete weeks.
pub(crate) fn month_grid(year: i32, month: u32, today: NaiveDate) -> Vec<CalendarCell> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return Vec::new();
    };
    let leading = first.weekday().num_days_from_sunday();
    let Some(start) = first.checked_sub_days(chrono::Days::new(leading.into())) else {
        return Vec::new();
    };
    start
        .iter_days()
        .take(42)
        .map(|date| CalendarCell {
            date,
            in_month: date.month() == month,
            is_today: date == today,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_navigation_wraps_across_year_boundaries() {
        let jan = CalendarMonth { year: 2026, month: 1 };
        assert_eq!(jan.prev(), CalendarMonth { year: 2025, month: 12 });
        let dec = CalendarMonth { year: 2026, month: 12 };
        assert_eq!(dec.next(), CalendarMonth { year: 2027, month: 1 });
        assert_eq!(jan.title(), "January 2026");
    }

    #[test]
    fn leap_year_and_month_grid_highlight_today() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        for (year, count) in [(2024, 29), (2026, 28)] {
            assert_eq!(
                month_grid(year, 2, today).iter().filter(|cell| cell.in_month).count(),
                count
            );
        }
        let grid = month_grid(2026, 11, today);
        assert_eq!(grid.len(), 42);
        assert!(grid[0].in_month);
        assert_eq!(grid[0].date.day(), 1);
        let today_cells: Vec<_> = grid.iter().filter(|c| c.is_today).collect();
        assert_eq!(today_cells.len(), 1);
        assert_eq!(today_cells[0].date.day(), 25);
        assert!(today_cells[0].in_month);
        assert!(!grid[30].in_month);
        assert_eq!(grid[30].date.day(), 1);
    }
}
