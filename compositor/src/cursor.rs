//! The pointer's image: a client's cursor surface, a shape it named, or the
//! compositor's own. A drag can also show an icon beside the pointer.
//!
//! A client sets a cursor surface or shape while it has pointer focus or
//! owns the active drag. The compositor's own image comes back when
//! control changes hands. A null cursor surface hides the pointer.
//!
//! A shape, and the compositor's own pointer, are the cursor theme's images
//! where there is a theme, and a white square where there is none.
//!
//! The cursor is drawn at the pointer less its hotspot. The drag icon follows
//! the hotspot plus the icon's committed offset. Frames are drawn above any
//! client pixels that overlap them.

use crate::{State, geometry::Rect, model::cursor::Cursor, windows::intersects};

/// The pointer on one output, for a backend that shows it on a plane of its
/// own.
pub(crate) enum PointerImage {
    /// It is not on the output, or a client hid it.
    None,
    /// The compositor's own image, with its top-left corner on the output.
    Own {
        cursor: std::rc::Rc<crate::xcursor::CursorImage>,
        at: (i32, i32),
    },
    /// Drawn with the scene: a client's cursor surface or a drag icon, so
    /// that it covers no frame.
    Composited,
}

impl State {
    /// The theme's image of a shape as loaded, or else the arrow's. `None`
    /// where the theme has neither.
    pub(crate) fn cursor_image(&self, shape: u32) -> Option<std::rc::Rc<crate::xcursor::CursorImage>> {
        self.cursor_theme.image(shape)
    }

    /// The pointer on one output, as a cursor plane would show it.
    pub(crate) fn pointer_image(&self, output: u64) -> PointerImage {
        let Some(output) = self.outputs().iter().find(|o| o.number == output) else {
            return PointerImage::None;
        };
        if self.drag_icon().is_some() {
            return PointerImage::Composited;
        }
        let shape = match self.client_cursor() {
            None => crate::xcursor::DEFAULT_SHAPE,
            Some(Cursor::Shape(shape)) => shape,
            Some(Cursor::Hidden) => return PointerImage::None,
            Some(Cursor::Surface { .. }) => return PointerImage::Composited,
        };
        let cursor = self.cursor_theme.image_or_square_at_scale(shape, output.scale_120);
        let (x, y) = self.pointer_at();
        let px = |logical: i32| (i64::from(logical) * i64::from(output.scale_120) + 60).div_euclid(120) as i32;
        let at = (
            px((x as i32).saturating_sub(output.position.0)).saturating_sub(cursor.hotspot.0),
            px((y as i32).saturating_sub(output.position.1)).saturating_sub(cursor.hotspot.1),
        );
        let rect = Rect::new(at.0, at.1, cursor.image.width, cursor.image.height);
        let (width, height) = output.size;
        if !intersects(&rect, &Rect::new(0, 0, width, height)) {
            return PointerImage::None;
        }
        PointerImage::Own { cursor, at }
    }

    /// Loads cached cursor shapes and the fallback square for `scale_120`.
    pub(crate) fn load_cursors_for_scale(&mut self, scale_120: u32) {
        self.cursor_theme.load_scale(scale_120);
    }

    /// The client's cursor surface lost the pointer, or is gone: the
    /// compositor's own image is shown.
    pub(crate) fn reset_cursor(&mut self) {
        if self.take_client_cursor().is_some() {
            self.queue_redraw_all();
        }
    }
}
