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
    pub(crate) day: u32,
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

pub(crate) fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let (Some(first), Some(next)) = (
        NaiveDate::from_ymd_opt(year, month, 1),
        NaiveDate::from_ymd_opt(next_year, next_month, 1),
    ) else {
        return 0;
    };
    (next - first).num_days() as u32
}

/// Builds a 42-cell (6×7) Sunday-first month calendar grid, filling leading
/// days from the previous month and trailing days from the next month.
pub(crate) fn month_grid(year: i32, month: u32, today: NaiveDate) -> Vec<CalendarCell> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return Vec::new();
    };
    let leading = first.weekday().num_days_from_sunday() as usize;
    let total_days = days_in_month(year, month);
    let prev = CalendarMonth { year, month }.prev();
    let prev_days = days_in_month(prev.year, prev.month);

    let mut cells = Vec::with_capacity(42);
    for offset in (0..leading).rev() {
        let day = prev_days - offset as u32;
        let date = NaiveDate::from_ymd_opt(prev.year, prev.month, day);
        cells.push(CalendarCell {
            day,
            in_month: false,
            is_today: date == Some(today),
        });
    }
    for day in 1..=total_days {
        let date = NaiveDate::from_ymd_opt(year, month, day);
        cells.push(CalendarCell {
            day,
            in_month: true,
            is_today: date == Some(today),
        });
    }
    let next = CalendarMonth { year, month }.next();
    let mut next_day = 1u32;
    while cells.len() < 42 {
        let date = NaiveDate::from_ymd_opt(next.year, next.month, next_day);
        cells.push(CalendarCell {
            day: next_day,
            in_month: false,
            is_today: date == Some(today),
        });
        next_day += 1;
    }
    cells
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
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);

        let today = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        let grid = month_grid(2026, 11, today);
        assert_eq!(grid.len(), 42);
        assert!(grid[0].in_month);
        assert_eq!(grid[0].day, 1);
        let today_cells: Vec<_> = grid.iter().filter(|c| c.is_today).collect();
        assert_eq!(today_cells.len(), 1);
        assert_eq!(today_cells[0].day, 25);
        assert!(today_cells[0].in_month);
        assert!(!grid[30].in_month);
        assert_eq!(grid[30].day, 1);
    }
}
