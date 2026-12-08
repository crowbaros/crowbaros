use crate::model::ids::SurfaceId;

/// What the pointer looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cursor {
    /// A client hid it.
    Hidden,
    /// A client's surface, with the hotspot in its own coordinates.
    Surface { surface: SurfaceId, hotspot: (i32, i32) },
    /// A shape a client named: `wp_cursor_shape_device_v1.shape`.
    Shape(u32),
}
