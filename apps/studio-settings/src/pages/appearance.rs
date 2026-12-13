// SPDX-License-Identifier: MIT
//! Appearance page: theme, wallpaper, Studio Mode, and reduced motion.

mod catalog;

use crate::Settings;
use crate::pages::common::{tab_focus, toggled};
use crate::pages::{FooterMode, SettingsPage};
use crate::theme::{self, Palette};
use crowbar_actions::ActionError;
use crowbar_actions::appearance::{
    self, AppearanceEdits, AppearancePaths, AppearancePreferences as Preferences, AppearanceRevision, NoAnimations,
    Theme, Wallpaper,
};
use crowbar_theme::store::{ShellAssetName, builtin_background_path};
use crowbar_ui::{divider, toggle_pill};
use gpui::{Context, Div, FocusHandle, FontWeight, ObjectFit, Role, Stateful, Window, div, img, prelude::*, px, rgb};
use std::path::PathBuf;

pub(crate) fn wallpaper_path(wallpaper: Wallpaper) -> Option<PathBuf> {
    builtin_background_path(wallpaper.background_filename(), ShellAssetName::Shipped)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadState {
    Ready,
    Loading,
    ChangedDuringLoad,
}

/// Pure, GPUI-independent state machine for Appearance preferences and live theme previewing.
pub(crate) struct AppearanceState {
    pub(crate) paths: AppearancePaths,
    revision: Option<AppearanceRevision>,
    external: Option<AppearanceRevision>,
    refresh_warning: Option<(String, String)>,
    pub(crate) draft: Preferences,
    selection: AppearanceEdits,
    live_theme: theme::LiveTheme,
    catalog: Vec<crowbar_theme::Theme>,
    catalog_draft: Option<catalog::Draft>,
    pub(crate) previewing: bool,
    pub(crate) load_error: bool,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    read: ReadState,
    pub(crate) status: String,
}

struct PendingSave {
    paths: AppearancePaths,
    expected: AppearanceRevision,
    draft: Preferences,
    selection: AppearanceEdits,
    catalog_draft: Option<catalog::Draft>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveOutcome {
    Failed,
    Saved,
    Refresh,
}

struct SavedAppearance {
    revision: AppearanceRevision,
    live_theme: theme::LiveTheme,
    theme_sync_warning: Option<String>,
    restart_notice: Option<String>,
}

impl PendingSave {
    fn run(self) -> Result<SavedAppearance, String> {
        let saved = if let Some(choice) = self.catalog_draft {
            let edit = appearance::CatalogEdit {
                theme: &choice.theme,
                background: choice.background.as_deref(),
                digest: choice.digest,
                studio: self.selection.studio.then_some(self.draft.studio),
                reduced_motion: self.selection.reduced_motion.then_some(self.draft.reduced_motion),
            };
            appearance::save_catalog_checked(&self.paths, &self.expected, edit, &NoAnimations)
        } else {
            appearance::save_checked(&self.paths, &self.draft, &self.expected, self.selection, &NoAnimations)
        }
        .map_err(|e| e.to_string())?;
        Ok(SavedAppearance {
            live_theme: theme::LiveTheme::from_active(saved.active_theme, Some(&saved.revision)),
            revision: saved.revision,
            theme_sync_warning: saved.theme_sync_warning,
            restart_notice: saved.applications.and_then(appearance::AppReport::restart_notice),
        })
    }
}

fn choice_hover(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    style.underline()
}

impl AppearanceState {
    fn new(paths: AppearancePaths, live_theme: theme::LiveTheme, read: ReadState) -> Self {
        Self {
            paths,
            revision: None,
            external: None,
            refresh_warning: None,
            draft: live_theme.fallback.clone(),
            selection: AppearanceEdits::default(),
            live_theme,
            catalog: Vec::new(),
            catalog_draft: None,
            previewing: false,
            load_error: false,
            error: None,
            busy: false,
            read,
            status: String::new(),
        }
    }

    pub(crate) fn load(paths: AppearancePaths) -> Self {
        let (revision, active) = match appearance::load_for_edit(&paths) {
            Ok((revision, active)) => (Ok(revision), active),
            Err(error) => (Err(error), appearance::load_active_theme(&paths)),
        };
        let live_theme = theme::LiveTheme::from_active(active, revision.as_ref().ok());
        let mut state = Self::new(paths, live_theme, ReadState::Ready);
        state.catalog = catalog::ordered(appearance::theme_catalog(&state.paths));
        match revision {
            Ok(revision) => state.adopt(revision),
            Err(error) => {
                state.load_error = true;
                state.error = Some(error.message);
            }
        }
        state
    }

    fn adopt(&mut self, revision: AppearanceRevision) {
        self.draft = revision.preferences().clone();
        self.revision = Some(revision);
        self.external = None;
        self.catalog_draft = None;
    }

    fn saved(&self) -> Option<&Preferences> {
        self.revision.as_ref().and_then(AppearanceRevision::saved)
    }

    fn in_flight(&self) -> bool {
        self.busy || self.read != ReadState::Ready
    }

    fn targets_theme(&self) -> bool {
        self.revision.as_ref().map_or(self.selection.theme, |base| {
            self.selection
                .targets_theme(base, self.external.as_ref().unwrap_or(base))
        })
    }

    fn showing_builtin(&self, theme: Theme) -> bool {
        self.live_theme.id == theme.theme_id()
            && self
                .external
                .as_ref()
                .or(self.revision.as_ref())
                .is_none_or(AppearanceRevision::uses_builtin_theme)
    }

    fn theme_selected(&self, theme: Theme) -> bool {
        if let Some(draft) = &self.catalog_draft {
            return catalog::preset(&draft.theme) == Some(theme);
        }
        if self.targets_theme() {
            self.draft.theme == theme
        } else {
            self.showing_builtin(theme)
        }
    }

    pub(crate) fn active_palette(&self) -> Palette {
        if let Some(draft) = &self.catalog_draft
            && !self.displayed().studio
        {
            return Palette::from_theme(&draft.theme);
        }
        self.live_theme
            .resolve(self.previewing.then_some(&self.displayed()), self.targets_theme())
    }

    fn latest(&self) -> &Preferences {
        self.external
            .as_ref()
            .map_or_else(|| self.baseline(), AppearanceRevision::preferences)
    }

    fn displayed(&self) -> Preferences {
        let latest = self.latest();
        Preferences {
            theme: if self.targets_theme() {
                self.draft.theme
            } else {
                latest.theme
            },
            wallpaper: if self.selection.wallpaper {
                self.draft.wallpaper
            } else {
                latest.wallpaper
            },
            studio: if self.selection.studio {
                self.draft.studio
            } else {
                latest.studio
            },
            reduced_motion: if self.selection.reduced_motion {
                self.draft.reduced_motion
            } else {
                latest.reduced_motion
            },
            ..self.draft
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.selection.any() || self.saved() != Some(&self.draft)
    }

    fn baseline(&self) -> &Preferences {
        self.revision
            .as_ref()
            .map_or(&self.live_theme.fallback, AppearanceRevision::preferences)
    }

    pub(crate) fn has_unsaved_edits(&self) -> bool {
        self.selection.any() || &self.draft != self.baseline()
    }

    pub(crate) fn can_save(&self) -> bool {
        self.dirty() && !self.load_error && !self.in_flight()
    }

    pub(crate) fn select_theme(&mut self, theme: Theme) -> bool {
        if self.in_flight() {
            return false;
        }
        if self.catalog_draft.take().is_some() {
            self.selection.wallpaper = false;
            self.draft.wallpaper = self.baseline().wallpaper;
        }
        self.draft.theme = theme;
        self.selection.theme = !self.showing_builtin(theme)
            || self
                .revision
                .as_ref()
                .is_some_and(|base| !base.uses_builtin_theme() || base.preferences().theme != theme);
        self.mark_changed();
        true
    }

    pub(crate) fn select_wallpaper(&mut self, wallpaper: Wallpaper) -> bool {
        if self.in_flight() {
            return false;
        }
        self.catalog_draft = None;
        self.draft.wallpaper = wallpaper;
        self.selection.wallpaper = true;
        self.mark_changed();
        true
    }

    pub(crate) fn toggle_studio(&mut self) -> bool {
        if self.in_flight() {
            return false;
        }
        let value = !self.displayed().studio;
        self.selection.studio = value != self.latest().studio;
        self.draft.studio = if self.selection.studio {
            value
        } else {
            self.baseline().studio
        };
        self.mark_changed();
        true
    }

    pub(crate) fn toggle_reduced_motion(&mut self) -> bool {
        if self.in_flight() {
            return false;
        }
        let value = !self.displayed().reduced_motion;
        self.selection.reduced_motion = value != self.latest().reduced_motion;
        self.draft.reduced_motion = if self.selection.reduced_motion {
            value
        } else {
            self.baseline().reduced_motion
        };
        self.mark_changed();
        true
    }

    fn mark_changed(&mut self) {
        self.previewing = self.has_unsaved_edits();
        if !self.previewing
            && let Some(latest) = self.external.take()
        {
            self.adopt(latest);
        }
        self.status.clear();
        if !self.load_error {
            self.error = None;
        }
    }

    fn begin_save(&mut self) -> Option<PendingSave> {
        if !self.can_save() {
            return None;
        }
        let expected = self.revision.clone()?;
        self.busy = true;
        self.error = None;
        self.status = "Saving…".into();
        Some(PendingSave {
            paths: self.paths.clone(),
            expected,
            draft: self.draft.clone(),
            selection: self.selection,
            catalog_draft: self.catalog_draft.clone(),
        })
    }

    fn finish_save(&mut self, result: Result<SavedAppearance, String>) -> SaveOutcome {
        self.busy = false;
        match result {
            Ok(saved) => {
                let refresh = self.external.as_ref().is_some_and(|rev| rev != &saved.revision);
                self.live_theme = saved.live_theme;
                self.adopt(saved.revision);
                self.selection = AppearanceEdits::default();
                self.previewing = false;
                self.error = saved.theme_sync_warning;
                if let Some(warning) = &self.error {
                    log::warn!("STUDIO event=theme-sync-failed {warning}");
                }
                self.status = saved
                    .restart_notice
                    .map_or_else(|| "Saved.".into(), |notice| format!("Saved. {notice}."));
                if refresh {
                    self.refresh_warning = self.error.clone().map(|warning| (warning, self.status.clone()));
                    SaveOutcome::Refresh
                } else {
                    SaveOutcome::Saved
                }
            }
            Err(error) => {
                self.error = Some(error);
                self.status = "Changes not saved.".into();
                SaveOutcome::Failed
            }
        }
    }

    pub(crate) fn undo(&mut self) -> bool {
        if self.in_flight() || (!self.has_unsaved_edits() && !self.previewing) {
            return false;
        }
        if let Some(latest) = self.external.take() {
            self.adopt(latest);
        } else {
            self.draft = self.baseline().clone();
        }
        self.selection = AppearanceEdits::default();
        self.catalog_draft = None;
        self.previewing = false;
        self.status = "Preview reset.".into();
        if !self.load_error {
            self.error = None;
        }
        true
    }

    fn begin_reload(&mut self) -> Option<AppearancePaths> {
        if self.in_flight() {
            return None;
        }
        self.read = ReadState::Loading;
        Some(self.paths.clone())
    }

    fn finish_reload(&mut self, loaded: Self) -> bool {
        let retry = self.read == ReadState::ChangedDuringLoad;
        self.read = ReadState::Ready;
        if retry {
            return false;
        }
        let warning = self.refresh_warning.take();
        if loaded.load_error {
            self.error = match (warning, loaded.error) {
                (Some((saved, _)), Some(read)) => Some(format!("{saved} {read}")),
                (_, error) => error,
            };
            self.load_error = true;
            self.status.clear();
        } else {
            *self = loaded;
            if let Some((error, status)) = warning {
                self.error = Some(error);
                self.status = status;
            } else {
                self.status = "Reloaded saved preferences.".into();
            }
        }
        true
    }

    /// Reconciles an external appearance change reported by
    /// `crowbar_actions::watch::AppearanceWatcher` (for example from `crowbar`
    /// or the Agent).
    pub(crate) fn apply_external_snapshot(
        &mut self,
        revision: Result<AppearanceRevision, ActionError>,
        active: crowbar_theme::ActiveTheme,
    ) {
        if self.read != ReadState::Ready {
            self.read = ReadState::ChangedDuringLoad;
            return;
        }
        let keep_draft = self.previewing || self.has_unsaved_edits() || self.busy;
        let latest = match revision {
            Ok(latest) => latest,
            Err(error) => {
                log::warn!("STUDIO event=appearance-watch-invalid-preferences {}", error.message);
                self.load_error = true;
                self.error = Some(error.message);
                self.status.clear();
                return;
            }
        };
        if latest.choice().revision() != 0
            && self
                .latest_revision()
                .is_some_and(|seen| seen.choice().revision() > latest.choice().revision())
        {
            return;
        }
        self.live_theme = theme::LiveTheme::from_active(active, Some(&latest));
        if self.load_error || (!keep_draft && self.revision.as_ref() != Some(&latest)) {
            self.error = None;
        }
        self.load_error = false;
        if keep_draft {
            self.external = Some(latest);
        } else {
            self.adopt(latest);
        }
    }

    fn wallpaper_selected(&self, wallpaper: Wallpaper) -> bool {
        if self.selection.wallpaper {
            self.draft.wallpaper == wallpaper
        } else {
            self.external
                .as_ref()
                .or(self.revision.as_ref())
                .is_some_and(|rev| rev.preferences().wallpaper == wallpaper && rev.uses_builtin_wallpaper())
        }
    }

    pub(crate) fn footer_status(&self) -> String {
        if self.read != ReadState::Ready {
            "Loading appearance…".into()
        } else if self.load_error {
            "Cannot read the saved appearance.".into()
        } else if !self.status.is_empty() {
            self.status.clone()
        } else if self.dirty() {
            "Preview · not saved".into()
        } else {
            "All changes saved".into()
        }
    }
}

pub(crate) struct AppearancePage {
    pub(crate) state: AppearanceState,
    wallpaper_paths: [Option<PathBuf>; 3],
    theme_handles: [FocusHandle; 3],
    wallpaper_handles: [FocusHandle; 3],
    studio_handle: FocusHandle,
    reduced_motion_handle: FocusHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppearanceToggle {
    Studio,
    ReducedMotion,
}

struct ToggleRowSpec<'a> {
    id: &'static str,
    handle: &'a FocusHandle,
    toggle: AppearanceToggle,
    title: &'static str,
    description: &'static str,
    value: bool,
}

impl AppearancePage {
    pub(crate) fn new(paths: AppearancePaths, cx: &mut Context<Settings>) -> Self {
        let state = AppearanceState::new(paths, theme::LiveTheme::initial(), ReadState::Loading);
        Self {
            state,
            wallpaper_paths: [None, None, None],
            theme_handles: [tab_focus(cx), tab_focus(cx), tab_focus(cx)],
            wallpaper_handles: [tab_focus(cx), tab_focus(cx), tab_focus(cx)],
            studio_handle: tab_focus(cx),
            reduced_motion_handle: tab_focus(cx),
        }
    }

    pub(crate) fn finish_open(&mut self, state: AppearanceState, wallpaper_paths: [Option<PathBuf>; 3]) {
        log::info!(
            "STUDIO event=opened theme={:?} studio={} reduced_motion={} wallpaper={:?}",
            state.draft.theme,
            state.draft.studio,
            state.draft.reduced_motion,
            state.draft.wallpaper
        );
        self.state = state;
        self.wallpaper_paths = wallpaper_paths;
    }

    pub(crate) fn initial_focus(&self) -> &FocusHandle {
        &self.theme_handles[0]
    }

    pub(crate) fn active_palette(&self) -> Palette {
        self.state.active_palette()
    }

    fn log_preview(&self) {
        let preview = self.state.displayed();
        log::info!(
            "STUDIO event=preview theme={:?} studio={} reduced_motion={} wallpaper={:?}",
            preview.theme,
            preview.studio,
            preview.reduced_motion,
            preview.wallpaper
        );
    }

    fn theme_choice(
        &self,
        index: usize,
        theme: Theme,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Stateful<Div> {
        let selected = self.state.theme_selected(theme);
        let preview = theme::palette_for_preferences(&Preferences {
            theme,
            studio: self.state.displayed().studio,
            ..Preferences::default()
        });
        let handle = &self.theme_handles[index];
        let focus = handle.is_focused(window);
        let focus_click = handle.clone();
        div()
            .id(("theme", index))
            .role(Role::RadioButton)
            .aria_label(format!("Theme: {}", theme.label()))
            .aria_disabled(self.state.in_flight())
            .aria_toggled(toggled(selected))
            .track_focus(handle)
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded(px(12.))
            .border_2()
            .border_color(rgb(if focus || selected { p.focus } else { p.line }))
            .when(focus, gpui::Styled::border_dashed)
            .bg(rgb(p.surface))
            .cursor_pointer()
            .hover(choice_hover)
            .child(
                div()
                    .h(px(72.))
                    .rounded(px(6.))
                    .bg(rgb(preview.canvas))
                    .p_3()
                    .flex()
                    .gap_2()
                    .child(div().w(px(18.)).rounded(px(3.)).bg(rgb(preview.surface)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap_2()
                            .child(div().h(px(5.)).w(px(42.)).rounded(px(2.)).bg(rgb(preview.text)))
                            .child(div().h(px(4.)).w_full().rounded(px(2.)).bg(rgb(preview.line)))
                            .child(div().h(px(12.)).w(px(32.)).rounded(px(3.)).bg(rgb(preview.accent))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_1()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(theme.label())
                    .child(div().text_size(px(10.)).text_color(rgb(p.muted)).child(if selected {
                        "Selected"
                    } else {
                        ""
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.pages.appearance.state.select_theme(theme) {
                    window.focus(&focus_click, cx);
                    this.close_guard.keep_editing();
                    this.pages.appearance.log_preview();
                    cx.notify();
                }
            }))
    }

    fn wallpaper_choice(
        &self,
        index: usize,
        wallpaper: Wallpaper,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Stateful<Div> {
        let selected = self.state.wallpaper_selected(wallpaper);
        let handle = &self.wallpaper_handles[index];
        let focus = handle.is_focused(window);
        let focus_click = handle.clone();
        let preview = if self.state.displayed().studio {
            div()
                .h(px(72.))
                .rounded(px(6.))
                .bg(rgb(p.canvas))
                .p_2()
                .flex()
                .flex_col()
                .justify_between()
                .items_center()
                .child(div().w_full().h(px(5.)).rounded(px(2.)).bg(rgb(p.surface)))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(p.muted))
                        .child("Neutral canvas"),
                )
                .child(div().w(px(28.)).h(px(4.)).rounded_full().bg(rgb(p.line)))
        } else {
            let mut box_div = div().h(px(72.)).rounded(px(6.)).overflow_hidden().bg(rgb(0x080d12));
            if let Some(path) = self.wallpaper_paths[index].clone() {
                box_div = box_div.child(img(path).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover));
            }
            box_div
        };
        div()
            .id(("wallpaper", index))
            .role(Role::RadioButton)
            .aria_label(format!("Wallpaper: {}", wallpaper.label()))
            .aria_disabled(self.state.in_flight())
            .aria_toggled(toggled(selected))
            .track_focus(handle)
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded(px(12.))
            .border_2()
            .border_color(rgb(if focus || selected { p.focus } else { p.line }))
            .when(focus, gpui::Styled::border_dashed)
            .bg(rgb(p.surface))
            .cursor_pointer()
            .hover(choice_hover)
            .child(preview)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_1()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(wallpaper.label())
                    .child(div().text_size(px(10.)).text_color(rgb(p.muted)).child(if selected {
                        "Selected"
                    } else {
                        ""
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.pages.appearance.state.select_wallpaper(wallpaper) {
                    window.focus(&focus_click, cx);
                    this.close_guard.keep_editing();
                    this.pages.appearance.log_preview();
                    cx.notify();
                }
            }))
    }

    fn toggle_row(
        &self,
        spec: ToggleRowSpec<'_>,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Stateful<Div> {
        let focus_click = spec.handle.clone();
        let toggle = spec.toggle;
        div()
            .id(spec.id)
            .role(Role::Switch)
            .aria_label(spec.title)
            .aria_description(spec.description)
            .aria_disabled(self.state.in_flight())
            .aria_toggled(toggled(spec.value))
            .track_focus(spec.handle)
            .flex()
            .items_center()
            .gap_5()
            .py_4()
            .px_3()
            .rounded(px(10.))
            .border_2()
            .border_color(rgb(if spec.handle.is_focused(window) {
                p.focus
            } else {
                p.canvas
            }))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(p.surface)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(spec.title),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(spec.description),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(if spec.value { "On" } else { "Off" }),
            )
            .child(toggle_pill(spec.value, p))
            .on_click(cx.listener(move |this, _, window, cx| {
                let changed = match toggle {
                    AppearanceToggle::Studio => this.pages.appearance.state.toggle_studio(),
                    AppearanceToggle::ReducedMotion => this.pages.appearance.state.toggle_reduced_motion(),
                };
                if changed {
                    window.focus(&focus_click, cx);
                    this.close_guard.keep_editing();
                    this.pages.appearance.log_preview();
                    cx.notify();
                }
            }))
    }
}

impl SettingsPage for AppearancePage {
    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some(paths) = self.state.begin_reload() else {
            return false;
        };
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { AppearanceState::load(paths) });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                if !page.state.finish_reload(loaded) {
                    page.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn dirty(&self) -> bool {
        !self.state.in_flight() && self.state.dirty()
    }

    fn has_unsaved_edits(&self) -> bool {
        self.state.has_unsaved_edits()
    }

    fn save(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some(save) = self.state.begin_save() else {
            return false;
        };
        cx.notify();
        let task = cx.background_executor().spawn(async move { save.run() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(saved) => {
                        let draft = saved.revision.preferences();
                        log::info!(
                            "STUDIO event=saved theme={:?} studio={} reduced_motion={} wallpaper={:?}",
                            draft.theme,
                            draft.studio,
                            draft.reduced_motion,
                            draft.wallpaper
                        );
                    }
                    Err(error) => {
                        log::warn!("STUDIO event=save-failed {error}");
                    }
                }
                let page = &mut this.pages.appearance;
                let outcome = page.state.finish_save(result);
                if outcome != SaveOutcome::Failed {
                    this.close_guard.keep_editing();
                }
                if outcome == SaveOutcome::Refresh {
                    page.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn undo(&mut self, cx: &mut Context<Settings>) -> bool {
        if self.state.undo() {
            log::info!("STUDIO event=undo");
            cx.notify();
            true
        } else {
            false
        }
    }

    fn footer_mode(&self) -> FooterMode {
        FooterMode::SaveUndo
    }

    fn primary_label(&self) -> &'static str {
        if self.state.busy { "Saving…" } else { "Save changes" }
    }

    fn can_primary(&self) -> bool {
        self.state.can_save()
    }

    fn can_refresh(&self) -> bool {
        !self.state.in_flight()
    }

    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn reload_label(&self) -> &'static str {
        "Reload saved"
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.error.clone()
    }

    fn clear_transient_status(&mut self) {
        self.state.status.clear();
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let displayed = self.state.displayed();
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .child("Make it yours."),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(p.muted))
                            .child("A comfortable surface. A calmer workspace."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Appearance"),
                    )
                    .child(
                        div().flex().gap_3().children(
                            Theme::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(i, t)| self.theme_choice(i, t, p, window, cx)),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(if displayed.studio {
                                "Studio Mode is showing neutral grays. Your selected mode is kept for later."
                            } else {
                                "Previewed here immediately. Save to remember your choice."
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Wallpaper"),
                    )
                    .child(
                        div().flex().gap_3().children(
                            Wallpaper::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(i, w)| self.wallpaper_choice(i, w, p, window, cx)),
                        ),
                    )
                    .when(displayed.studio, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.muted))
                                .child("Studio Mode uses a neutral canvas. Your selected wallpaper is kept for later."),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .child(self.toggle_row(
                        ToggleRowSpec {
                            id: "toggle-studio",
                            handle: &self.studio_handle,
                            toggle: AppearanceToggle::Studio,
                            title: "Studio Mode",
                            description: "Use neutral grays for visual work. This does not calibrate your display.",
                            value: displayed.studio,
                        },
                        p,
                        window,
                        cx,
                    ))
                    .child(divider(p))
                    .child(self.toggle_row(
                        ToggleRowSpec {
                            id: "toggle-reduced-motion",
                            handle: &self.reduced_motion_handle,
                            toggle: AppearanceToggle::ReducedMotion,
                            title: "Reduced motion preference",
                            description: "Saved for compatible desktops. This desktop has no animations.",
                            value: displayed.reduced_motion,
                        },
                        p,
                        window,
                        cx,
                    )),
            )
            .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(
                "Saved appearance and wallpaper also apply to the shell. Other applications keep their own themes.",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::appearance::AppearanceSetArgs;
    use crowbar_actions::watch::AppearanceWatcher;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempAppearance {
        root: PathBuf,
        paths: AppearancePaths,
    }

    impl TempAppearance {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "cb-appearance-page-{label}-{}-{stamp}-{id}",
                std::process::id()
            ));
            let cfg = root.join("xdg/crowbaros");
            let sys = root.join("sys-themes");
            fs::create_dir_all(&cfg).unwrap();
            fs::create_dir_all(&sys).unwrap();
            Self {
                paths: AppearancePaths::in_dir(cfg, sys),
                root,
            }
        }
    }

    impl Drop for TempAppearance {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn fresh_account_is_dirty_for_save_but_has_no_unsaved_edits_to_block_close() {
        let fx = TempAppearance::new("fresh");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert_eq!(state.draft, Preferences::default());
        assert!(state.theme_selected(Theme::Dark));
        assert!(state.wallpaper_selected(Wallpaper::SignalFeather));
        assert_eq!(state.active_palette(), Palette::from_theme(&Theme::Dark.builtin()));
        assert!(state.dirty(), "first run allows saving default preferences");
        assert!(
            !state.has_unsaved_edits(),
            "closing without edits on a fresh account must not prompt"
        );

        assert!(state.select_theme(Theme::Light));
        assert!(state.previewing);
        assert!(!state.active_palette().is_dark);
        assert!(state.has_unsaved_edits());
        assert_eq!(state.footer_status(), "Preview · not saved");

        assert!(state.undo());
        assert!(!state.previewing);
        assert!(!state.has_unsaved_edits());
        assert_eq!(state.draft.theme, Theme::Dark);
        let store = fx.paths.theme_store();
        assert!(!store.appearance_directory().exists());
        save_and_reload(&mut state);
        let saved = store.saved_appearance().unwrap().unwrap();
        assert_eq!(saved.revision(), 1);
        assert_eq!(saved.theme_id(), "nullkeel-dark");
        assert_eq!(saved.preferences(), Preferences::default());
        assert!(!state.dirty());
    }

    #[test]
    fn hovered_choice_borders_stay_legible_on_light_canvas() {
        let hover = super::choice_hover(gpui::StyleRefinement::default());
        let opacity = f64::from(hover.opacity.unwrap_or(1.0));
        for theme in [Theme::Light, Theme::WarmPaper, Theme::Dark] {
            let c = theme.builtin().colors;
            let line = crowbar_theme::mix(c.canvas, c.line, opacity);
            assert!(crowbar_theme::contrast_ratio(line, c.canvas) >= 3.0, "{theme:?}");
        }
    }

    #[test]
    fn save_roundtrip_and_reload_go_through_crowbar_actions() {
        let fx = TempAppearance::new("roundtrip");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::WarmPaper));
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));

        let save = state.begin_save().unwrap();
        assert!(state.busy);
        assert!(!state.select_theme(Theme::Light), "edits locked while saving");

        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);
        assert!(!state.busy);
        assert!(!state.dirty());
        assert!(!state.has_unsaved_edits());
        assert!(!state.undo(), "undo on clean appearance must be a no-op");
        assert_eq!(
            state.footer_status(),
            "Saved. Reopen running apps for the new colors (Foot, GTK 3, GTK 4)."
        );

        assert!(state.select_theme(Theme::Light));
        reload(&mut state);
        assert_eq!(state.draft.theme, Theme::WarmPaper);
        assert_eq!(state.footer_status(), "Reloaded saved preferences.");
    }

    #[test]
    fn a_builtin_catalog_picture_is_selected_only_while_its_pixels_match() {
        let fx = TempAppearance::new("catalog-highlight");
        appearance::apply_theme(&fx.paths, "nullkeel-dark", Some("nightwatch.png")).unwrap();
        let state = AppearanceState::load(fx.paths.clone());
        assert!(state.wallpaper_selected(Wallpaper::Nightwatch));
        assert!(!state.wallpaper_selected(Wallpaper::SignalFeather));
        for origin in [
            appearance::WallpaperOrigin::Personal,
            appearance::WallpaperOrigin::Bundled,
            appearance::WallpaperOrigin::Ambiguous,
        ] {
            let bytes = origin.encode(1, 1, [8; 16], &[1; 4]).unwrap();
            let mut lock = fx.paths.theme_store().lock_appearance().unwrap();
            let prefs = lock.current().preferences();
            lock.commit(&prefs, None, crowbar_theme::store::WallpaperEdit::Replace(&bytes))
                .unwrap();
            drop(lock);
            let replaced = AppearanceState::load(fx.paths.clone());
            assert!(!replaced.wallpaper_selected(Wallpaper::Nightwatch), "{origin:?}");
        }
    }

    #[test]
    fn a_wallpaper_only_draft_previews_the_new_builtin_theme_it_will_keep() {
        let fx = TempAppearance::new("preview-merged");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        let store = fx.paths.theme_store();
        store
            .apply_theme("nullkeel-light", Some("signal-feather.png"), None)
            .unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert!(!state.active_palette().is_dark);
        assert!(state.wallpaper_selected(Wallpaper::Nightwatch));
        assert!(state.theme_selected(Theme::Light));
        assert!(!state.theme_selected(Theme::Dark));
        let preview = state.active_palette();
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.active_palette().canvas, preview.canvas);
        assert_eq!(state.draft.theme, Theme::Light);
        assert_eq!(state.draft.wallpaper, Wallpaper::Nightwatch);
    }

    #[test]
    fn a_theme_preview_follows_untouched_studio_and_motion_settings() {
        let fx = TempAppearance::new("preview-toggles");
        let mut state = theme_draft_with_external_toggles(&fx);
        assert!(state.displayed().studio);
        assert!(!state.displayed().reduced_motion);
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.draft.theme, Theme::Light);
        assert!(state.draft.studio);
        assert!(!state.draft.reduced_motion);
        assert_eq!(state.active_palette(), Palette::studio_neutral());
    }

    #[test]
    fn toggling_back_to_the_external_values_keeps_only_the_theme_edit() {
        let fx = TempAppearance::new("toggle-back");
        let mut state = theme_draft_with_external_toggles(&fx);
        for _ in 0..2 {
            assert!(state.toggle_studio());
            assert!(state.toggle_reduced_motion());
        }
        assert!(state.displayed().studio);
        assert!(!state.displayed().reduced_motion);
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.draft.theme, Theme::Light);
        assert!(state.draft.studio);
        assert!(!state.draft.reduced_motion);
        assert!(!state.can_save());
    }

    #[test]
    fn toggling_after_external_changes_conflicts_even_when_returning_to_the_baseline() {
        let fx = TempAppearance::new("toggle-conflict");
        let mut state = theme_draft_with_external_toggles(&fx);
        assert!(state.toggle_studio());
        assert!(state.toggle_reduced_motion());
        assert!(!state.draft.studio);
        assert!(state.draft.reduced_motion);
        assert!(!state.active_palette().is_dark);
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Failed);
        let error = state.error.as_deref().unwrap();
        assert!(error.contains("Studio Mode") && error.contains("reduced motion"));
        assert!(state.undo());
        assert!(state.draft.studio);
        assert!(!state.draft.reduced_motion);
        assert_eq!(state.draft.theme, Theme::Dark);
    }

    fn theme_draft_with_external_toggles(fx: &TempAppearance) -> AppearanceState {
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::Light));
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(true),
                reduced_motion: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        state
    }

    #[test]
    fn a_motion_draft_follows_a_new_builtin_wallpaper() {
        let fx = TempAppearance::new("preview-wallpaper");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        fx.paths
            .theme_store()
            .apply_theme("nullkeel-dark", Some("nightwatch.png"), None)
            .unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert!(state.wallpaper_selected(Wallpaper::Nightwatch));
        assert!(!state.wallpaper_selected(Wallpaper::SignalFeather));
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.draft.wallpaper, Wallpaper::Nightwatch);
    }

    #[test]
    fn choosing_dark_after_a_wallpaper_and_an_external_light_change_preserves_both_edits() {
        let fx = TempAppearance::new("combined-edit");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        fx.paths
            .theme_store()
            .apply_theme("nullkeel-light", Some("signal-feather.png"), None)
            .unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert!(state.select_theme(Theme::Dark));
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert!(state.error.as_deref().unwrap().contains("theme"));
        assert!(state.wallpaper_selected(Wallpaper::Nightwatch));
        assert_eq!(state.draft.theme, Theme::Dark);
        assert_eq!(fx.paths.theme_store().load_active().theme_id, "nullkeel-light");
    }

    #[test]
    fn a_choice_matching_a_watcher_update_still_differs_from_the_draft_baseline() {
        let fx = TempAppearance::new("baseline-selection");
        let store = fx.paths.theme_store();
        store.apply_theme("nord", None, None).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        for id in ["nullkeel-dark", "tokyo-night"] {
            store.apply_theme(id, None, None).unwrap();
            let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
            state.apply_external_snapshot(Ok(revision), active);
            if id == "nullkeel-dark" {
                assert!(state.select_theme(Theme::Dark));
            }
        }
        assert_eq!(state.active_palette().canvas, Theme::Dark.builtin().colors.canvas);
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert_eq!(store.load_active().theme_id, "tokyo-night");
    }

    #[test]
    fn a_warning_survives_refreshing_a_newer_choice_after_publication() {
        let fx = TempAppearance::new("newer-with-warning");
        let mut state = AppearanceState::load(fx.paths.clone());
        let css = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
        fs::create_dir_all(&css).unwrap();
        assert!(state.select_theme(Theme::Light));
        let saved = state.begin_save().unwrap().run().unwrap();
        let warning = saved.theme_sync_warning.clone().unwrap();
        fs::remove_dir(css).unwrap();
        fx.paths.theme_store().apply_theme("warm-paper", None, None).unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert_eq!(state.finish_save(Ok(saved)), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.draft.theme, Theme::WarmPaper);
        assert_eq!(state.live_theme.id, "warm-paper");
        assert!(!state.dirty());
        assert_eq!(state.error, Some(warning));
        reload(&mut state);
        assert!(state.error.is_none());
    }

    #[test]
    fn a_watcher_change_after_publication_survives_the_save_callback() {
        let fx = TempAppearance::new("save-callback");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        let saved = state.begin_save().unwrap().run();
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                ..Default::default()
            },
        )
        .unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert_eq!(state.finish_save(saved), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.draft.theme, Theme::Light);
        assert!(!state.active_palette().is_dark);
        assert!(!state.draft.reduced_motion);
        assert!(!state.dirty());
    }

    #[test]
    fn a_motion_draft_merges_a_theme_selected_elsewhere_and_adopts_the_saved_values() {
        let fx = TempAppearance::new("merge-motion");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        let pending = state.begin_save().unwrap();
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Saved);
        assert_eq!(state.draft.theme, Theme::Light);
        assert!(!state.draft.reduced_motion);
        assert_eq!(state.saved(), Some(&state.draft));
        assert!(!state.dirty());
        assert!(!state.active_palette().is_dark);
        assert_eq!(appearance::load_preferences(&fx.paths).unwrap().as_ref(), state.saved());
    }

    #[test]
    fn a_dark_choice_and_wallpaper_stay_in_the_draft_after_a_watcher_reports_light() {
        let fx = TempAppearance::new("watch-selection");
        let store = fx.paths.theme_store();
        store.apply_theme("nord", Some("signal-feather.png"), None).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::Dark));
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                ..Default::default()
            },
        )
        .unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert!(state.error.as_deref().unwrap().contains("theme"));
        assert_eq!(state.draft.theme, Theme::Dark);
        assert!(state.wallpaper_selected(Wallpaper::Nightwatch));
        assert_eq!(store.load_active().theme_id, "nullkeel-light");
        assert!(state.undo());
        assert_eq!(state.draft.theme, Theme::Light);
        assert!(!state.has_unsaved_edits());
    }

    #[test]
    fn a_dark_theme_switch_conflicts_with_a_theme_draft_and_keeps_the_preview() {
        let fx = TempAppearance::new("dark-conflict");
        let store = fx.paths.theme_store();
        store.apply_theme("nord", Some("signal-feather.png"), None).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::Light));
        let pending = state.begin_save().unwrap();
        store
            .apply_theme("tokyo-night", Some("signal-feather.png"), None)
            .unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert!(state.previewing && state.has_unsaved_edits());
        assert_eq!(state.draft.theme, Theme::Light);
        assert!(state.error.as_deref().unwrap().contains("theme"));
        assert!(!state.active_palette().is_dark);
        assert_eq!(store.load_active().theme_id, "tokyo-night");
        reload(&mut state);
        assert_eq!(state.live_theme.id, "tokyo-night");
        assert!(!state.has_unsaved_edits());
    }

    #[test]
    fn a_personal_picture_replaced_during_a_wallpaper_edit_survives_the_conflict() {
        let fx = TempAppearance::new("picture-conflict");
        let store = fx.paths.theme_store();
        let (initial, _) = appearance::load_for_edit(&fx.paths).unwrap();
        appearance::set_personal_wallpaper(&fx.paths, &initial, 1, 1, &[1; 4]).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        let (latest, _) = appearance::load_for_edit(&fx.paths).unwrap();
        appearance::set_personal_wallpaper(&fx.paths, &latest, 1, 1, &[2; 4]).unwrap();
        let changed = store.saved_appearance().unwrap().unwrap();
        let bytes = changed.wallpaper_bytes(&store).unwrap().unwrap();
        assert_eq!(crowbar_theme::wallpaper::decode(&bytes).unwrap().1, &[2; 4]);
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert_eq!(store.saved_appearance().unwrap().unwrap(), changed);
        assert_eq!(changed.wallpaper_bytes(&store).unwrap(), Some(bytes));
        assert!(state.error.as_deref().unwrap().contains("wallpaper"));
        assert_eq!(state.draft.wallpaper, Wallpaper::Nightwatch);
        assert!(state.has_unsaved_edits());
    }

    #[test]
    fn the_builtin_picker_does_not_mark_a_personal_palette_with_the_same_id() {
        let fx = TempAppearance::new("same-id-picker");
        let store = fx.paths.theme_store();
        let mut personal = Theme::Dark.builtin();
        personal.name = "Ink".into();
        personal.colors.canvas = 0x102030;
        let folder = store.user_themes_dir().join(&personal.id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
        store.apply_theme(&personal.id, None, None).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert_eq!(state.active_palette().canvas, personal.colors.canvas);
        assert!(!state.theme_selected(Theme::Dark));
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        assert_eq!(state.active_palette().canvas, Theme::Dark.builtin().colors.canvas);
        assert!(state.undo());
        assert_eq!(state.active_palette().canvas, personal.colors.canvas);
        assert!(!state.theme_selected(Theme::Dark));
        assert!(state.select_theme(Theme::Dark));
        assert!(state.can_save());
        assert_eq!(state.active_palette().canvas, Theme::Dark.builtin().colors.canvas);
        save_and_reload(&mut state);
        assert!(state.theme_selected(Theme::Dark));
        assert_eq!(state.active_palette().canvas, Theme::Dark.builtin().colors.canvas);
        assert_eq!(store.get_theme(&personal.id).unwrap().colors, personal.colors);
    }

    #[test]
    fn explicitly_selecting_dark_replaces_a_different_dark_theme() {
        let fx = TempAppearance::new("select-dark");
        let store = fx.paths.theme_store();
        store.apply_theme("tokyo-night", None, Some(false)).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::Dark));
        assert!(state.can_save());
        assert!(state.has_unsaved_edits());
        assert_eq!(state.active_palette().canvas, 0x080d12);
        assert!(state.undo());
        assert_eq!(state.active_palette().canvas, 0x1a1b26);
        assert!(!state.has_unsaved_edits());
        assert!(state.select_theme(Theme::Dark));
        assert!(state.toggle_reduced_motion());
        save_and_reload(&mut state);
        assert_eq!(store.load_active().theme_id, "nullkeel-dark");
    }

    #[test]
    fn motion_save_keeps_the_committed_theme_wallpaper_and_studio_mode() {
        for (id, studio) in [("tokyo-night", false), ("nullkeel-light", true)] {
            let fx = TempAppearance::new("motion-only");
            let store = fx.paths.theme_store();
            let active = store.apply_theme(id, Some("nightwatch.png"), Some(studio)).unwrap();
            let mut state = AppearanceState::load(fx.paths.clone());
            assert!(!state.has_unsaved_edits());
            assert_eq!(state.draft.studio, studio);
            assert_eq!(state.draft.wallpaper, Wallpaper::Nightwatch);
            assert!(state.toggle_reduced_motion());
            save_and_reload(&mut state);
            assert_eq!(store.load_active(), active);
            assert!(!state.draft.reduced_motion);
        }
    }

    #[test]
    fn motion_and_studio_edits_preview_and_keep_the_installed_theme() {
        let fx = TempAppearance::new("custom-preview");
        let store = fx.paths.theme_store();
        let backgrounds = [Wallpaper::Nightwatch, Wallpaper::QuietSignal].map(|w| wallpaper_path(w).unwrap());
        let theme = store
            .save_custom_theme(
                "Harbor",
                crowbar_theme::builtin::nord().colors,
                crowbar_theme::Appearance::Dark,
                &backgrounds,
            )
            .unwrap();
        let active = store
            .apply_theme(&theme.id, Some(&theme.backgrounds[1]), Some(false))
            .unwrap();
        let palette = Palette::from_theme(&theme);
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        assert_eq!(state.active_palette(), palette);
        save_and_reload(&mut state);
        assert!(!state.draft.reduced_motion);
        assert_eq!(store.load_active(), active);

        assert!(state.toggle_studio());
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);
        assert!(state.toggle_studio());
        assert_eq!(state.active_palette(), palette);
        assert!(state.undo());
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        fs::remove_dir_all(store.user_themes_dir().join(&theme.id)).unwrap();
        reload(&mut state);
        assert!(state.draft.studio);
        assert_eq!(store.load_active().theme_id, theme.id);
        assert!(state.toggle_studio());
        assert_eq!(state.active_palette(), palette);
        save_and_reload(&mut state);
        let restored = store.load_active();
        assert_eq!(restored.theme_id, theme.id);
        assert_eq!(restored.colors, theme.colors);
        assert_eq!(restored.background, active.background);
        assert!(!restored.studio);
        assert!(!state.draft.reduced_motion);
    }

    fn catalog_index(state: &AppearanceState, id: &str) -> usize {
        state.catalog.iter().position(|entry| entry.id == id).unwrap()
    }

    #[test]
    fn catalog_preview_save_and_reload_keep_the_second_background_under_neutral_colors() {
        let fx = TempAppearance::new("catalog-second");
        let harbor = crate::tree_tests::add_harbor(&fx.paths);
        let store = fx.paths.theme_store();
        let mut state = AppearanceState::load(fx.paths.clone());
        let index = catalog_index(&state, &harbor.id);
        assert!(state.choose_design(index));
        assert_eq!(state.active_palette(), Palette::from_theme(&harbor));
        assert_eq!(state.selected_picture(), Some("harbor-east.png"));
        assert!(state.choose_picture(1, None));
        assert!(state.toggle_studio());
        assert!(state.toggle_reduced_motion());
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        assert_eq!(state.chosen_design().unwrap().name, "Harbor");
        assert_eq!(state.live_theme.name, "Nullkeel Dark");
        assert!(!store.appearance_directory().exists());
        assert!(state.undo());
        assert_eq!(state.chosen_design().unwrap().id, "nullkeel-dark");
        assert!(!store.appearance_directory().exists());
        assert!(state.choose_design(index));
        assert!(state.choose_picture(1, None));
        assert!(state.toggle_studio());
        assert!(state.toggle_reduced_motion());
        save_and_reload(&mut state);
        assert_eq!(state.live_theme.name, "Harbor");
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
        assert!(state.displayed().studio && !state.displayed().reduced_motion);
        assert_eq!(store.appearance_history().unwrap().len(), 1);
        let pixels = store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap();
        assert!(state.toggle_studio());
        assert_eq!(state.active_palette(), Palette::from_theme(&harbor));
        save_and_reload(&mut state);
        assert_eq!(
            store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap(),
            pixels
        );
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
    }

    #[test]
    fn catalog_conflict_keeps_the_draft_and_undo_reveals_the_external_choice() {
        let fx = TempAppearance::new("catalog-conflict");
        let harbor = crate::tree_tests::add_harbor(&fx.paths);
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.choose_design(catalog_index(&state, &harbor.id)));
        assert!(state.choose_picture(1, None));
        appearance::apply_theme(&fx.paths, "nord", Some("quiet-signal.png")).unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision.clone()), active);
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert!(state.has_unsaved_edits() && state.previewing);
        assert!(state.error.as_deref().unwrap().contains("theme"));
        assert_eq!(state.chosen_design().unwrap().name, "Harbor");
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
        assert_eq!(state.live_theme.name, "Nord");
        assert!(state.undo());
        assert_eq!(state.chosen_design().unwrap().name, "Nord");
        assert_eq!(state.selected_picture(), Some("quiet-signal.png"));
        assert_eq!(appearance::load_for_edit(&fx.paths).unwrap().0, revision);
    }

    #[test]
    fn catalog_art_failure_keeps_the_draft_for_a_retry_and_a_motion_save_keeps_external_art() {
        let fx = TempAppearance::new("catalog-retry");
        let harbor = crate::tree_tests::add_harbor(&fx.paths);
        let mut state = AppearanceState::load(fx.paths.clone());
        let store = fx.paths.theme_store();
        assert!(state.choose_design(catalog_index(&state, &harbor.id)));
        assert!(state.choose_picture(1, None));
        let file = store.resolve_background_path(&harbor, Some("harbor-west.png")).unwrap();
        let bytes = fs::read(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let pending = state.begin_save().unwrap();
        assert_eq!(state.finish_save(pending.run()), SaveOutcome::Failed);
        assert!(state.can_save());
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
        assert!(!store.appearance_directory().exists());
        fs::write(file, bytes).unwrap();
        save_and_reload(&mut state);
        assert!(state.toggle_reduced_motion());
        appearance::set_background(&fx.paths, "harbor-east.png").unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert_eq!(state.selected_picture(), Some("harbor-east.png"));
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.live_theme.name, "Harbor");
        assert_eq!(state.selected_picture(), Some("harbor-east.png"));
        assert!(!state.displayed().reduced_motion);
    }

    fn reload(state: &mut AppearanceState) {
        let paths = state.begin_reload().unwrap();
        assert!(state.finish_reload(AppearanceState::load(paths)));
        assert!(!state.load_error);
    }

    fn save_and_reload(state: &mut AppearanceState) {
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);
        assert!(state.error.is_none());
        reload(state);
    }

    #[test]
    fn reload_retries_a_racing_snapshot_and_preserves_edits_on_read_failure() {
        let fx = TempAppearance::new("reload-race");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::WarmPaper));
        let stale = AppearanceState::load(state.begin_reload().unwrap());
        assert!(state.begin_reload().is_none());
        assert!(!state.undo());
        let active = fx
            .paths
            .theme_store()
            .apply_theme("tokyo-night", None, Some(true))
            .unwrap();
        state.apply_external_snapshot(appearance::load_for_edit(&fx.paths).map(|r| r.0), active);
        assert!(!state.finish_reload(stale));
        assert_eq!(state.draft.theme, Theme::WarmPaper);
        reload(&mut state);
        assert!(state.draft.studio);
        assert!(state.toggle_studio());
        assert_eq!(state.active_palette().canvas, 0x1a1b26);
        let head = fx.paths.theme_store().active_path();
        fs::write(head, "partial").unwrap();
        let failed = AppearanceState::load(state.begin_reload().unwrap());
        assert!(state.finish_reload(failed));
        assert!(state.load_error);
        assert!(state.has_unsaved_edits());
        assert!(!state.can_save());
        assert_eq!(state.active_palette().canvas, 0x1a1b26);
    }

    #[test]
    fn a_damaged_external_revision_reports_the_error_and_preserves_the_draft_until_recovery() {
        let fx = TempAppearance::new("watch-recovery");
        let store = fx.paths.theme_store();
        store.apply_theme("nord", None, Some(false)).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        let old = state.active_palette();
        let draft = state.draft.clone();
        let head = store.active_path();
        let healthy = fs::read(&head).unwrap();
        fs::write(&head, b"partial").unwrap();
        let damaged = appearance::load_for_edit(&fx.paths).unwrap_err();
        state.apply_external_snapshot(Err(damaged.clone()), store.load_active());
        assert!(state.load_error);
        assert!(state.error.as_ref().unwrap().contains(&damaged.message));
        assert_eq!(state.draft, draft);
        assert_eq!(state.active_palette(), old);
        assert!(!state.can_save());
        fs::write(&head, healthy).unwrap();
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert!(!state.load_error);
        assert!(state.error.is_none());
        assert_eq!(state.draft, draft);
        assert!(state.can_save());
    }

    #[test]
    fn external_action_change_updates_open_appearance_state_via_watcher() {
        let fx = TempAppearance::new("external-watch");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle_reduced_motion());
        assert!(state.toggle_reduced_motion());
        assert!(!state.has_unsaved_edits());
        assert!(!state.previewing);
        let (handle, rx) = AppearanceWatcher::spawn(fx.paths.clone()).unwrap();

        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                wallpaper: Some(Wallpaper::QuietSignal),
                studio: Some(false),
                reduced_motion: Some(false),
            },
        )
        .unwrap();

        let snapshot = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher should deliver external appearance change");
        state.apply_external_snapshot(snapshot.revision, snapshot.active_theme);
        assert_eq!(state.draft.theme, Theme::Light);
        assert_eq!(state.draft.wallpaper, Wallpaper::QuietSignal);
        assert!(!state.draft.reduced_motion);
        assert!(!state.active_palette().is_dark);

        drop(handle);
    }

    #[test]
    fn studio_settings_save_matches_crowbar_actions_set_files() {
        let fx_ui = TempAppearance::new("parity-ui");
        let fx_cli = TempAppearance::new("parity-cli");

        let mut state = AppearanceState::load(fx_ui.paths.clone());
        assert!(state.select_theme(Theme::Light));
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        assert!(state.toggle_reduced_motion());
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);

        appearance::set(
            &fx_cli.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                wallpaper: Some(Wallpaper::Nightwatch),
                studio: Some(false),
                reduced_motion: Some(false),
            },
        )
        .unwrap();

        let snapshot = |fx: &TempAppearance| {
            let store = fx.paths.theme_store();
            let saved = store.saved_appearance().unwrap().unwrap();
            let mut edits = store.appearance_history().unwrap();
            assert_eq!(edits.len(), 1);
            assert!(edits[0].unix_seconds > 0);
            edits[0].unix_seconds = 0;
            (appearance::get(&fx.paths).unwrap(), saved.active(&store), edits)
        };
        assert_eq!(snapshot(&fx_ui), snapshot(&fx_cli));
        for rel in [
            "foot/theme.ini",
            "gtk-3.0/colors.css",
            "gtk-4.0/colors.css",
            "crowbaros/ghostty.conf",
        ] {
            let ui_bytes = fs::read(fx_ui.paths.xdg_config_dir().join(rel)).unwrap();
            let cli_bytes = fs::read(fx_cli.paths.xdg_config_dir().join(rel)).unwrap();
            assert_eq!(ui_bytes, cli_bytes, "mismatch on {rel}");
        }
    }

    #[test]
    fn finish_save_with_theme_sync_warning_commits_saved_state_and_avoids_conflict() {
        let fx = TempAppearance::new("theme-sync-warn");
        fs::create_dir_all(fx.paths.xdg_config_dir().join("gtk-4.0/colors.css")).unwrap();

        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::Light));
        let save = state.begin_save().unwrap();
        let draft = save.draft.clone();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);
        assert_eq!(state.saved(), Some(&draft));
        assert!(!state.has_unsaved_edits());
        assert!(state.error.is_some());

        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert!(
            state.error.is_some(),
            "watcher self-echo must not clear post-commit warning banner"
        );

        assert!(state.select_theme(Theme::WarmPaper));
        let next = state.begin_save().unwrap();
        let draft2 = next.draft.clone();
        assert_eq!(state.finish_save(next.run()), SaveOutcome::Saved);
        assert_eq!(state.saved(), Some(&draft2));
        assert!(!state.has_unsaved_edits());
    }

    #[test]
    fn wallpaper_paths_resolve_in_checkout() {
        for wallpaper in Wallpaper::ALL {
            let path = wallpaper_path(wallpaper).unwrap_or_else(|| panic!("expected preview asset for {wallpaper:?}"));
            assert!(path.is_file(), "resolved path must exist: {}", path.display());
            assert_eq!(path.file_name().unwrap(), wallpaper.asset_name());
        }
    }
}
