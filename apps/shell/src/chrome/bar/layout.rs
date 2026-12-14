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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    pub mark: f32,
    pub root: f32,
    pub stop: f32,
    pub agent: f32,
}

impl Layout {
    pub fn fit(m: &Model, width: f32, numbers: usize, threads: usize, timer: bool) -> Self {
        let state = m.agent.state();
        let marked = state.mark() != Mark::Idle || state.mark_highlighted();
        let access = state.root_sign() == Some(RootSign::Allowance);
        let stop = state.mark_shows_stop();
        let quotes = m.agent.total_staged_quotes() > 0 && m.agent_window.is_none();
        let narrow = width < 600.;
        let tiny = width < 320.;
        let pad = if tiny {
            1.
        } else if narrow {
            4.
        } else {
            10.
        };
        let gap = if tiny {
            1.
        } else if narrow {
            4.
        } else {
            12.
        };
        let timer_left = timer && (width < 800. || (width < 940. && stop));
        let space = if tiny {
            1.
        } else if narrow || timer_left {
            4.
        } else {
            8.
        };
        let tools_gap = if tiny {
            1.
        } else if narrow {
            2.
        } else {
            4.
        };
        let clock = if tiny {
            36.
        } else if narrow {
            42.
        } else {
            120.
        };
        let menu = if tiny { 24. } else { 32. };
        let timer = if !timer {
            0.
        } else if narrow {
            48.
        } else {
            88.
        };
        let mark = if !marked {
            0.
        } else if tiny {
            54.
        } else {
            72.
        };
        let root = if !access {
            0.
        } else if tiny {
            30.
        } else {
            40.
        };
        let stop = if !stop {
            0.
        } else if tiny {
            38.
        } else {
            50.
        };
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
