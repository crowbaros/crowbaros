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

/// The space between a menu and the item it opens beside, or the edge of the window.
pub(crate) const MENU_MARGIN: f32 = 4.;

const MENU_BESIDE: f32 = 240.;
const MENU_BESIDE_LEAST: f32 = 80.;

/// The part of an item that stays clear of the menu that opens beside it. A row of List is as wide
/// as its pane, so the menu covers the rest of it. Where neither side has room for the whole menu,
/// less of the item stays clear, down to its mark, its icon and the start of its name. Where even
/// that does not fit, the menu covers part of the item to stay in the window.
pub(crate) fn beside_menu(item: Bounds<Pixels>, menu: Pixels, window: Pixels, p: UiPalette) -> Bounds<Pixels> {
    let mut clear = item;
    clear.size.width = item.size.width.min(p.grow(MENU_BESIDE));
    let room = window - menu - px(2. * MENU_MARGIN) - item.left();
    if item.left() < menu + px(MENU_MARGIN) && room >= p.grow(MENU_BESIDE_LEAST) {
        clear.size.width = clear.size.width.min(room);
    }
    clear
}

/// How far a pane is scrolled: its items, and in Columns the strip their column stands in.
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

    /// The item drawn at `at`, if the pane shows one there.
    pub(crate) fn item_at(&self, in_columns: bool, at: Point<Pixels>) -> Option<usize> {
        if !self.view(in_columns).contains(&at) {
            return None;
        }
        let at = at - self.items.offset();
        (0..self.items.children_count()).find(|&ix| self.items.bounds_for_item(ix).is_some_and(|b| b.contains(&at)))
    }

    /// Scrolls just far enough to show an item, and returns where the next frame draws it.
    pub(crate) fn reveal(&self, in_columns: bool, ix: usize) -> Bounds<Pixels> {
        let mut view = self.items.bounds();
        let mut item = self.items.bounds_for_item(ix).unwrap_or(view);
        if in_columns {
            let strip = self.columns.bounds();
            let shift = point(
                into_view(view.left()..view.right(), strip.left()..strip.right()),
                px(0.),
            );
            self.columns.set_offset(self.columns.offset() + shift);
            view.origin += shift;
            item.origin += shift;
            view = view.intersect(&strip);
        }
        item.origin += self.items.offset();
        let shift = point(px(0.), into_view(item.top()..item.bottom(), view.top()..view.bottom()));
        self.items.set_offset(self.items.offset() + shift);
        item.origin += shift;
        item.intersect(&view)
    }
}

/// How far `item` has to move to be in `view`. One that does not fit shows its start.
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
