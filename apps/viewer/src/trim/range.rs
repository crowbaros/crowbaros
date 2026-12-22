// SPDX-License-Identifier: MIT
//! Which frames of a video are kept, and where its two handles stand.

use crowbar_actions::ffmpeg::trim::Frame;

/// How far around a handle its frames are read, in microseconds.
pub(super) const REACH: u64 = 2_500_000;
const WIDEST_REACH: u64 = 160_000_000;
/// A time may be rounded down to just before the frame it means.
const HAIR: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Start,
    End,
}

/// Frames that follow each other with none missing.
#[derive(Clone, Debug, Default)]
pub(super) struct Near {
    pub(super) frames: Vec<Frame>,
    /// Whether the first is the first of the video.
    pub(super) from_start: bool,
    /// Whether the last is the last of the video.
    pub(super) to_end: bool,
}

impl Near {
    /// The frame shown at `time`, or `None` if it is not among these.
    fn at(&self, time: u64) -> Option<Frame> {
        let time = time.saturating_add(HAIR);
        let after = self.frames.partition_point(|frame| frame.start <= time);
        let Some(index) = after.checked_sub(1) else {
            return self.frames.first().copied().filter(|_| self.from_start);
        };
        let frame = *self.frames.get(index)?;
        (after < self.frames.len() || self.to_end || time < frame.end).then_some(frame)
    }

    /// The frame `by` frames after `from`, or the video's first or last if there are not so many.
    fn step(&self, from: Frame, by: i64) -> Option<Frame> {
        let index = self
            .frames
            .binary_search_by_key(&from.start, |frame| frame.start)
            .ok()?;
        match index.checked_add_signed(isize::try_from(by).ok()?) {
            None => self.frames.first().copied().filter(|_| self.from_start),
            Some(index) => match self.frames.get(index) {
                Some(frame) => Some(*frame),
                None => self.frames.last().copied().filter(|_| self.to_end),
            },
        }
    }
}

/// Where a handle is to go once the frames there are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wanted {
    at: u64,
    steps: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Move {
    /// To the frame shown at a time.
    To(u64),
    /// By frames.
    Steps(i64),
}

#[derive(Clone, Debug)]
struct Handle {
    frame: Frame,
    near: Near,
    wanted: Option<Wanted>,
    reach: u64,
}

/// Frames to read for a handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Reading {
    pub(super) edge: Edge,
    pub(super) at: u64,
    pub(super) reach: u64,
}

#[derive(Clone, Debug)]
pub(super) struct Range {
    start: Handle,
    end: Handle,
    length: u64,
    /// The first and last frame of the video, once both are read.
    whole: Option<(u64, u64)>,
}

impl Range {
    pub(super) fn new(length: u64) -> Self {
        let handle = |at| Handle {
            frame: Frame {
                before: at,
                start: at,
                end: at,
                key: false,
                enter: 0,
            },
            near: Near::default(),
            wanted: Some(Wanted { at, steps: 0 }),
            reach: REACH,
        };
        Self {
            start: handle(0),
            end: handle(length),
            length,
            whole: None,
        }
    }

    fn handle(&self, edge: Edge) -> &Handle {
        match edge {
            Edge::Start => &self.start,
            Edge::End => &self.end,
        }
    }

    fn handle_mut(&mut self, edge: Edge) -> &mut Handle {
        match edge {
            Edge::Start => &mut self.start,
            Edge::End => &mut self.end,
        }
    }

    pub(super) fn length(&self) -> u64 {
        self.length
    }

    pub(super) fn frame(&self, edge: Edge) -> Frame {
        self.handle(edge).frame
    }

    /// Where a handle is, or is on its way to: the start of its frame.
    pub(super) fn time(&self, edge: Edge) -> u64 {
        let handle = self.handle(edge);
        handle.wanted.map_or(handle.frame.start, |wanted| wanted.at)
    }

