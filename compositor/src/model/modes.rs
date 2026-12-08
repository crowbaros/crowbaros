use crate::{geometry::Rect, model::scene::FRAME_WIDTH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Floating,
    Maximized,
    Fullscreen,
    /// The left half of the output's usable area.
    Left,
    /// The right half.
    Right,
}

/// Where a mode puts a window's geometry in `area`, the room the shell's
/// layers leave, with fullscreen covering `full`. `None` for floating.
pub(crate) fn mode_rect_in(area: Rect, full: Rect, mode: Mode) -> Option<Rect> {
    let inside = |rect: Rect| {
        Rect::new(
            rect.x + FRAME_WIDTH,
            rect.y + FRAME_WIDTH,
            (rect.width - 2 * FRAME_WIDTH).max(1),
            (rect.height - 2 * FRAME_WIDTH).max(1),
        )
    };
    match mode {
        Mode::Floating => None,
        Mode::Maximized => Some(inside(area)),
        Mode::Fullscreen => Some(full),
        Mode::Left => Some(inside(Rect::new(area.x, area.y, area.width / 2, area.height))),
        Mode::Right => {
            let half = area.width / 2;
            Some(inside(Rect::new(area.x + half, area.y, area.width - half, area.height)))
        }
    }
}
