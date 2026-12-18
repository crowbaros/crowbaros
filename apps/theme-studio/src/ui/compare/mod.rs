// SPDX-License-Identifier: MIT

mod trial;
mod view;

use super::{Action, Appearance, Draft, Studio, StudioControl as Control};
use crowbar_actions::appearance::{AppearancePaths, drafts::DraftSummary};
use crowbar_theme::{
    ThemeColors,
    editing::{Difference, differences},
};
use crowbar_ui::scroll;
use gpui::{Context, KeyDownEvent, ScrollHandle, Window};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Side {
    A,
    B,
}

impl Side {
    const BOTH: [Self; 2] = [Self::A, Self::B];

    fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Command {
    Open,
    Back,
    Select(Side),
    Choose(Side),
    Pick(usize),
    Move(usize),
    Tone,
    Step(bool),
    Try,
}

enum Design {
    Working(Box<Draft>),
    Saved(Arc<DraftSummary>),
}

impl Design {
    fn name(&self) -> &str {
        match self {
            Self::Working(d) if d.name.trim().is_empty() => "Untitled",
            Self::Working(d) => d.name.trim(),
            Self::Saved(row) => &row.info.name,
        }
    }

    fn variant(&self) -> Appearance {
        match self {
            Self::Working(d) => d.variant,
            Self::Saved(row) => row.info.variant,
        }
    }

    fn colors(&self, tone: Appearance) -> ThemeColors {
        match self {
            Self::Working(d) => d.colors_for(tone),
            Self::Saved(row) => row.colors_for(tone),
        }
    }

