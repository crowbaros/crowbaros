// SPDX-License-Identifier: MIT
//! Pure GPUI view modules reading cached state snapshots from [`crate::controller::FilesController`].
//! No module under `views/` performs filesystem I/O or spawns external processes.

pub mod header;
pub mod inspector;
pub mod overlays;
pub mod panes;
pub mod sidebar;

pub const GRID_PADDING: f32 = 14.;
pub const GRID_TILE: f32 = 124.;
pub const GRID_GAP: f32 = 10.;

/// How many tiles a row of Grid holds in a pane `width` wide, as its layout wraps them.
pub fn grid_columns(width: f32) -> usize {
    let room = width - 2. * GRID_PADDING + GRID_GAP;
    ((room / (GRID_TILE + GRID_GAP)).floor() as usize).max(1)
}
