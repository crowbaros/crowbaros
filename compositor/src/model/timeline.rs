use fulcrum_sys::syncobj::Timeline;
use std::rc::Rc;

/// A point of a timeline.
#[derive(Clone, Debug)]
pub(crate) struct Point {
    pub timeline: Rc<Timeline>,
    pub point: u64,
}
