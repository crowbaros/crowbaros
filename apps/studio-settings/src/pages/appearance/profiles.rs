// SPDX-License-Identifier: MIT

mod view;

use super::{AppearancePage, AppearancePaths, AppearanceState, Palette, Settings, SettingsPage, tab_focus};
use crate::pages::choices::Field;
use crowbar_actions::{
    ActionError,
    appearance::{
        self, HistoryStatus, ThemeUndoArgs,
        profiles::{self, Comparison, Library, ProfileApplyArgs, ProfileCompareArgs, ProfileSaveArgs},
    },
};
use crowbar_theme::store::AppearanceProfile;
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{AppContext, Context, Entity, FocusHandle, Focusable, Subscription, Task, Window};

pub(super) struct Browser {
    name: Entity<TextInput>,
    _subscription: Subscription,
    save: FocusHandle,
    cancel: FocusHandle,
    apply: FocusHandle,
    undo: FocusHandle,
    refresh: FocusHandle,
    reader: FocusHandle,
    from: Field,
    to: Field,
    library: Option<Library>,
    comparison: Option<Comparison>,
    loading: Option<Task<()>>,
    invalidated: bool,
    notice: Option<String>,
    undo_revision: Option<u64>,
    focus_after_write: Option<Focus>,
}

enum Focus {
    Name,
    Reference,
    Undo,
    Apply,
}

enum Edit {
    Save(ProfileSaveArgs),
    Apply(ProfileApplyArgs),
    Undo(u64),
}

enum Outcome {
    Saved(String),
    Applied(u64, String),
    Undone(String),
}

impl Edit {
    fn write(self, paths: &AppearancePaths) -> Result<Outcome, ActionError> {
        match self {
            Self::Save(args) => profiles::save(paths, &args).map(|entry| Outcome::Saved(entry.name)),
            Self::Apply(args) => {
                let result = profiles::apply(paths, &args)?;
                let mut note = format!("Applied “{}”.", args.name);
                if let Some(warning) = result.applications.and_then(appearance::AppReport::warning) {
                    note.push(' ');
                    note.push_str(&warning);
                }
                Ok(Outcome::Applied(result.appearance.revision, note))
            }
            Self::Undo(revision) => {
                let result = appearance::undo(
                    paths,
                    &ThemeUndoArgs {
                        revision: Some(revision),
                        expected_revision: Some(revision),
                        ..Default::default()
                    },
                )?;
                if result.status != HistoryStatus::Applied {
                    return Err(ActionError::conflict(
                        "Your desktop changed. Review the latest appearance in History.",
                    ));
                }
                let mut note = String::from("Restored the previous desktop.");
                for warning in result.warnings {
                    note.push(' ');
                    note.push_str(&warning);
                }
                Ok(Outcome::Undone(note))
            }
        }
    }
}

