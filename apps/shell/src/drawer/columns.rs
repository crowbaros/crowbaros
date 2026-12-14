// SPDX-License-Identifier: MIT
use super::style;
use crate::drawer_place::{DrawerColumns, MIN_WIDTH};
use gpui::Pixels;
use std::num::NonZeroU16;

const MIN_THREADS: f32 = 224.;
const THREE_COLUMNS_FROM: f32 = 1024.;
pub(super) const STEP: f32 = 16.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Column {
    Threads,
    Review,
}

impl Column {
    pub(super) fn set(self, columns: &mut DrawerColumns, width: Option<f32>) {
        let value = width.and_then(|width| NonZeroU16::new(width.round() as u16));
        match self {
            Self::Threads => columns.threads = value,
            Self::Review => columns.review = value,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Divider {
    pub(super) column: Column,
    pub(super) x: f32,
    pub(super) width: f32,
    pub(super) min: f32,
    pub(super) max: f32,
}

impl Divider {
    pub(super) fn moved(self, right: f32) -> f32 {
        let width = match self.column {
            Column::Threads => self.width + right,
            Column::Review => self.width - right,
        };
        width.round().clamp(self.min, self.max)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Grab {
    Drawer {
        start: Pixels,
        width: f32,
    },
    Column {
        start: Pixels,
        divider: Divider,
        width: f32,
    },
}

impl Grab {
    pub(super) fn preview(self, columns: &mut DrawerColumns) {
        if let Self::Column { divider, width, .. } = self {
            divider.column.set(columns, Some(width));
        }
    }
}

pub(super) struct Columns {
    pub(super) threads: Option<Divider>,
    pub(super) review: Option<Divider>,
    pub(super) parent_width: f32,
    pub(super) main_width: f32,
}

impl Columns {
    pub(super) fn fit(viewport: f32, beside: bool, saved: DrawerColumns) -> Self {
        let beside = beside && viewport >= style::WIDE_FROM;
        let list_from = if beside { THREE_COLUMNS_FROM } else { style::WIDE_FROM };
        let threads = (viewport >= list_from).then(|| {
            let max = viewport - if beside { style::WIDE_FROM } else { MIN_WIDTH };
            let width = saved
                .threads
                .map_or(style::SIDEBAR_WIDTH, |n| f32::from(n.get()))
                .clamp(MIN_THREADS, max);
            Divider {
                column: Column::Threads,
                x: width,
                width,
                min: MIN_THREADS,
                max,
            }
        });
        let room = viewport - threads.map_or(0., |d| d.width);
        let review = beside.then(|| {
            let max = room - MIN_WIDTH;
            let width = saved
                .review
                .map_or_else(|| (room * 0.5).ceil(), |n| f32::from(n.get()))
                .clamp(MIN_WIDTH, max);
            Divider {
                column: Column::Review,
                x: viewport - width,
                width,
                min: MIN_WIDTH,
                max,
            }
        });
        let main_width = review.map_or(room, |d| d.width);
        Self {
            threads,
            review,
            parent_width: room - main_width,
            main_width,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_the_columns_never_spends_the_preference_on_a_temporary_limit() {
        let saved = DrawerColumns {
            threads: NonZeroU16::new(334),
            review: NonZeroU16::new(592),
        };
        for viewport in [1640., 1120., 1040., 1024., 960., 760., 427., 1640.] {
            let frame = Columns::fit(viewport, true, saved);
            assert_eq!(frame.threads.is_some(), viewport >= 1024.);
            assert_eq!(frame.review.is_some(), viewport >= 760.);
            assert!(frame.main_width >= MIN_WIDTH);
            if let Some(d) = frame.review {
                assert!(frame.parent_width >= MIN_WIDTH);
                assert_eq!(d.x + frame.main_width, viewport);
                assert_eq!(d.moved(-10000.), d.max);
                assert_eq!(d.moved(10000.), d.min);
            }
            if let Some(d) = frame.threads {
                assert_eq!(d.moved(-10000.), d.min);
                assert_eq!(d.moved(10000.), d.max);
                assert_eq!(d.width + frame.parent_width + frame.main_width, viewport);
            }
            if viewport > 1600. {
                assert_eq!(frame.threads.unwrap().width, 334.);
                assert_eq!(frame.main_width, 592.);
            }
        }
    }

    #[test]
    fn the_review_divides_the_room_evenly_until_the_person_chooses_a_width() {
        let mut saved = DrawerColumns::default();
        let fit = |saved| Columns::fit(1401., true, saved);
        assert_eq!(fit(saved).parent_width, 556.);
        assert_eq!(fit(saved).main_width, 557.);
        Column::Threads.set(&mut saved, Some(321.));
        Column::Review.set(&mut saved, Some(500.));
        assert_eq!(fit(saved).parent_width, 580.);
        Column::Review.set(&mut saved, None);
        assert_eq!(fit(saved).main_width, 540.);
        assert_eq!(fit(saved).threads.unwrap().width, 321.);
        let single = Columns::fit(760., false, saved);
        assert!(single.review.is_none());
        assert_eq!(single.main_width, 439.);
        assert_eq!(single.threads.unwrap().moved(100.), 400.);
    }
}
