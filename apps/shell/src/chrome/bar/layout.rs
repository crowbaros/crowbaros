// SPDX-License-Identifier: MIT

use crowbar_actions::time_format::TimeFormat;
use crowbar_theme::typography::TextSize;

use crate::{
    agent::{Mark, RootSign},
    drawer_place,
    model::Model,
    recorder,
};

pub(super) const SHIELD: f32 = 22.;
pub(super) const CHIP: f32 = 18.;
pub(super) const THREAD: f32 = 22.;
pub(super) const APP: f32 = 24.;
pub(super) const TOOL: f32 = 22.;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Group {
    None,
    Workspaces,
    Tools,
    All,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Face {
    Dated,
    Time,
    Digits,
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub group: Group,
    pub pad: f32,
    pub gap: f32,
    pub space: f32,
    pub tools_gap: f32,
    pub clock: f32,
    pub face: Face,
    pub left: f32,
    pub title: bool,
    pub menu: f32,
    pub timer: f32,
    pub timer_left: bool,
    pub compact_status: bool,
    pub mark: f32,
    pub root: f32,
    pub stop: f32,
    pub agent: f32,
    pub record: f32,
    pub mark_room: MarkRoom,
    pub updates: bool,
    pub fits: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Holds {
    pub numbers: usize,
    pub threads: usize,
    pub timer: bool,
    pub updates: bool,
}

/// What a second sign takes in the recording mark.
const SECOND_SIGN: f32 = 14.;

/// How much the recording mark has room to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkRoom {
    /// The time, and Stop as a sign.
    Small,
    Whole,
    /// The title of the thread it records for, too.
    Named,
}

/// How wide the recording mark is. `both` is whether it shows the camera and the microphone.
pub(crate) fn recording_width(mark: recorder::Mark, both: bool, room: MarkRoom, text: TextSize) -> f32 {
    let hours = matches!(mark, recorder::Mark::Recording(seconds) if seconds >= 3600);
    text.grow(
        match (room, hours) {
            (MarkRoom::Named, _) => 236.,
            (MarkRoom::Whole, _) => 118.,
            (MarkRoom::Small, false) => 74.,
            (MarkRoom::Small, true) => 92.,
        } + if both { SECOND_SIGN } else { 0. },
    )
}

/// How much of a bar this wide the drawer covers, at its right.
fn drawer_over(m: &Model, width: f32) -> f32 {
    if m.agent.drawer_up() && !m.drawer_place.popped {
        drawer_place::drawer_width(width, m.drawer_place.fraction)
    } else {
        0.
    }
}

impl Layout {
    /// Where the recording mark begins.
    pub(super) fn mark_left(&self) -> f32 {
        self.pad + self.left + self.gap + self.clock + self.gap
    }

    pub(super) fn fit(m: &Model, width: f32, numbers: usize, threads: usize, timer: bool) -> Self {
        let holds = Holds {
            numbers,
            threads,
            timer,
            updates: false,
        };
        let without = Self::fit_around(m, width, holds);
        if m.updates_ready == 0 {
            return without;
        }
        let with = Self::fit_around(m, width, Holds { updates: true, ..holds });
        let costs = with.group > without.group || with.record < without.record || with.face != without.face;
        if costs && without.group != Group::None {
            without
        } else {
            with
        }
    }

    fn fit_around(m: &Model, width: f32, holds: Holds) -> Self {
        let full = Self::with(m, width, holds, Face::Time);
        if m.time_format == TimeFormat::TwentyFourHour {
            return full;
        }
        let digits = Self::with(m, width, holds, Face::Digits);
        let hides_the_mark = full.record <= 0. && digits.record > 0.;
        let folds_more = full.group > digits.group;
        let overflows = !full.fits && digits.fits;
        if hides_the_mark || folds_more || overflows {
            digits
        } else {
            full
        }
    }

    fn with(m: &Model, width: f32, holds: Holds, small: Face) -> Self {
        let sized = |record| {
            let preferred = Self::measure(m, width, holds, (width < 600.).then_some(small), record);
            if width >= 600. && preferred.group != Group::None {
                let compact = Self::measure(m, width, holds, Some(small), record);
                if compact.group < preferred.group || (!preferred.fits && compact.fits) {
                    return compact;
                }
            }
            preferred
        };
        if let Some(mark) = m.recording.in_bar() {
            let both = m.recording.flow.has_both_signs();
            let text = crate::ui::display_palette(m.palette(), width).text_size();
            let with = |mark_room| Self {
                mark_room,
                ..sized(recording_width(mark, both, mark_room, text))
            };
            let small = with(MarkRoom::Small);
            let whole = with(MarkRoom::Whole);
            let named = (m.recording.flow.thread().is_some()).then(|| with(MarkRoom::Named));
            let best = [named, Some(whole)]
                .into_iter()
                .flatten()
                .find(|larger| {
                    let clear = larger.mark_left() + larger.record <= width - drawer_over(m, width);
                    width >= 600. && larger.fits && small.group >= larger.group && clear
                })
                .unwrap_or(small);
            if best.fits {
                return best;
            }
        }
        sized(0.)
    }

    pub(super) fn measure(m: &Model, width: f32, holds: Holds, small: Option<Face>, record: f32) -> Self {
        let Holds {
            numbers,
            threads,
            timer,
            updates,
        } = holds;
        let narrow = small.is_some();
        let face = small.unwrap_or(Face::Dated);
        let twelve = m.time_format == TimeFormat::TwelveHour;
        let state = m.agent.state();
        let marked = state.mark() != Mark::Idle || state.mark_highlighted();
        let access = state.root_sign() == Some(RootSign::Allowance);
        let stop = state.mark_shows_stop();
        let quotes = m.agent.total_staged_quotes() > 0 && m.agent_window.is_none();
        let tiny = width < 320.;
        let timer_left = timer && (width < 800. || (width < 940. && stop));
        let text = crate::ui::display_palette(m.palette(), width).text_size();
        let period = twelve && face == Face::Time;
        let (pad, gap, space, tools_gap, clock, menu) = if tiny {
            (1., 1., 1., 1., if period { 46. } else { 36. }, 24.)
        } else if narrow {
            (4., 4., 4., 2., if period { 54. } else { 42. }, 32.)
        } else {
            (
                10.,
                12.,
                if timer_left { 4. } else { 8. },
                4.,
                text.grow(if twelve { 134. } else { 120. }),
                32.,
            )
        };
        let timer = match (timer, narrow) {
            (false, _) => 0.,
            (true, true) => 48.,
            (true, false) => text.grow(88.),
        };
        let compact_status = width < 360.;
        let status_width = |show, small, normal| match (show, compact_status) {
            (false, _) => 0.,
            (true, true) => small,
            (true, false) => normal,
        };
        let mark = status_width(marked, text.grow(54.), text.grow(72.));
        let root = status_width(access, text.grow(30.), text.grow(40.));
        let stop = status_width(stop, text.grow(38.), text.grow(50.));
        let agent = if quotes { text.grow(50.) } else { APP };
        let chip = text.grow(CHIP);
        let status: f32 = [root, mark, stop, record]
            .into_iter()
            .filter(|w| *w > 0.)
            .map(|w| w + tools_gap)
            .sum();
        let chips = (chip + 2.) * numbers as f32 - 2.
            + if threads > 0 {
                space + (THREAD + 2.) * threads as f32 - 2.
            } else {
                0.
            };
        let available = (width - 2. * (pad + gap) - clock).max(0.);
        let mut layout = Self {
            group: Group::All,
            pad,
            gap,
            space,
            tools_gap,
            clock,
            face,
            left: 0.,
            title: false,
            menu,
            timer,
            timer_left,
            compact_status,
            mark,
            root,
            stop,
            agent,
            record,
            mark_room: MarkRoom::Whole,
            updates: false,
            fits: false,
        };
        for group in [Group::None, Group::Workspaces, Group::Tools, Group::All] {
            let mut left = SHIELD + space + if group == Group::None { chips } else { menu };
            let mut right = status;
            if group != Group::All {
                left += APP + space;
                right += agent + TOOL + tools_gap;
            }
            let shortcuts = matches!(group, Group::None | Group::Workspaces);
            if shortcuts {
                right += APP + TOOL + tools_gap * 2.;
            }
            let updates = updates && shortcuts;
            if updates {
                right += TOOL + tools_gap;
            }
            if timer_left {
                left += timer + space;
            } else if timer > 0. {
                right += timer + tools_gap;
            }
            if left + right <= available || group == Group::All {
                layout.group = group;
                layout.updates = updates;
                if left + right > available && timer_left {
                    left -= timer + space;
                    layout.timer = 0.;
                }
                layout.fits = left + right <= available;
                layout.left = (available / 2.).min(available - right).max(left);
                layout.title = group == Group::None && layout.left - left >= 68.;
                break;
            }
        }
        layout
    }
}
