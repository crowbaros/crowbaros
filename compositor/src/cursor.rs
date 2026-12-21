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
use fulcrum_wire::protocol::cursor_shape_v1::wp_cursor_shape_device_v1::shape;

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

/// Converts a logical desktop coordinate relative to an output's origin into
/// physical pixels at `scale_120`, preserving subpixel logical precision.
pub(crate) fn scale_point(coord: f64, origin: i32, scale_120: u32) -> i32 {
    ((coord - f64::from(origin)) * f64::from(scale_120) / f64::from(crate::model::output::SCALE_ONE))
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

impl State {
    pub(crate) fn cursor_protected(&self) -> bool {
        self.locked() || self.ask_takes_pointer()
    }

    fn active_cursor_theme(&self) -> &crate::xcursor::CursorTheme {
        self.cursor_theme.active(self.cursor_protected())
    }

    pub(crate) fn cursor_serial(&self) -> u64 {
        self.cursor_theme.serial(self.cursor_protected())
    }

    /// The theme's image of a shape as loaded at scale 1, or else the arrow's.
    /// `None` where the theme has neither.
    pub(crate) fn cursor_image(&self, shape: u32) -> Option<std::rc::Rc<crate::xcursor::CursorImage>> {
        self.active_cursor_theme().image(shape)
    }

    /// The theme's image of a shape as loaded at `scale_120`, or else the
    /// arrow's. `None` where the theme has neither.
    pub(crate) fn cursor_image_at_scale(
        &self,
        shape: u32,
        scale_120: u32,
    ) -> Option<std::rc::Rc<crate::xcursor::CursorImage>> {
        self.active_cursor_theme().image_at_scale(shape, scale_120)
    }

    pub(crate) fn own_cursor_shape(&self) -> u32 {
        use crate::model::{
            frame::{self, Part},
            grabs::Grab,
        };
        match self.pointer_grab() {
            Some(Grab::Control { .. }) => shape::POINTER,
            Some(Grab::Resize { edges, .. }) => frame::cursor(edges),
            Some(_) => crate::xcursor::DEFAULT_SHAPE,
            None => match self.frame_under_pointer() {
                Some((_, Part::Resize(edges))) => frame::cursor(edges),
                Some((_, Part::Move)) | None => crate::xcursor::DEFAULT_SHAPE,
                Some(_) => shape::POINTER,
            },
        }
    }

    pub(crate) fn output_cursor(&self) -> Option<Cursor> {
        if self.starting_screensaver() {
            Some(Cursor::Shape(shape::PROGRESS))
        } else {
            self.client_cursor()
        }
    }

    /// The pointer on one output, as a cursor plane would show it.
    pub(crate) fn pointer_image(&self, output: u64) -> PointerImage {
        if self.showing_idle_art() {
            return PointerImage::None;
        }
        let Some(output) = self.outputs().iter().find(|o| o.number == output) else {
            return PointerImage::None;
        };
        if self.drag_icon().is_some() {
            return PointerImage::Composited;
        }
        let shape = match self.output_cursor() {
            None => self.own_cursor_shape(),
            Some(Cursor::Shape(shape)) => shape,
            Some(Cursor::Hidden) => return PointerImage::None,
            Some(Cursor::Surface { .. }) => return PointerImage::Composited,
        };
        let cursor = self
            .active_cursor_theme()
            .image_or_square_at_scale(shape, output.scale_120);
        let (x, y) = self.pointer_at();
        let at = (
            scale_point(x, output.position.0, output.scale_120).saturating_sub(cursor.hotspot.0),
            scale_point(y, output.position.1, output.scale_120).saturating_sub(cursor.hotspot.1),
        );
        let rect = Rect::new(at.0, at.1, cursor.image.width, cursor.image.height);
        let (width, height) = output.size;
        if !intersects(&rect, &Rect::new(0, 0, width, height)) {
            return PointerImage::None;
        }
        PointerImage::Own { cursor, at }
    }

    /// The client's cursor surface lost the pointer, or is gone: the
    /// compositor's own image is shown.
    pub(crate) fn reset_cursor(&mut self) {
        if self.take_client_cursor().is_some() {
            self.queue_redraw_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::shares::InputSource, seat::SUPER};

    #[test]
    fn super_scroll_pins_rendered_cursor_hotspot_across_all_scales_edges_and_offset_outputs() {
        let mut state = State::new().unwrap();
        let primary = state.add_output("DP-1", (1920, 1080), 60_000);
        let secondary = state.add_output("HDMI-A-1", (1920, 1080), 60_000);

        for (target_output, start_phys_x, start_phys_y) in [
            (primary, 0, 0),
            (primary, 106, 53),
            (primary, 960, 540),
            (primary, 1919, 1079),
            (secondary, 0, 0),
            (secondary, 106, 53),
            (secondary, 960, 540),
            (secondary, 1919, 1079),
        ] {
            state.set_output_scale(primary, 120).unwrap();
            state.set_output_scale(secondary, 120).unwrap();
            let origin = state
                .outputs()
                .iter()
                .find(|o| o.number == target_output)
                .unwrap()
                .position;
            state.pointer_moved_at(
                f64::from(origin.0 + start_phys_x),
                f64::from(origin.1 + start_phys_y),
                1,
            );
            state.handle_key_from(InputSource::Human, SUPER[0], true, 2);

            for step in 1..=40 {
                state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 2 + step);
                let expected_scale = 120 + step * 6;
                let output = state.outputs().iter().find(|o| o.number == target_output).unwrap();
                assert_eq!(output.scale_120, expected_scale);
                let PointerImage::Own { cursor, at } = state.pointer_image(target_output) else {
                    panic!("expected Own cursor on output {target_output} at scale {expected_scale}");
                };
                assert_eq!(
                    (at.0 + cursor.hotspot.0, at.1 + cursor.hotspot.1),
                    (start_phys_x, start_phys_y),
                    "upward drift on output {target_output} from ({start_phys_x},{start_phys_y}) at scale {expected_scale}"
                );
            }

            for step in 1..=40 {
                state.pointer_axis_from(InputSource::Human, 0.0, 15.0, 50 + step);
                let expected_scale = 360 - step * 6;
                let output = state.outputs().iter().find(|o| o.number == target_output).unwrap();
                assert_eq!(output.scale_120, expected_scale);
                let PointerImage::Own { cursor, at } = state.pointer_image(target_output) else {
                    panic!("expected Own cursor on output {target_output} at scale {expected_scale}");
                };
                assert_eq!(
                    (at.0 + cursor.hotspot.0, at.1 + cursor.hotspot.1),
                    (start_phys_x, start_phys_y),
                    "downward drift on output {target_output} from ({start_phys_x},{start_phys_y}) at scale {expected_scale}"
                );
            }

            state.handle_key_from(InputSource::Human, SUPER[0], false, 100);
        }
    }
}
