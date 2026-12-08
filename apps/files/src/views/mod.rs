// SPDX-License-Identifier: MIT
//! Pure GPUI view modules reading cached state snapshots from [`crate::controller::FilesController`].
//! No module under `views/` performs filesystem I/O or spawns external processes.

pub(crate) mod header;
pub(crate) mod inspector;
pub(crate) mod overlays;
pub(crate) mod panes;
pub(crate) mod sidebar;

pub(crate) const GRID_PADDING: f32 = 14.;
pub(crate) const GRID_TILE: f32 = 124.;
pub(crate) const GRID_GAP: f32 = 10.;

/// How many tiles a row of Grid holds in a pane `width` wide, as its layout wraps them.
pub(crate) fn grid_columns(width: f32) -> usize {
    let room = width - 2. * GRID_PADDING + GRID_GAP;
    ((room / (GRID_TILE + GRID_GAP)).floor() as usize).max(1)
}