impl Browser {
    fn open(paths: AppearancePaths, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let name = cx.new(|cx| {
            TextInput::new("Profile name", AppearanceProfile::NAME_LIMIT, cx)
                .with_style(TextInputStyle::Bare)
                .with_line_height(20.)
                .with_text_size(13.)
                .with_aria_label("Profile name")
        });
        let subscription = cx.subscribe_in(&name, window, |this: &mut Settings, input, event, window, cx| {
            if this.close_guard.confirming_close || this.pages.any_save_busy() {
                return;
            }
            let page = &mut this.pages.appearance;
            match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Submit if input.read(cx).is_empty() => {
                    if let Some(browser) = &page.profiles {
                        browser.focus(Focus::Reference, window, cx);
                    }
                }
                TextInputEvent::Submit => page.save_named(window, cx),
                TextInputEvent::Cancel => page.toggle_profiles(window, cx),
            }
        });
        window.focus(&name.focus_handle(cx), cx);
        let mut browser = Self {
            name,
            _subscription: subscription,
            save: tab_focus(cx),
            cancel: tab_focus(cx),
            apply: tab_focus(cx),
            undo: tab_focus(cx),
            refresh: tab_focus(cx),
            reader: cx.focus_handle(),
            from: Field::new("Compare from", cx).caption("From").device_names(),
            to: Field::new("Profile to apply", cx).caption("To").device_names(),
            library: None,
            comparison: None,
            loading: None,
            invalidated: false,
            notice: None,
            undo_revision: None,
            focus_after_write: None,
        };
        browser.load(paths, cx);
        browser
    }

    fn focus(&self, target: Focus, window: &mut Window, cx: &mut Context<Settings>) {
        match target {
            Focus::Reference if self.count() > 1 => self.from.focus(window, cx),
            Focus::Undo if self.undo_revision.is_some() => window.focus(&self.undo, cx),
            Focus::Reference | Focus::Apply if self.can_apply() => window.focus(&self.apply, cx),
            _ => window.focus(&self.name.focus_handle(cx), cx),
        }
        cx.notify();
    }

    fn count(&self) -> usize {
        self.library.as_ref().map_or(0, |list| list.profiles.len())
    }

    fn can_apply(&self) -> bool {
        self.loading.is_none()
            && self
                .comparison
                .as_ref()
                .is_some_and(|c| c.to.review.is_some() && !c.to.is_current)
    }

    fn selected(&self) -> Option<ProfileCompareArgs> {
        let comparison = self.comparison.as_ref()?;
        Some(ProfileCompareArgs {
            from: (comparison.from.review.is_some() || comparison.from.unavailable.is_some())
                .then(|| comparison.from.summary.name.clone()),
            to: comparison.to.summary.name.clone(),
        })
    }

    pub(super) fn observe(&mut self) {
        self.invalidated = true;
    }

    pub(super) fn load(&mut self, paths: AppearancePaths, cx: &mut Context<Settings>) {
        self.read(paths, self.selected(), cx);
    }

    fn read(&mut self, paths: AppearancePaths, request: Option<ProfileCompareArgs>, cx: &mut Context<Settings>) {
        self.invalidated = false;
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut library = profiles::list(&paths)?;
                    let target = request.or_else(|| {
                        library.profiles.first().map(|profile| ProfileCompareArgs {
                            from: None,
                            to: profile.name.clone(),
                        })
                    });
                    let comparison = target.map(|args| profiles::compare(&paths, &args)).transpose()?;
                    if let Some(comparison) = &comparison {
                        library.revision = comparison.revision;
                    }
                    Ok::<_, ActionError>((library, comparison))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                let Some(browser) = &mut page.profiles else { return };
                browser.loading = None;
                match result {
                    Ok((library, comparison)) => {
                        if browser.undo_revision.is_some_and(|n| n != library.revision) {
                            browser.undo_revision = None;
                        }
                        browser.library = Some(library);
                        browser.comparison = comparison;
                        log::info!(
                            "STUDIO event=profiles-ready count={} named={}",
                            browser.count(),
                            browser.selected().is_some_and(|args| args.from.is_some())
                        );
                    }
                    Err(error) => {
                        browser.library = None;
                        browser.comparison = None;
                        browser.notice = Some(error.message);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn select(&mut self, paths: AppearancePaths, args: ProfileCompareArgs, cx: &mut Context<Settings>) {
        if self.loading.is_none() {
            self.notice = None;
            self.read(paths, Some(args), cx);
        }
    }

    fn finished(&mut self, outcome: Result<Outcome, ActionError>, paths: AppearancePaths, cx: &mut Context<Settings>) {
        let mut selected = self.selected();
        let (note, focus) = match outcome {
            Ok(Outcome::Saved(name)) => {
                self.name.update(cx, TextInput::clear);
                selected = Some(ProfileCompareArgs {
                    from: None,
                    to: name.clone(),
                });
                log::info!("STUDIO event=profile-saved");
                (format!("Saved “{name}”. Your desktop is unchanged."), Focus::Reference)
            }
            Ok(Outcome::Applied(revision, note)) => {
                self.undo_revision = Some(revision);
                log::info!("STUDIO event=profile-applied revision={revision}");
                (note, Focus::Undo)
            }
            Ok(Outcome::Undone(note)) => {
                self.undo_revision = None;
                log::info!("STUDIO event=profile-undone");
                (note, Focus::Apply)
            }
            Err(error) => (error.message, Focus::Name),
        };
        self.notice = Some(note);
        self.focus_after_write = Some(focus);
        self.read(paths, selected, cx);
    }
}

impl AppearancePage {
    pub(crate) fn browsing_profiles(&self) -> bool {
        self.profiles.is_some()
    }

    pub(crate) fn toggle_profiles(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.in_flight() || self.browsing_history() {
            return;
        }
        if self.browsing_profiles() {
            self.leave_library(cx);
            window.focus(&self.profile_focus, cx);
            log::info!("STUDIO event=profiles-closed");
        } else if self.state.has_unsaved_edits() || self.state.trial.is_some() {
            self.state.status = "Save or undo your draft before opening profiles.".into();
        } else if !self.state.load_error {
            self.inspector.choices.hide();
            self.pause_preview();
            self.scroll.set_offset(Default::default());
            self.profiles = Some(Browser::open(self.state.paths.clone(), window, cx));
        }
        cx.notify();
    }

    pub(super) fn prepare_profiles(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(browser) = &mut self.profiles else { return };
        let busy = self.state.in_flight();
        browser.name.update(cx, |input, _| {
            input.set_palette(p);
            input.set_disabled(busy);
        });
        if browser.invalidated && !busy {
            self.inspector.choices.hide();
            browser.load(self.state.paths.clone(), cx);
        }
        if !busy && browser.loading.is_none() {
            if let Some(target) = browser.focus_after_write.take() {
                browser.focus(target, window, cx);
            } else if browser.undo.is_focused(window) && browser.undo_revision.is_none()
                || browser.apply.is_focused(window) && !browser.can_apply()
                || (browser.from.is_focused(window) || browser.to.is_focused(window)) && browser.count() < 2
            {
                browser.focus(Focus::Name, window, cx);
            }
        }
    }

    fn save_named(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(browser) = &self.profiles else { return };
        let Some(library) = &browser.library else { return };
        let name = browser.name.read(cx).text().to_owned();
        if !name.trim().is_empty() {
            self.write_combination(
                Edit::Save(ProfileSaveArgs {
                    name,
                    expected_revision: Some(library.revision),
                }),
                window,
                cx,
            );
        }
    }

    fn apply_selected(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(browser) = self.profiles.as_ref().filter(|b| b.can_apply()) else {
            return;
        };
        let Some(comparison) = &browser.comparison else { return };
        let args = ProfileApplyArgs {
            name: comparison.to.summary.name.clone(),
            review: comparison.to.review.clone(),
        };
        self.write_combination(Edit::Apply(args), window, cx);
    }

    pub(crate) fn undo_profile(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if let Some(revision) = self.profiles.as_ref().and_then(|b| b.undo_revision) {
            self.write_combination(Edit::Undo(revision), window, cx);
        }
    }

    fn write_combination(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.in_flight() || self.profiles.as_ref().is_none_or(|b| b.loading.is_some()) {
            return;
        }
        self.close_choices(window, cx);
        self.state.busy = true;
        let paths = self.state.paths.clone();
        let task = cx.background_executor().spawn(async move {
            let result = edit.write(&paths);
            (result, AppearanceState::load(paths))
        });
        cx.spawn(async move |this, cx| {
            let (result, loaded) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.adopt_after_write(loaded);
                if let Some(browser) = &mut page.profiles {
                    browser.finished(result, page.state.paths.clone(), cx);
                }
                page.check_store(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