    /// Where a handle is drawn. The end's is after the last frame that is kept.
    pub(super) fn place(&self, edge: Edge) -> u64 {
        let handle = self.handle(edge);
        match (edge, handle.wanted) {
            (_, Some(wanted)) => wanted.at,
            (Edge::Start, None) => handle.frame.start,
            (Edge::End, None) => handle.frame.end,
        }
        .min(self.length)
    }

    /// Whether the video's first and last frame are known, before which no handle moves.
    pub(super) fn is_known(&self) -> bool {
        self.whole.is_some()
    }

    /// Whether both handles stand on frames that were read.
    pub(super) fn is_settled(&self) -> bool {
        self.start.wanted.is_none() && self.end.wanted.is_none()
    }

    /// Whether anything is cut.
    pub(super) fn cuts(&self) -> bool {
        self.whole.is_some_and(|(first, last)| {
            !self.is_settled() || self.start.frame.start > first || self.end.frame.start < last
        })
    }

    /// Moves a handle. True once it stands on its frame, and false while the
    /// frames there are still to be read.
    pub(super) fn go(&mut self, edge: Edge, to: Move) -> bool {
        if self.whole.is_none() {
            return false;
        }
        let length = self.length;
        let (first, last) = (self.start.frame.start, self.end.frame.start);
        let handle = self.handle_mut(edge);
        let wanted = match (to, handle.wanted) {
            (Move::To(at), _) => {
                let at = match edge {
                    Edge::Start => at.min(last),
                    Edge::End => at.max(first),
                };
                Wanted {
                    at: at.min(length),
                    steps: 0,
                }
            }
            (Move::Steps(by), Some(wanted)) => Wanted {
                steps: wanted.steps.saturating_add(by),
                ..wanted
            },
            (Move::Steps(by), None) => Wanted {
                at: handle.frame.start,
                steps: by,
            },
        };
        handle.wanted = Some(wanted);
        self.settle(edge)
    }

    fn settle(&mut self, edge: Edge) -> bool {
        let (first, last) = (self.start.frame, self.end.frame);
        let handle = self.handle_mut(edge);
        let Some(wanted) = handle.wanted else { return true };
        let Some(frame) = handle
            .near
            .at(wanted.at)
            .and_then(|frame| handle.near.step(frame, wanted.steps))
        else {
            return false;
        };
        handle.frame = match edge {
            Edge::Start if frame.start > last.start => last,
            Edge::End if frame.start < first.start => first,
            _ => frame,
        };
        handle.wanted = None;
        handle.reach = REACH;
        true
    }

    /// Leaves a handle on the frame it has.
    pub(super) fn stay(&mut self, edge: Edge) {
        self.handle_mut(edge).wanted = None;
    }

    /// The next frames to read, if a handle waits for some.
    pub(super) fn reading(&self) -> Option<Reading> {
        [Edge::Start, Edge::End].into_iter().find_map(|edge| {
            let handle = self.handle(edge);
            handle.wanted.map(|wanted| Reading {
                edge,
                at: wanted.at,
                reach: handle.reach,
            })
        })
    }

    /// Takes the frames that were read. False when they lack the one a handle waits
    /// for and no wider look is left, and the handle stays where it was.
    pub(super) fn take(&mut self, reading: Reading, frames: Vec<Frame>) -> bool {
        let to_end = reading.at.saturating_add(reading.reach) >= self.length;
        let from_start = reading.at <= reading.reach;
        let handle = self.handle_mut(reading.edge);
        handle.near = Near {
            frames,
            from_start,
            to_end,
        };
        let found = self.settle(reading.edge) || {
            let handle = self.handle_mut(reading.edge);
            let same = handle.wanted.is_some_and(|wanted| wanted.at == reading.at);
            if same {
                handle.reach = handle.reach.saturating_mul(4);
            }
            let look = handle.reach <= WIDEST_REACH;
            if !look {
                handle.wanted = None;
                handle.reach = REACH;
            }
            look
        };
        if found && self.whole.is_none() && self.is_settled() {
            self.whole = Some((self.start.frame.start, self.end.frame.start));
        }
        found
    }
}
