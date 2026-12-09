use crate::geometry::Rect;

/// The offer holds geometry only. Pixels are rendered when the client supplies its buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub(crate) output: u64,
    pub(crate) output_size: (i32, i32),
    pub(crate) scale: u32,
    pub(crate) pixels: Rect,
    pub(crate) cursor: bool,
}
