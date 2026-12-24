// SPDX-License-Identifier: MIT

use super::{AppearanceState, Desktop, Step, Written};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{AppearanceChange, WallpaperChange},
};

impl AppearanceState {
    pub(in super::super) fn undo(&mut self) -> bool {
        if !self.offers_undo() {
            return false;
        }
        self.error = None;
        if self.waiting.change.is_empty() {
            self.waiting.undo ^= true;
        } else {
            self.waiting.change = AppearanceChange::default();
        }
        true
    }

    fn written(&self) -> Option<&Desktop> {
        self.passing.as_ref().or(self.latest.as_ref())
    }

    fn show_written(&mut self) {
        if let Some(desktop) = self.passing.take() {
            self.latest = Some(desktop);
        }
    }

    pub(in super::super) fn revision(&self) -> u64 {
        self.written().map_or(0, |desktop| desktop.revision.choice().revision())
    }

    pub(in super::super) fn next(&mut self) -> Option<Step> {
        if self.sending() || !self.editable() {
            return None;
        }
        let undoable = self
            .written()
            .is_some_and(|desktop| desktop.revision.choice().can_undo());
        let step = if std::mem::take(&mut self.waiting.undo) && undoable {
            Step::Undo
        } else {
            self.show_written();
            let change = std::mem::take(&mut self.waiting.change);
            if change.is_empty() {
                return None;
            }
            Step::Apply(change)
        };
        self.sending = Some(step.clone());
        Some(step)
    }

    pub(in super::super) fn reset(&mut self) -> Option<Step> {
        if self.sending() || !self.unreadable.as_ref().is_some_and(|problem| problem.resets) {
            return None;
        }
        self.error = None;
        self.sending = Some(Step::Reset);
        self.sending.clone()
    }

    fn refusal(&self, step: &Step, error: &ActionError) -> String {
        let named = |id: &String| self.entry(id).map(|entry| self.name_of(entry.theme()));
        let what = match step {
            Step::Undo if error.kind == ErrorKind::Conflict => {
                return "The desktop changed a moment ago, so nothing was undone.".into();
            }
            Step::Undo => return format!("Nothing was undone. {}", error.message),
            Step::Reset => return format!("The appearance was not reset. {}", error.message),
            Step::Apply(change) => match (change.theme.as_ref().and_then(named), &change.wallpaper) {
                (Some(name), _) => name,
                (None, Some(_)) => "The wallpaper".into(),
                (None, None) => "Your change".into(),
            },
        };
        format!("{what} was not applied. {}", error.message)
    }

    pub(in super::super) fn finish(&mut self, result: Result<Written, ActionError>) {
        let Some(step) = self.sending.take() else { return };
        match result {
            Ok(Written { saved, picture }) => {
                self.waiting.undo &= saved.changed;
                self.reopen_apps |= saved.applications.restart_notice().is_some();
                self.error = saved.theme_sync_warning.or(self.error.take());
                self.unreadable = None;
                let desktop = Desktop {
                    revision: saved.revision,
                    picture,
                };
                if self.waiting.undo {
                    self.passing = Some(desktop);
                } else {
                    self.passing = None;
                    self.latest = Some(desktop);
                }
            }
            Err(error) => {
                self.error = Some(self.refusal(&step, &error));
                self.show_written();
                let refused = match step {
                    Step::Apply(change) => {
                        self.waiting.undo = false;
                        change
                    }
                    Step::Undo | Step::Reset => return,
                };
                let next = &mut self.waiting.change;
                let depends = match &next.wallpaper {
                    Some(WallpaperChange::Background(_)) => next.theme.is_none() && refused.theme.is_some(),
                    Some(WallpaperChange::Follow) => matches!(refused.wallpaper, Some(WallpaperChange::Personal(_))),
                    _ => false,
                };
                if depends {
                    next.wallpaper = None;
                }
            }
        }
    }
}
