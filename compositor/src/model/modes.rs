use crate::{geometry::Rect, model::scene::FRAME_WIDTH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Floating,
    Maximized,
    Fullscreen,
    Left,
    Right,
}

/// Where a mode puts a window's geometry in `area`, the room the shell's
/// layers leave, with fullscreen covering `full`. `None` for floating.
pub(crate) fn mode_rect_in(area: Rect, full: Rect, mode: Mode, split: Option<(i32, i32)>) -> Option<Rect> {
    let inside = |rect: Rect| {
        Rect::new(
            rect.x + FRAME_WIDTH,
            rect.y + FRAME_WIDTH,
            (rect.width - 2 * FRAME_WIDTH).max(1),
            (rect.height - 2 * FRAME_WIDTH).max(1),
        )
    };
    let left = split
        .filter(|(_, width)| *width > 0)
        .map_or(area.width / 2, |(left, width)| {
            ((i64::from(left) * i64::from(area.width) + i64::from(width) / 2) / i64::from(width)) as i32
        });
    match mode {
        Mode::Floating => None,
        Mode::Maximized => Some(inside(area)),
        Mode::Fullscreen => Some(full),
        Mode::Left => Some(inside(Rect::new(area.x, area.y, left, area.height))),
        Mode::Right => Some(inside(Rect::new(area.x + left, area.y, area.width - left, area.height))),
    }
}
