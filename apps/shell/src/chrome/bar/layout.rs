// SPDX-License-Identifier: MIT

use crate::{
    agent::{Mark, RootSign},
    model::Model,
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

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub group: Group,
    pub pad: f32,
    pub gap: f32,
    pub space: f32,
    pub tools_gap: f32,
    pub clock: f32,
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
}

impl Layout {
    pub(super) fn fit(m: &Model, width: f32, numbers: usize, threads: usize, timer: bool) -> Self {
        let preferred = Self::measure(m, width, numbers, threads, timer, width < 600.);
        if width >= 600. && preferred.group != Group::None {
            let compact = Self::measure(m, width, numbers, threads, timer, true);
            if compact.group < preferred.group {
                return compact;
            }
        }
        preferred
    }

    fn measure(m: &Model, width: f32, numbers: usize, threads: usize, timer: bool, narrow: bool) -> Self {
        let state = m.agent.state();
        let marked = state.mark() != Mark::Idle || state.mark_highlighted();
        let access = state.root_sign() == Some(RootSign::Allowance);
        let stop = state.mark_shows_stop();
        let quotes = m.agent.total_staged_quotes() > 0 && m.agent_window.is_none();
        let tiny = width < 320.;
        let timer_left = timer && (width < 800. || (width < 940. && stop));
        let large = m.palette().interface.size == crowbar_theme::typography::Size::Large;
        let (pad, gap, space, tools_gap, clock, menu) = if tiny {
            (1., 1., 1., 1., 36., 24.)
        } else if narrow {
            (4., 4., 4., 2., 42., 32.)
        } else {
            (
                10.,
                12.,
                if timer_left { 4. } else { 8. },
                4.,
                if large { 144. } else { 120. },
                32.,
            )
        };
        let timer = match (timer, narrow) {
            (false, _) => 0.,
            (true, true) => 48.,
            (true, false) if large => 108.,
            (true, false) => 88.,
        };
        let compact_status = width < 360.;
        let status_width = |show, small, normal| match (show, compact_status) {
            (false, _) => 0.,
            (true, true) => small,
            (true, false) => normal,
        };
        let mark = status_width(marked, 54., 72.);
        let root = status_width(access, 30., 40.);
        let stop = status_width(stop, 38., 50.);
        let agent = if quotes { 50. } else { APP };
        let status: f32 = [root, mark, stop]
            .into_iter()
            .filter(|w| *w > 0.)
            .map(|w| w + tools_gap)
            .sum();
        let chips = (CHIP + 2.) * numbers as f32 - 2.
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
        };
        for group in [Group::None, Group::Workspaces, Group::Tools, Group::All] {
            let mut left = SHIELD + space + if group == Group::None { chips } else { menu };
            let mut right = status;
            if group != Group::All {
                left += APP + space;
                right += agent + TOOL + tools_gap;
            }
            if matches!(group, Group::None | Group::Workspaces) {
                right += APP + TOOL + tools_gap * 2.;
            }
            if timer_left {
                left += timer + space;
            } else if timer > 0. {
                right += timer + tools_gap;
            }
            if left + right <= available || group == Group::All {
                layout.group = group;
                if left + right > available && timer_left {
                    left -= timer + space;
                    layout.timer = 0.;
                }
                layout.left = (available / 2.).min(available - right).max(left);
                layout.title = group == Group::None && layout.left - left >= 68.;
                break;
            }
        }
        layout
    }
}
