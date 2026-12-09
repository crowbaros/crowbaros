use std::collections::VecDeque;

use crate::{geometry::Rect, model::scene::Element};

/// An element as drawn: for a surface, with the count of its commits then.
pub(crate) type Drawn = (Element, u64);

/// What one output's frames changed.
#[derive(Clone, Default)]
pub(crate) struct DamageTracker {
    /// The last scene drawn: its size, background, and elements.
    pub(crate) last: Option<((i32, i32), u32, Vec<Drawn>)>,
    /// Each frame's damage, the newest first.
    pub(crate) history: VecDeque<Vec<Rect>>,
}
