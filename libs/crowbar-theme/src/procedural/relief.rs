// SPDX-License-Identifier: MIT

use super::{Frame, field::filled};

#[derive(Clone, Copy, Default)]
pub(super) struct Surface<M> {
    pub(super) height: f32,
    pub(super) material: M,
}

pub(super) fn shade<M: Copy + Default>(
    frame: &Frame<'_>,
    mut sample: impl FnMut(usize, &mut [Surface<M>]) -> Option<()>,
    mut light: impl FnMut(usize, usize, M, f32, f32),
) -> Option<()> {
    let mut above = filled(frame.width, Surface::default())?;
    let mut line = filled(frame.width, Surface::default())?;
    let mut below = filled(frame.width, Surface::default())?;
    sample(0, &mut line)?;
    for row in 0..frame.height {
        frame.check()?;
        if row + 1 < frame.height {
            sample(row + 1, &mut below)?;
        }
        let top = if row == 0 { &line } else { &above };
        let bottom = if row + 1 == frame.height { &line } else { &below };
        let dy = if row == 0 || row + 1 == frame.height { 1.0 } else { 2.0 } / frame.full_height;
        for col in 0..frame.width {
            let left = col.saturating_sub(1);
            let right = (col + 1).min(frame.width - 1);
            let dx = (right - left).max(1) as f32 / frame.full_height;
            let slope_x = (line[right].height - line[left].height) / dx;
            let slope_y = (bottom[col].height - top[col].height) / dy;
            light(row, col, line[col].material, slope_x, slope_y);
        }
        std::mem::swap(&mut above, &mut line);
        std::mem::swap(&mut line, &mut below);
    }
    Some(())
}