    fn saved(&self) -> Option<&Arc<DraftSummary>> {
        match self {
            Self::Saved(row) => Some(row),
            Self::Working(_) => None,
        }
    }
}

struct Pane {
    index: usize,
    tone: Appearance,
    colors: ThemeColors,
}

impl Pane {
    fn new(designs: &[Design], index: usize, tone: Appearance) -> Self {
        Self {
            index,
            tone,
            colors: designs[index].colors(tone),
        }
    }
}

enum Message {
    Canceled,
    Ended,
    Error(crowbar_actions::ActionError),
}

pub(super) struct Comparison {
    designs: Vec<Design>,
    panes: [Pane; 2],
    active: Side,
    changes: Vec<Difference>,
    index: usize,
    scenes: ScrollHandle,
    browsing: bool,
    picker: Option<usize>,
    list: ScrollHandle,
    trial: Option<trial::Live>,
    message: Option<Message>,
}

impl Comparison {
    pub(super) fn new(work: &Draft, library: &[Arc<DraftSummary>]) -> Self {
        let mut designs = Vec::new();
        if !work.unchanged() {
            designs.push(Design::Working(Box::new(work.clone())));
        }
        if let Some(opened) = work.saved() {
            designs.push(Design::Saved(Arc::new(opened.clone())));
        }
        let start = designs.len();
        designs.extend(
            library
                .iter()
                .filter(|row| !work.matches_saved(row))
                .cloned()
                .map(Design::Saved),
        );
        if let Some(request) = work.saved().and_then(|row| row.info.suggestion.as_ref()) {
            designs[start..].sort_by_key(|d| {
                d.saved()
                    .is_none_or(|row| row.info.suggestion.as_ref() != Some(request))
            });
        }
        let other = designs
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, candidate)| {
                candidate
                    .saved()
                    .is_some_and(|row| Some(row.info.id.as_str()) == work.id())
            })
            .map_or(usize::from(designs.len() > 1), |(i, _)| i);
        let tone = if other != 0 {
            designs[other].variant()
        } else if let Some(partner) = work.plan.partner(work.variant) {
            partner
        } else if work.variant.is_dark() {
            Appearance::Light
        } else {
            Appearance::Dark
        };
        let panes = [Pane::new(&designs, 0, work.variant), Pane::new(&designs, other, tone)];
        let mut view = Self {
            designs,
            panes,
            active: Side::A,
            changes: vec![],
            index: 0,
            scenes: ScrollHandle::new(),
            browsing: false,
            picker: None,
            list: ScrollHandle::new(),
            trial: None,
            message: None,
        };
        view.compare();
        view
    }

    pub(super) fn trying(&self) -> bool {
        self.trial.is_some()
    }

    fn needs_keep(&self) -> bool {
        match self.design(self.active) {
            Design::Working(draft) => draft.saved().is_some_and(|row| row.info.artwork),
            Design::Saved(row) => row.info.artwork,
        }
    }

    fn try_hint(&self) -> &'static str {
        if self.needs_keep() {
            "Keep the artwork before trying it on the desktop."
        } else {
            "Save draft to try it on the desktop."
        }
    }

    fn brief(&self) -> String {
        use crowbar_actions::ErrorKind;
        if let Some(live) = &self.trial {
            return if live.info.is_some() {
                format!("Previewing {} on desktop", self.active.label())
            } else {
                "Starting preview…".into()
            };
        }
        match &self.message {
            Some(Message::Canceled) => "Preview canceled.",
            Some(Message::Ended) => "Preview ended.",
            Some(Message::Error(error)) => match error.kind {
                ErrorKind::Unavailable => "Preview unavailable.",
                ErrorKind::PermissionDenied => "Access denied.",
                ErrorKind::CorruptState => "Check saved draft.",
                ErrorKind::Conflict | ErrorKind::IoError | ErrorKind::InvalidInput | ErrorKind::Internal => {
                    "Preview refused."
                }
            },
            None if self.needs_keep() => "Keep artwork to try it.",
            None => "Save draft to try it.",
        }
        .into()
    }

    pub(super) fn status(&self) -> Option<String> {
        if let Some(live) = &self.trial {
            Some(match &live.info {
                None => "Starting desktop preview…".into(),
                Some(info) => format!(
                    "Trying {} on desktop for up to {} seconds.{}",
                    self.active.label(),
                    info.expires_in_seconds,
                    if info.keeps_photo { " Keeping your photo." } else { "" }
                ),
            })
        } else {
            match &self.message {
                Some(Message::Canceled) => Some("Desktop preview canceled.".into()),
                Some(Message::Ended) => Some("Desktop preview ended.".into()),
                Some(Message::Error(e)) => Some(e.message.clone()),
                None => (!self.enabled(Command::Try)).then(|| self.try_hint().into()),
            }
        }
    }

    pub(super) fn active(&self) -> Side {
        self.active
    }

    fn pane(&self, side: Side) -> &Pane {
        &self.panes[side as usize]
    }

    fn design(&self, side: Side) -> &Design {
        &self.designs[self.pane(side).index]
    }

    fn compare(&mut self) {
        self.changes = differences(&self.panes[0].colors, &self.panes[1].colors).collect();
        self.index = 0;
        self.reveal();
    }

    fn reveal(&mut self) {
        self.browsing = false;
        self.scenes
            .scroll_to_top_of_item(self.changes.get(self.index).map_or(0, |change| change.scene));
    }

    fn select(&mut self, index: usize, tone: Appearance) {
        self.panes[self.active as usize] = Pane::new(&self.designs, index, tone);
        self.picker = None;
        self.compare();
    }

    fn enabled(&self, action: Command) -> bool {
        if self.trial.is_some() {
            return matches!(action, Command::Back | Command::Try);
        }
        if self.picker.is_some() {
            return matches!(action, Command::Pick(_) | Command::Move(_) | Command::Back);
        }
        match action {
            Command::Try => self.design(self.active).saved().is_some_and(|row| !row.info.artwork),
            Command::Step(_) => !self.changes.is_empty(),
            Command::Pick(_) | Command::Move(_) | Command::Open => false,
            _ => true,
        }
    }

    pub(super) fn scroll(&mut self, event: &KeyDownEvent) -> bool {
        let handled = self.picker.is_none() && scroll::read(&self.scenes, event);
        self.browsing |= handled;
        handled
    }

    pub(super) fn key(&self, event: &KeyDownEvent) -> Option<Command> {
        if event.keystroke.modifiers.modified() {
            return None;
        }
        let key = event.keystroke.key.as_str();
        if let Some(i) = self.picker {
            let last = self.designs.len() - 1;
            let row = match key {
                "up" => i.saturating_sub(1),
                "down" => (i + 1).min(last),
                "home" => 0,
                "end" => last,
                _ => return None,
            };
            return Some(Command::Move(row));
        }
        Some(match key {
            "left" | "a" => Command::Select(Side::A),
            "right" | "b" => Command::Select(Side::B),
            "n" | "]" => Command::Step(true),
            "p" | "[" => Command::Step(false),
            _ => return None,
        })
    }

    pub(super) fn command(
        &mut self,
        action: Command,
        paths: &AppearancePaths,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Option<Command> {
        if !self.enabled(action) {
            return None;
        }
        self.message = None;
        let side = self.active;
        let target = match action {
            Command::Open => return None,
            Command::Back | Command::Try if self.trial.is_some() => {
                self.trial = None;
                self.message = Some(Message::Canceled);
                Command::Try
            }
            Command::Back if self.picker.take().is_some() => Command::Choose(side),
            Command::Back => Command::Open,
            Command::Select(side) => {
                self.active = side;
                Command::Select(side)
            }
            Command::Choose(side) => {
                self.active = side;
                let index = self.pane(side).index;
                self.picker = Some(index);
                self.list.scroll_to_item(index);
                Command::Pick(index)
            }
            Command::Move(index) => {
                self.picker = Some(index);
                self.list.scroll_to_item(index);
                Command::Pick(index)
            }
            Command::Pick(index) => {
                let design = self.designs.get(index)?;
                if self.pane(side).index == index {
                    self.picker = None;
                } else {
                    self.select(index, design.variant());
                }
                Command::Choose(side)
            }
            Command::Tone => {
                let pane = self.pane(side);
                let tone = match pane.tone {
                    Appearance::Dark => Appearance::Light,
                    Appearance::Light => Appearance::WarmPaper,
                    Appearance::WarmPaper => Appearance::Dark,
                };
                self.select(pane.index, tone);
                Command::Tone
            }
            Command::Step(forward) => {
                let n = self.changes.len();
                self.index = (self.index + if forward { 1 } else { n - 1 }) % n;
                self.reveal();
                action
            }
            Command::Try => {
                let row = self.design(side).saved()?.clone();
                self.trial = Some(trial::Live::begin(paths.clone(), row, self.pane(side).tone, w, cx));
                Command::Try
            }
        };
        Some(target)
    }
}
