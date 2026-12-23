// SPDX-License-Identifier: MIT
//! The measures of Grid, which the pane that draws it and the keys that step through it share, and
//! where a pane's items are on screen.

use crowbar_ui::UiPalette;
use gpui::{Bounds, Pixels, Point, ScrollHandle, point, px};
use std::ops::Range;

pub(crate) const INSPECTOR: f32 = 280.;

pub(crate) fn sidebar(picker: bool) -> f32 {
    if picker { 172. } else { 204. }
}

pub(crate) const GRID_PADDING: f32 = 14.;
pub(crate) const GRID_TILE: f32 = 124.;
pub(crate) const GRID_GAP: f32 = 10.;

/// How many tiles a row of Grid holds in a pane `width` wide, as its layout wraps them.
pub(crate) fn grid_columns(width: f32) -> usize {
    let room = width - 2. * GRID_PADDING + GRID_GAP;
    ((room / (GRID_TILE + GRID_GAP)).floor() as usize).max(1)
}

pub(crate) const ROW_GAP: f32 = 1.;

pub(crate) const MENU_MARGIN: f32 = 4.;

const MENU_BESIDE: f32 = 240.;
const MENU_BESIDE_LEAST: f32 = 80.;
const MENU_INSET: f32 = 12.;

pub(crate) fn beside_menu(item: Bounds<Pixels>, menu: Pixels, window: Pixels, p: UiPalette) -> Bounds<Pixels> {
    let mut clear = item;
    clear.size.width = item.size.width.min(p.grow(MENU_BESIDE));
    let room = window - menu - px(2. * MENU_MARGIN) - item.left();
    if item.left() < menu + px(MENU_MARGIN) && room >= p.grow(MENU_BESIDE_LEAST) {
        clear.size.width = clear.size.width.min(room);
    }
    clear
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneSpot {
    Item(usize),
    Folder,
}

#[derive(Default)]
pub(crate) struct PaneScroll {
    pub(crate) items: ScrollHandle,
    pub(crate) columns: ScrollHandle,
}

impl PaneScroll {
    fn view(&self, in_columns: bool) -> Bounds<Pixels> {
        let items = self.items.bounds();
        if in_columns {
            items.intersect(&self.columns.bounds())
        } else {
            items
        }
    }

    pub(crate) fn spot_at(&self, in_columns: bool, at: Point<Pixels>) -> Option<PaneSpot> {
        if self.view(in_columns).contains(&at) {
            let at = at - self.items.offset();
            let covers = |row: Bounds<Pixels>| row.dilate(px(ROW_GAP / 2.)).contains(&at);
            let item = (0..self.items.children_count()).find(|&ix| self.items.bounds_for_item(ix).is_some_and(covers));
            return Some(item.map_or(PaneSpot::Folder, PaneSpot::Item));
        }
        let last = self.columns.children_count().checked_sub(1)?;
        let end = self.columns.bounds_for_item(last)?.right() + self.columns.offset().x;
        (in_columns && self.columns.bounds().contains(&at) && at.x >= end).then_some(PaneSpot::Folder)
    }

    fn reveal_column(&self, in_columns: bool) -> (Bounds<Pixels>, Point<Pixels>) {
        let mut view = self.items.bounds();
        if !in_columns {
            return (view, Point::default());
        }
        let strip = self.columns.bounds();
        let shift = point(
            into_view(view.left()..view.right(), strip.left()..strip.right()),
            px(0.),
        );
        self.columns.set_offset(self.columns.offset() + shift);
        view.origin += shift;
        (view.intersect(&strip), shift)
    }

    pub(crate) fn reveal_folder(&self, in_columns: bool) -> Point<Pixels> {
        let (view, _) = self.reveal_column(in_columns);
        view.origin + point(px(MENU_INSET), px(MENU_INSET))
    }

    pub(crate) fn reveal(&self, in_columns: bool, ix: usize) -> Bounds<Pixels> {
        let mut item = self.items.bounds_for_item(ix).unwrap_or(self.items.bounds());
        let (view, shift) = self.reveal_column(in_columns);
        item.origin += shift + self.items.offset();
        let shift = point(px(0.), into_view(item.top()..item.bottom(), view.top()..view.bottom()));
        self.items.set_offset(self.items.offset() + shift);
        item.origin += shift;
        item.intersect(&view)
    }
}

fn into_view(item: Range<Pixels>, view: Range<Pixels>) -> Pixels {
    if item.start < view.start || item.end - item.start > view.end - view.start {
        view.start - item.start
    } else if item.end > view.end {
        view.end - item.end
    } else {
        px(0.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_moves_no_further_than_puts_it_in_view() {
        for (start, length, height) in
            (-12..=24).flat_map(|s| (1..=8).flat_map(move |l| (1..=12).map(move |h| (s, l, h))))
        {
            let at = |value: i32| px(value as f32);
            let moved = into_view(at(start)..at(start + length), at(0)..at(height));
            let shown = at(start) + moved;
            let case = format!("{length} at {start} in {height}");
            if length > height {
                assert_eq!(shown, px(0.), "{case}");
            } else {
                assert!(shown >= px(0.) && shown + at(length) <= at(height), "{case}: {shown}");
                let nearest = at(start.clamp(0, height - length));
                assert_eq!(shown, nearest, "{case}");
            }
        }
    }
}
