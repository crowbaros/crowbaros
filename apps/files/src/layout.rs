// SPDX-License-Identifier: MIT
//! The measures of Grid, which the pane that draws it and the keys that step through it share.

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
