// SPDX-License-Identifier: MIT

use crowbar_actions::{
    ActionError,
    appearance::{
        self, AccentChange, AppearanceHistoryArgs, AppearancePaths, AppearancePinArgs, ChangeSource, CursorChange,
        FontChange, HistoryEntry, HistoryResult, HistoryScene, HistoryStatus, HistoryTargetArgs, IconChange, Overlap,
        ThemeUndoArgs,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Position {
    before: Vec<u64>,
    index: usize,
}

impl Default for Position {
    fn default() -> Self {
        Self {
            before: Vec::new(),
            index: 1,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::pages::appearance) enum Step {
    Older,
    Newer,
    First,
    Last,
    NextPage,
    PreviousPage,
}

#[derive(Clone)]
pub(super) struct Card {
    pub entry: HistoryEntry,
    pub scene: HistoryScene,
    pub artwork: Option<std::sync::Arc<gpui::RenderImage>>,
}

impl Card {
    pub(super) fn other_adjustments(&self) -> impl Iterator<Item = &dyn std::fmt::Display> {
        let shown = &self.entry.after;
        let accents = self.entry.accent_changes.iter().filter(|change| {
            matches!(change, AccentChange::Theme { theme_id, personal_theme, .. }
                if theme_id != &shown.theme_id || *personal_theme != shown.personal_theme)
        });
        let fonts = self.entry.font_changes.iter().filter(|change| {
            matches!(change, FontChange::Theme { theme_id, personal_theme, .. }
                if theme_id != &shown.theme_id || *personal_theme != shown.personal_theme)
        });
        let icons = self.entry.icon_changes.iter().filter(|change| {
            matches!(change, IconChange::Theme { theme_id, personal_theme, .. }
                if theme_id != &shown.theme_id || *personal_theme != shown.personal_theme)
        });
        let cursors = self.entry.cursor_changes.iter().filter(|change| {
            matches!(change, CursorChange::Theme { theme_id, personal_theme, .. }
                if theme_id != &shown.theme_id || *personal_theme != shown.personal_theme)
        });
        accents
            .map(|a| a as &dyn std::fmt::Display)
            .chain(fonts.map(|f| f as &dyn std::fmt::Display))
            .chain(icons.map(|i| i as &dyn std::fmt::Display))
            .chain(cursors.map(|c| c as &dyn std::fmt::Display))
    }

    fn read(paths: &AppearancePaths, entry: HistoryEntry) -> Result<Self, ActionError> {
        let mut scene = appearance::history_scene(paths, entry.revision)?;
        let artwork = scene
            .artwork
            .take()
            .and_then(|image| crowbar_ui::render_image_from_rgba(image.width, image.height, image.rgba));
        Ok(Self { entry, scene, artwork })
    }
}

pub(super) struct AgentReview {
    pub changes: Vec<String>,
    pub overlaps: Vec<String>,
}

impl AgentReview {
    fn read(paths: &AppearancePaths, revision: u64, current: u64) -> Result<Self, String> {
        let result = appearance::undo(
            paths,
            &ThemeUndoArgs {
                revision: Some(revision),
                expected_revision: Some(current),
                agent: true,
                review: true,
                ..Default::default()
            },
        )
        .map_err(|error| error.message)?;
        Ok(Self {
            changes: result.undo_changes().collect(),
            overlaps: result.undo_overlaps().collect(),
        })
    }
}

pub(super) struct Comparison {
    pub position: Position,
    pub current: Card,
    pub selected: Card,
    pub agent: Option<Result<AgentReview, String>>,
    count: usize,
    next: Option<u64>,
}

impl Comparison {
    pub(super) fn adjustment_count(&self) -> usize {
        self.current
            .other_adjustments()
            .count()
            .max(self.selected.other_adjustments().count())
    }

    pub(super) fn read(
        paths: &AppearancePaths,
        mut position: Position,
        cache: Option<Card>,
    ) -> Result<Option<Self>, ActionError> {
        let latest = appearance::history(paths, &AppearanceHistoryArgs::default())?;
        let Some(head) = latest.entries.first() else {
            return Ok(None);
        };
        let current = match cache {
            Some(card) if card.entry == *head => card,
            _ => Card::read(paths, head.clone())?,
        };
        let mut page = loop {
            let Some(&cursor) = position.before.last() else {
                break latest;
            };
            let page = appearance::history(
                paths,
                &AppearanceHistoryArgs {
                    before: Some(cursor),
                    ..Default::default()
                },
            )?;
            if !page.entries.is_empty() {
                break page;
            }
            position.before.pop();
            position.index = usize::MAX;
        };
        let count = page.entries.len();
        position.index = position.index.min(count - 1);
        let selected = page.entries.swap_remove(position.index);
        let selected = if selected.revision == current.entry.revision {
            current.clone()
        } else {
            Card::read(paths, selected)?
        };
        let agent = (selected.entry.from_agent
            && (current.entry.revision != selected.entry.revision || current.entry.source != ChangeSource::Restore))
            .then(|| AgentReview::read(paths, selected.entry.revision, current.entry.revision));
        Ok(Some(Self {
            agent,
            position,
            current,
            selected,
            count,
            next: page.next_before,
        }))
    }

    pub(super) fn position_label(&self) -> Option<String> {
        (self.position.before.is_empty() && self.next.is_none() && self.count > 1)
            .then(|| format!("{} of {}", self.count - self.position.index, self.count))
    }

    pub(super) fn step(&self, from: &Position, step: Step) -> Option<Position> {
        if from.before != self.position.before {
            return None;
        }
        let mut to = from.clone();
        match step {
            Step::First => to.index = 0,
            Step::Last => to.index = self.count - 1,
            Step::Older if to.index + 1 < self.count => to.index += 1,
            Step::Newer if to.index > 0 => to.index -= 1,
            Step::Older | Step::NextPage => {
                to.before.push(self.next?);
                to.index = 0;
            }
            Step::Newer | Step::PreviousPage => {
                to.before.pop()?;
                to.index = usize::MAX;
            }
        }
        (from != &to).then_some(to)
    }

    pub(super) fn review(&self) -> Option<&AgentReview> {
        self.agent.as_ref()?.as_ref().ok()
    }

    pub(super) fn action(&self, change: Change) -> Option<Reviewed> {
        let head = &self.current.entry;
        let entry = &self.selected.entry;
        let prior = entry.revision != head.revision;
        let available = match change {
            Change::Pin => !entry.pinned,
            Change::Unpin => entry.pinned,
            Change::Remove => prior && !entry.pinned,
            Change::Restore => prior && self.current.scene.picture_available && self.selected.scene.picture_available,
            Change::Undo => head.source == ChangeSource::Restore,
            Change::Agent => self
                .review()
                .is_some_and(|review| !review.changes.is_empty() || !review.overlaps.is_empty()),
        };
        available.then_some(Reviewed {
            change,
            overlap: (change == Change::Agent && self.review().is_some_and(|review| !review.overlaps.is_empty()))
                .then_some(Overlap::Keep),
            revision: entry.revision,
            current: head.revision,
            permanent: change == Change::Remove
                || change == Change::Unpin && !entry.retained_without_pin(head.revision),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::pages::appearance) enum Change {
    Pin,
    Unpin,
    Remove,
    Restore,
    Undo,
    Agent,
}

#[derive(Clone, Copy)]
pub(in crate::pages::appearance) struct Reviewed {
    pub change: Change,
    pub(super) permanent: bool,
    pub(super) overlap: Option<Overlap>,
    revision: u64,
    current: u64,
}

impl Reviewed {
    pub(super) fn prompt(self) -> String {
        let n = self.revision;
        match self.change {
            Change::Pin => format!("Pin revision {n}?"),
            Change::Unpin if self.permanent => format!("Unpin revision {n} and permanently remove it from history?"),
            Change::Unpin => format!("Unpin revision {n}?"),
            Change::Remove => format!("Remove revision {n} from history?"),
            Change::Restore => format!("Restore revision {n} as a new appearance?"),
            Change::Undo => format!("Undo the restore at revision {}?", self.current),
            Change::Agent => format!("Undo Agent edit {n}?"),
        }
    }

    pub(in crate::pages::appearance) fn run(self, paths: &AppearancePaths) -> Result<String, ActionError> {
        let revision = self.revision;
        let expected_revision = Some(self.current);
        match self.change {
            Change::Pin | Change::Unpin => {
                let saved = appearance::pin(
                    paths,
                    &AppearancePinArgs {
                        revision,
                        expected_revision,
                        remove: self.change == Change::Unpin,
                    },
                )?;
                let action = if saved.pinned { "Pinned" } else { "Unpinned" };
                Ok(format!("{action} revision {revision}."))
            }
            Change::Remove => {
                appearance::remove_history(
                    paths,
                    &HistoryTargetArgs {
                        revision,
                        expected_revision,
                    },
                )?;
                Ok(format!("Removed revision {revision}."))
            }
            Change::Restore => appearance::restore(
                paths,
                &HistoryTargetArgs {
                    revision,
                    expected_revision,
                },
            )
            .map(outcome),
            Change::Agent => appearance::undo(
                paths,
                &ThemeUndoArgs {
                    revision: Some(revision),
                    expected_revision,
                    agent: true,
                    overlap: self.overlap,
                    review: false,
                },
            )
            .map(outcome),
            Change::Undo => appearance::undo(
                paths,
                &ThemeUndoArgs {
                    revision: expected_revision,
                    expected_revision,
                    ..Default::default()
                },
            )
            .map(outcome),
        }
    }
}

fn outcome(result: HistoryResult) -> String {
    match result.status {
        HistoryStatus::Unchanged => "This appearance is already current.".into(),
        HistoryStatus::NeedsDecision | HistoryStatus::Review => "Review the latest appearance before undoing.".into(),
        HistoryStatus::Applied => {
            let mut message = format!("Saved revision {}.", result.appearance.revision);
            let reopen = result.applications.and_then(appearance::AppReport::restart_notice);
            for warning in result.warnings {
                if reopen.as_ref() == Some(&warning) {
                    message.push_str(" Reopen affected apps to see the new colors.");
                } else {
                    message.push(' ');
                    message.push_str(&warning);
                }
            }
            message
        }
    }
}
