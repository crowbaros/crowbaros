// SPDX-License-Identifier: MIT
//! Appearance page for theme, wallpaper, personalization and access preferences.

mod accents;
mod applications;
mod catalog;
mod desktop;
mod editor;
mod gallery;
mod history;
mod icons;
mod inspector;
pub(crate) use inspector::Section;
mod pictures;
mod profiles;
mod styles;
mod switches;
mod typography;
mod wallpaper;

use crate::Settings;
use crate::pages::common::{tab_focus, toggled};
use crate::pages::{FooterMode, SettingsPage};
use crate::theme::{self, Palette};
use crowbar_actions::appearance::{
    self, AppearanceEdits, AppearanceError, AppearancePaths, AppearancePreferences as Preferences, AppearanceRevision,
    NoAnimations, Theme, Wallpaper,
};
use crowbar_actions::{ActionError, fulcrum::FulcrumBridge};
use std::sync::Arc;

use crowbar_theme::{
    ActiveTheme, Theme as Design,
    accessibility::ContrastMode,
    applications::{AppChoice, AppDesign, Application},
    cursor::{Cursor, CursorEdits},
    icons::{IconEdits, Icons},
    personalization::{Accent, Accents, Resolved},
    store::{self, DesignKey, Personalization, PersonalizationDraft},
    typography::{FontEdits, TextSize, Typography},
};
use crowbar_ui::{ButtonVariant, action_button, compact::focus_ring};
use gpui::{Context, Div, FocusHandle, Role, Stateful, Window, div, prelude::*, px, rgb};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppearanceToggle {
    Studio,
    ReducedMotion,
    HighContrast,
}

impl AppearanceToggle {
    fn value(self, preferences: &Preferences) -> bool {
        match self {
            Self::Studio => preferences.studio,
            Self::ReducedMotion => preferences.reduced_motion,
            Self::HighContrast => preferences.high_contrast,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadState {
    Ready,
    Loading,
    ChangedDuringLoad,
}

fn status(p: Palette, id: impl Into<gpui::ElementId>, text: impl Into<String>, color: u32) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .text_size(p.interface.px(12.))
        .text_color(rgb(color))
        .min_w_0()
        .child(text)
}

pub(crate) fn short_window(window: &Window) -> bool {
    window.viewport_size().height < px(704.)
}

fn narrow_window(window: &Window, text: TextSize) -> bool {
    content_width(window, text) < 712.
}

pub(crate) fn content_width(window: &Window, text: TextSize) -> f32 {
    let viewport = window.viewport_size();
    let limit = (756. + (f32::from(viewport.height) - 720.) * 1.35).clamp(756., 1056.);
    let layout = crate::layout::Layout::fit(window);
    (f32::from(viewport.width) - layout.sidebar(text) - 2. * layout.inset(window)).clamp(1., limit)
}

fn compact_content_height(state: &AppearanceState, window: &Window) -> f32 {
    use crate::layout::Layout;
    let footer = if state.needs_footer() || state.error.is_some() {
        Layout::ACTIONS
    } else {
        0.
    };
    Layout::height(window) - Layout::PAGE_BAR - footer
}

struct HeaderLayout {
    narrow: bool,
    short: bool,
    stack: bool,
    width: f32,
    wallpaper_width: f32,
}

impl HeaderLayout {
    fn new(window: &Window, text: TextSize) -> Self {
        let available = content_width(window, text);
        let narrow = narrow_window(window, text);
        let short = narrow && short_window(window) && available >= 568.;
        let stack = narrow && !short;
        let width = if available < 456. {
            ((available - 8.) * 0.4).clamp(1., 140.)
        } else if short {
            212.
        } else {
            (available * 0.44).clamp(160., 464.)
        };
        let wallpaper_width = if stack { available } else { available - width - 16. };
        Self {
            narrow,
            short,
            stack,
            width,
            wallpaper_width,
        }
    }
}

/// Pure, GPUI-independent state machine for Appearance preferences and live theme previewing.
pub(crate) struct AppearanceState {
    pub(crate) paths: AppearancePaths,
    revision: Option<AppearanceRevision>,
    external: Option<AppearanceRevision>,
    refresh_warning: Option<(String, String)>,
    pub(crate) draft: Preferences,
    selection: AppearanceEdits,
    accent_preview: Option<(DesignKey, Accent)>,
    live_theme: theme::LiveTheme,
    catalog: Vec<crowbar_theme::Theme>,
    shadowed: Vec<Design>,
    results: Option<Vec<usize>>,
    catalog_draft: Option<catalog::Draft>,
    trial: Option<appearance::TrialWatch>,
    desktop_preview: bool,
    preview_paused: bool,
    preview_epoch: u64,
    pub(crate) previewing: bool,
    pub(crate) load_error: bool,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    read: ReadState,
    verify_store: bool,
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
    fn run(self) -> Result<SavedAppearance, AppearanceError> {
        let saved = if let Some(choice) = self.catalog_draft {
            let edit = appearance::CatalogEdit {
                photo: self.selection.photo.as_ref(),
                theme: &choice.theme,
                personalization: self.selection.personalization.as_ref(),
                expected_revision: None,
                background: choice.background.as_deref(),
                digest: choice.digest,
                studio: self.selection.studio.then_some(self.draft.studio),
                reduced_motion: self.selection.reduced_motion.then_some(self.draft.reduced_motion),
                high_contrast: self.selection.high_contrast.then_some(self.draft.high_contrast),
                text_size: self.selection.text_size.then_some(self.draft.text_size),
            };
            appearance::save_catalog_checked(&self.paths, &self.expected, edit, &NoAnimations)
        } else {
            appearance::save_checked(&self.paths, &self.draft, &self.expected, self.selection, &NoAnimations)
        }?;
        Ok(saved.into())
    }
}

impl From<appearance::SaveResult> for SavedAppearance {
    fn from(saved: appearance::SaveResult) -> Self {
        Self {
            live_theme: theme::LiveTheme::from_active(saved.active_theme),
            revision: saved.revision,
            theme_sync_warning: saved.theme_sync_warning,
            restart_notice: saved.applications.and_then(appearance::AppReport::restart_notice),
        }
    }
}

struct Hint(gpui::SharedString, Palette);

impl gpui::Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded(px(7.))
            .bg(gpui::rgb(self.1.surface_elevated))
            .text_color(gpui::rgb(self.1.text))
            .text_size(self.1.interface.px(13.))
            .max_w(self.1.grow(276.))
            .shadow_md()
            .child(self.0.clone())
    }
}

struct Tools<'a, 'b> {
    palette: Palette,
    window: &'a Window,
    cx: &'a Context<'b, Settings>,
}

impl Tools<'_, '_> {
    fn width(&self) -> f32 {
        content_width(self.window, self.palette.text_size())
    }

    fn link(
        &self,
        id: &'static str,
        focus: &FocusHandle,
        title: impl Into<crowbar_ui::ButtonLabel>,
        enabled: bool,
        activate: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let view = self.cx.weak_entity();
        let button = action_button(
            id,
            focus,
            title,
            self.palette,
            self.window,
            ButtonVariant::Ghost,
            enabled,
            move |window, cx| {
                let _ = view.update(cx, |this, cx| activate(this, window, cx));
            },
        );
        let focused = focus.is_focused(self.window);
        let button = crate::layout::quiet(self.palette, button)
            .border_t_0()
            .border_b_0()
            .when(self.width() < 400., |b| crate::layout::small(self.palette, b))
            .when(focused, |b| focus_ring(b, self.palette));
        crate::scroll::target(button, focused)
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
            accent_preview: None,
            live_theme,
            catalog: Vec::new(),
            shadowed: Vec::new(),
            results: None,
            catalog_draft: None,
            trial: None,
            desktop_preview: false,
            preview_paused: false,
            preview_epoch: 0,
            previewing: false,
            load_error: false,
            error: None,
            busy: false,
            read,
            verify_store: false,
            status: String::new(),
        }
    }

    pub(crate) fn load(paths: AppearancePaths) -> Self {
        let (revision, active) = match appearance::load_for_edit(&paths) {
            Ok((revision, active)) => (Ok(revision), active),
            Err(error) => (Err(error), appearance::load_active_theme(&paths)),
        };
        let live_theme = theme::LiveTheme::from_active(active);
        let mut state = Self::new(paths, live_theme, ReadState::Ready);
        let appearance::ThemeCatalog { themes, shadowed } = appearance::theme_catalog(&state.paths);
        state.catalog = catalog::ordered(themes);
        state.shadowed = shadowed;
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
        self.trial = None;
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

    #[cfg(test)]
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

    fn log_preview(&self) {
        let preview = self.displayed();
        log::info!(
            "STUDIO event=preview theme={:?} studio={} reduced_motion={} wallpaper={:?}",
            preview.theme,
            preview.studio,
            preview.reduced_motion,
            preview.wallpaper
        );
    }

    fn chosen_design(&self) -> Option<&Design> {
        if let Some(choice) = &self.catalog_draft {
            return Some(&choice.theme);
        }
        if self.targets_theme() {
            return self
                .catalog
                .iter()
                .find(|entry| catalog::preset(entry) == Some(self.draft.theme));
        }
        let latest = self.latest_revision()?;
        self.catalog.iter().find(|entry| latest.choice().matches_theme(entry))
    }

    fn choose_app(&mut self, app: Application, choice: AppChoice) {
        let selected = match self.app_design(&choice) {
            AppDesign::Selected(theme) => Some(theme.clone()),
            _ => None,
        };
        self.edit_component(|draft, _, _| draft.select_app(app, choice, selected.as_ref()));
    }

    fn update_edited_tones(&mut self) {
        let Some(mut draft) = self.selection.personalization.take() else {
            return;
        };
        for app in Application::ALL {
            let choice = draft.values.app(app);
            if !matches!(choice, AppChoice::AlwaysDark | AppChoice::AlwaysLight)
                || !draft.edited_apps().any(|edited| edited == app)
            {
                continue;
            }
            let palette = match self.app_design(choice) {
                AppDesign::Selected(theme) => Some(theme),
                _ => None,
            };
            draft.select_app(app, choice.clone(), palette);
        }
        self.selection.personalization = draft.changed().then_some(draft);
    }

    fn app_catalog(&self) -> impl Iterator<Item = &Design> + Clone {
        self.catalog
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let extra_preset =
                    index < Theme::ALL.len() && self.catalog.iter().skip(Theme::ALL.len()).any(|t| t.id == entry.id);
                (!extra_preset).then_some(entry)
            })
            .chain(&self.shadowed)
    }

    fn app_design(&self, choice: &AppChoice) -> AppDesign<'_> {
        self.latest_revision().map_or(AppDesign::Unavailable, |revision| {
            revision
                .choice()
                .app_design(choice, self.chosen_design(), self.app_catalog())
        })
    }

    fn personalization(&self) -> Option<&Personalization> {
        self.selection
            .personalization
            .as_ref()
            .map(|draft| &draft.values)
            .or_else(|| self.latest_revision().map(|saved| saved.choice().personalization()))
    }

    pub(crate) fn personalization_conflicts(&self) -> Vec<String> {
        if self.load_error {
            return Vec::new();
        }
        self.external
            .as_ref()
            .zip(self.selection.personalization.as_ref())
            .map_or_default(|(latest, draft)| draft.conflicts(latest.choice(), self.chosen_design()))
    }

    fn visuals(&self) -> crowbar_theme::style::StyleSettings {
        self.personalization().map_or_default(|prefs| prefs.visuals)
    }

    fn design_key(&self, theme: Option<&Design>) -> Option<DesignKey> {
        Some(DesignKey::selected(self.latest_revision()?.choice(), theme))
    }

    fn chosen_key(&self) -> Option<DesignKey> {
        self.design_key(self.chosen_design())
    }

    fn cursor(&self) -> Cursor {
        self.personalization()
            .zip(self.chosen_key())
            .map_or_default(|(prefs, key)| prefs.cursor(key))
    }

    fn edit_cursor(&mut self, edit: CursorEdits) {
        self.edit_component(|draft, saved, design| draft.apply_cursor(saved, design, edit));
    }

    fn icons(&self) -> Icons {
        self.personalization()
            .zip(self.chosen_key())
            .map_or_default(|(prefs, key)| prefs.icons(key))
    }

    fn edit_icons(&mut self, edit: IconEdits) {
        self.edit_component(|draft, saved, design| draft.apply_icons(saved, design, edit));
    }

    fn text_size(&self) -> TextSize {
        if self.selection.text_size {
            self.draft.text_size
        } else {
            self.latest().text_size
        }
    }

    fn content_width(&self, window: &Window) -> f32 {
        content_width(window, self.text_size())
    }

    fn typography(&self) -> Typography {
        self.personalization()
            .zip(self.chosen_key())
            .map_or_default(|(prefs, key)| prefs.typography(key))
    }

    fn edit_fonts(&mut self, edit: FontEdits) {
        self.edit_component(|draft, saved, design| draft.apply_fonts(saved, design, edit));
    }

    fn accents(&self, theme: Option<&Design>) -> Accents {
        self.personalization()
            .zip(self.design_key(theme))
            .map_or_default(|(prefs, key)| prefs.accents(key))
    }

    fn working_accents(&self, theme: Option<&Design>) -> Accents {
        let mut accents = self.accents(theme);
        if let Some((key, value)) = &self.accent_preview
            && Some(key) == self.design_key(theme).as_ref()
        {
            accents.adjustment = Some(*value);
        }
        accents
    }

    fn display_colors(&self, theme: Option<&Design>) -> Option<crowbar_theme::accessibility::DisplayColors> {
        self.resolve_colors(theme, self.accents(theme))
    }

    fn working_colors(&self) -> Option<crowbar_theme::accessibility::DisplayColors> {
        let theme = self.chosen_design();
        self.resolve_colors(theme, self.working_accents(theme))
    }

    fn resolve_colors(
        &self,
        theme: Option<&Design>,
        accents: Accents,
    ) -> Option<crowbar_theme::accessibility::DisplayColors> {
        let (appearance, colors) = match theme {
            Some(theme) => (theme.appearance, &theme.colors),
            None => (self.live_theme.appearance, self.latest_revision()?.choice().colors()),
        };
        Some(self.displayed().display_colors(appearance, colors, accents.into()))
    }

    fn accent(&self) -> Option<Resolved<Accent>> {
        Some(self.working_colors()?.accent)
    }

    fn change_personalization(&mut self, edit: impl FnOnce(&mut Personalization)) {
        self.edit_component(|draft, _, _| edit(&mut draft.values));
    }

    fn edit_component(
        &mut self,
        edit: impl FnOnce(&mut PersonalizationDraft, &store::SavedAppearance, Option<&Design>),
    ) {
        let Some(latest) = self.external.as_ref().or(self.revision.as_ref()) else {
            return;
        };
        let settings = latest.choice().personalization();
        let mut draft = self
            .selection
            .personalization
            .take()
            .unwrap_or_else(|| settings.draft());
        edit(&mut draft, latest.choice(), self.chosen_design());
        draft.follow(settings);
        self.selection.personalization = draft.changed().then_some(draft);
    }

    fn set_theme_accent(&mut self, value: Option<Accent>) {
        if let Some(key) = self.chosen_key() {
            self.change_personalization(|prefs| prefs.set_accent(key, value));
        }
    }

    fn swatch_palette(&self, theme: &Design) -> Palette {
        let colors = self.displayed().display_colors(
            theme.appearance,
            &theme.colors,
            self.working_accents(Some(theme)).into(),
        );
        Palette::from_display(&colors)
    }

    fn latest_revision(&self) -> Option<&AppearanceRevision> {
        self.external.as_ref().or(self.revision.as_ref())
    }

    pub(crate) fn active_palette(&self) -> Palette {
        if self.previewing
            || self.targets_theme()
            || self.selection.personalization.is_some()
            || self.accent_preview.is_some()
        {
            if let Some(display) = self.working_colors() {
                return Palette::from_display(&display);
            }
            return theme::palette_for_preferences(&self.displayed());
        }
        self.live_theme.palette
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
            high_contrast: if self.selection.high_contrast {
                self.draft.high_contrast
            } else {
                latest.high_contrast
            },
            text_size: self.text_size(),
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
        if self.catalog_draft.take().is_some() || self.draft.theme != theme {
            self.selection.wallpaper = false;
            self.draft.wallpaper = self.baseline().wallpaper;
        }
        self.draft.theme = theme;
        self.selection.theme = !self.showing_builtin(theme)
            || self
                .revision
                .as_ref()
                .is_some_and(|base| !base.uses_builtin_theme() || base.preferences().theme != theme);
        self.update_edited_tones();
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

    pub(crate) fn toggle(&mut self, switch: AppearanceToggle) -> bool {
        if self.in_flight() {
            return false;
        }
        let value = !switch.value(&self.displayed());
        let changed = value != switch.value(self.latest());
        let draft = if changed { value } else { switch.value(self.baseline()) };
        match switch {
            AppearanceToggle::Studio => (self.selection.studio, self.draft.studio) = (changed, draft),
            AppearanceToggle::ReducedMotion => {
                (self.selection.reduced_motion, self.draft.reduced_motion) = (changed, draft);
            }
            AppearanceToggle::HighContrast => {
                (self.selection.high_contrast, self.draft.high_contrast) = (changed, draft);
            }
        }
        self.mark_changed();
        true
    }

    fn set_text_size(&mut self, size: TextSize) {
        let changed = size != self.latest().text_size;
        let draft = if changed { size } else { self.baseline().text_size };
        (self.selection.text_size, self.draft.text_size) = (changed, draft);
    }

    fn pause_preview(&mut self) {
        if (self.desktop_preview || self.trial.is_some())
            && self.has_unsaved_edits()
            && !self.in_flight()
            && !self.load_error
            && self.status.is_empty()
        {
            self.status = PREVIEW_ENDED.into();
        }
        self.trial = None;
        self.desktop_preview = false;
        self.preview_paused = true;
        self.preview_epoch = self.preview_epoch.wrapping_add(1);
    }

    fn mark_changed(&mut self) {
        self.trial = None;
        self.preview_paused = false;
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
            selection: self.selection.clone(),
            catalog_draft: self.catalog_draft.clone(),
        })
    }

    fn wallpaper_status(&self) -> Option<crowbar_theme::wallpaper::Status> {
        if self.load_error {
            return None;
        }
        let mut status = self.latest_revision()?.choice().wallpaper_status();
        if let Some(edit) = self.pending_photo() {
            status.origin = match edit {
                appearance::PhotoEdit::Pin(_) => Some(appearance::WallpaperOrigin::Personal),
                appearance::PhotoEdit::FollowBuiltin(_) | appearance::PhotoEdit::FollowSelection => None,
                appearance::PhotoEdit::FollowTheme { .. } => Some(appearance::WallpaperOrigin::Bundled),
            };
        } else if self.selection.photo.is_some() {
            status.origin = self
                .catalog_draft
                .as_ref()
                .and_then(|draft| draft.background.as_ref())
                .map(|_| appearance::WallpaperOrigin::Bundled);
        }
        Some(status)
    }

    fn pending_photo(&self) -> Option<&appearance::PhotoEdit> {
        self.selection
            .photo
            .as_ref()
            .filter(|edit| edit.pinned() || (!self.selection.wallpaper && !self.selection.theme))
    }

    fn can_change_picture(&self) -> bool {
        !self.in_flight() && self.wallpaper_status().is_some()
    }

    fn finish_save(&mut self, result: Result<SavedAppearance, AppearanceError>) -> SaveOutcome {
        self.busy = false;
        match result {
            Ok(saved) => {
                let refresh = self.load_error
                    || (self.verify_store && saved.theme_sync_warning.is_some())
                    || self.external.as_ref().is_some_and(|rev| rev != &saved.revision);
                self.live_theme = saved.live_theme;
                self.adopt(saved.revision);
                self.selection = AppearanceEdits::default();
                self.previewing = false;
                self.error = saved.theme_sync_warning;
                if let Some(warning) = &self.error {
                    log::warn!("STUDIO event=theme-sync-failed {warning}");
                }
                self.status = saved.restart_notice.map_or_else(
                    || "Saved.".into(),
                    |_| format!("{} {SAVED_REOPEN}", self.live_theme.name),
                );
                if refresh {
                    self.refresh_warning = self.error.clone().map(|warning| (warning, self.status.clone()));
                    SaveOutcome::Refresh
                } else {
                    SaveOutcome::Saved
                }
            }
            Err(error) => {
                let message = error.to_string();
                if let AppearanceError::Conflict { latest, .. } = error {
                    if self.load_error
                        || self
                            .external
                            .as_ref()
                            .is_some_and(|seen| seen.choice() != latest.choice())
                    {
                        self.verify_store = true;
                    } else {
                        let active = latest.choice().active_without_path();
                        self.apply_external_snapshot(Ok(*latest), active);
                    }
                }
                if self.previewing && !self.has_unsaved_edits() {
                    self.mark_changed();
                    return SaveOutcome::Failed;
                }
                if !self.load_error {
                    self.error = Some(message);
                    self.status = "Changes not saved.".into();
                }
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
        self.trial = None;
        self.previewing = false;
        self.status.clear();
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
        if retry || (loaded.load_error && std::mem::take(&mut self.verify_store)) {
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
        active: ActiveTheme,
    ) {
        if self.read != ReadState::Ready {
            self.read = ReadState::ChangedDuringLoad;
            return;
        }
        if let Ok(latest) = &revision {
            let next = latest.choice();
            let out_of_order = self
                .latest_revision()
                .is_some_and(|seen| next.revision() <= seen.choice().revision() && next != seen.choice());
            if self.verify_store || out_of_order || (next.revision() == 0 && self.busy) {
                self.verify_store = true;
                return;
            }
        }
        self.reconcile(revision.map(|latest| (latest, active)));
    }

    fn begin_store_check(&mut self) -> Option<AppearancePaths> {
        if !self.verify_store {
            return None;
        }
        let paths = self.begin_reload()?;
        self.verify_store = false;
        Some(paths)
    }

    fn finish_store_check(&mut self, result: Result<(AppearanceRevision, ActiveTheme), ActionError>) {
        let changed = self.read == ReadState::ChangedDuringLoad;
        self.read = ReadState::Ready;
        if changed {
            self.verify_store = true;
            return;
        }
        self.reconcile(result);
    }

    fn reconcile(&mut self, result: Result<(AppearanceRevision, ActiveTheme), ActionError>) {
        let keep_draft = self.previewing || self.has_unsaved_edits() || self.busy;
        let (latest, active) = match result {
            Ok(snapshot) => snapshot,
            Err(error) => {
                log::warn!("STUDIO event=appearance-watch-invalid-preferences {}", error.message);
                self.load_error = true;
                self.error = Some(error.message);
                self.status.clear();
                return;
            }
        };
        self.live_theme = theme::LiveTheme::from_active(active);
        if self.load_error
            || (!keep_draft
                && self.error.is_some()
                && self.revision.as_ref().is_none_or(|previous| {
                    previous.choice().active_without_path() != latest.choice().active_without_path()
                }))
        {
            self.error = None;
        }
        self.load_error = false;
        if keep_draft {
            let before = self.chosen_design().cloned();
            let replaced = self
                .latest_revision()
                .is_some_and(|prior| prior.choice() != latest.choice());
            let saved_changed = self
                .latest_revision()
                .is_some_and(|prior| !prior.choice().same_design(latest.choice()));
            let resolved = self.selection.personalization.take_if(|draft| {
                draft.follow(latest.choice().personalization());
                !draft.changed()
            });
            self.external = Some(latest);
            if before.as_ref() != self.chosen_design() || (before.is_none() && saved_changed) {
                self.update_edited_tones();
            }
            if (resolved.is_some() || !self.has_unsaved_edits()) && !self.busy {
                self.mark_changed();
            }
            if replaced && self.has_unsaved_edits() {
                self.pause_preview();
            }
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

    pub(crate) fn preview_scope(&self) -> Option<PreviewScope> {
        if self.accent_preview.is_some() {
            return Some(PreviewScope::Settings);
        }
        self.has_unsaved_edits()
            .then_some(if self.trial.is_some() || self.desktop_preview {
                PreviewScope::Desktop
            } else {
                PreviewScope::Settings
            })
    }

    fn needs_footer(&self) -> bool {
        self.read != ReadState::Ready || self.has_unsaved_edits() || self.busy || !self.status.is_empty()
    }

    pub(crate) fn compact_notice(&self) -> Option<&str> {
        if self.read != ReadState::Ready || self.load_error {
            return None;
        }
        match self.status.as_str() {
            "" if self.has_unsaved_edits() && self.active_palette().contrast == ContrastMode::Adjusted => {
                Some("Safer colors")
            }
            "" => None,
            HISTORY_BLOCKED => Some("Save or undo first"),
            PREVIEW_ENDED => Some("Preview ended"),
            status if status.ends_with(SAVED_REOPEN) => Some("Saved. Reopen affected apps."),
            status if self.has_unsaved_edits() => Some(status),
            _ => None,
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

const SAVED_REOPEN: &str = "saved. Reopen affected apps to see the new colors.";
const HISTORY_BLOCKED: &str = "Save or undo your draft before opening history.";
const PREVIEW_ENDED: &str = "Desktop preview ended. Your changes are still in Settings.";

#[derive(Clone, Copy)]
pub(crate) enum PreviewScope {
    Desktop,
    Settings,
}

impl PreviewScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop preview",
            Self::Settings => "Settings preview",
        }
    }

    pub(crate) fn short(self) -> &'static str {
        match self {
            Self::Desktop => "Live",
            Self::Settings => "Local",
        }
    }
}

pub(crate) struct AppearancePage {
    pub(crate) state: AppearanceState,
    live: appearance::LivePreview,
    gallery: gallery::Gallery,
    history: Option<history::Browser>,
    profiles: Option<profiles::Browser>,
    profile_focus: FocusHandle,
    inspector: inspector::Inspector,
    settings_bridge: Arc<dyn FulcrumBridge>,
    pictures: pictures::Pictures,
    wallpaper: wallpaper::Controls,
    pub(crate) scroll: gpui::ScrollHandle,
    switches: switches::Controls,
    pending_trial_invitation: Option<String>,
}

impl AppearancePage {
    pub(crate) fn new(
        paths: AppearancePaths,
        start_app: crate::pages::AppStarter,
        settings_bridge: Arc<dyn FulcrumBridge>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let state = AppearanceState::new(paths, theme::LiveTheme::initial(), ReadState::Loading);
        let (tx, rx) = async_channel::bounded(1);
        let live = appearance::LivePreview::new(move || {
            let _ = tx.try_send(());
        });
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        let page = &mut this.pages.appearance;
                        let visible = page.live.showing();
                        if page.state.desktop_preview && !visible {
                            page.state.pause_preview();
                        } else {
                            page.state.desktop_preview = visible && !page.state.preview_paused;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            live,
            gallery: gallery::Gallery::new(&state.paths, window, cx),
            state,
            history: None,
            profiles: None,
            profile_focus: tab_focus(cx),
            inspector: inspector::Inspector::new(start_app, window, cx),
            settings_bridge,
            pictures: pictures::Pictures::default(),
            wallpaper: wallpaper::Controls::new(cx),
            scroll: gpui::ScrollHandle::new(),
            switches: switches::Controls::new(cx),
            pending_trial_invitation: None,
        }
    }

    fn pause_preview(&mut self) {
        self.live.cancel();
        self.state.pause_preview();
    }

    pub(crate) fn browsing_history(&self) -> bool {
        self.history.is_some()
    }

    pub(crate) fn browsing_library(&self) -> bool {
        self.browsing_history() || self.browsing_profiles()
    }

    pub(crate) fn leave_library(&mut self, cx: &mut Context<Settings>) {
        if self.browsing_library() {
            self.on_leave(cx);
            self.scroll.set_offset(Default::default());
        }
    }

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
            self.profiles = Some(profiles::Browser::open(self.state.paths.clone(), window, cx));
        }
        cx.notify();
    }

    pub(crate) fn undo_profile(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.profile_command(profiles::Command::Undo, window, cx);
    }

    fn profile_command(&mut self, command: profiles::Command, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.in_flight() || self.close_choices(window, cx) {
            return;
        }
        let Some(edit) = self.profiles.as_ref().and_then(|browser| browser.request(command, cx)) else {
            return;
        };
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

    pub(crate) fn toggle_history(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.in_flight() || self.browsing_profiles() {
            return;
        }
        if self.history.is_some() {
            self.history_command(history::Command::Back, window, cx);
        } else if self.state.has_unsaved_edits() || self.state.trial.is_some() {
            self.state.status = HISTORY_BLOCKED.into();
            cx.notify();
        } else {
            self.inspector.choices.hide();
            self.scroll.scroll_to_item(0);
            self.history = Some(history::Browser::open(self.state.paths.clone(), window, cx));
        }
    }

    fn history_command(&mut self, command: history::Command, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.in_flight() {
            return;
        }
        let Some(history) = &mut self.history else { return };
        if matches!(command, history::Command::Back) {
            self.leave_library(cx);
            window.focus(self.inspector.history_handle(), cx);
            cx.notify();
            return;
        }
        let request = history.dispatch(command, self.state.paths.clone(), window, cx);
        if history.confirming() {
            self.scroll.scroll_to_bottom();
        } else {
            self.scroll.scroll_to_item(0);
        }
        if let Some(request) = request {
            self.write_history(request, cx);
        }
    }

    fn adopt_after_write(&mut self, mut loaded: AppearanceState) {
        loaded.verify_store = self.state.verify_store;
        let newer = self.state.external.as_ref().is_some_and(|seen| {
            loaded
                .latest_revision()
                .is_some_and(|latest| seen.choice().revision() > latest.choice().revision())
        });
        if newer {
            self.state.busy = false;
            if let Some(current) = self.state.external.take() {
                self.state.adopt(current);
            }
        } else {
            self.state = loaded;
        }
        self.gallery.reset();
        self.pictures.invalidate();
    }

    fn write_history(&mut self, request: history::Reviewed, cx: &mut Context<Settings>) {
        self.state.busy = true;
        let paths = self.state.paths.clone();
        let task = cx.background_executor().spawn(async move {
            let result = request.run(&paths);
            (result, AppearanceState::load(paths))
        });
        cx.spawn(async move |this, cx| {
            let (result, loaded) = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.adopt_after_write(loaded);
                let saved = result.is_ok().then_some(request);
                page.state.status = result.unwrap_or_else(|error| error.message);
                if let Some(history) = &mut page.history {
                    history.finished(saved, page.state.paths.clone(), page.state.status.clone(), cx);
                }
                page.check_store(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn change_picture(&mut self, follow: bool, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.can_change_picture() || (follow && !self.state.photo_lock()) {
            return;
        }
        let Some(shown) = self
            .state
            .latest_revision()
            .map(|revision| revision.choice().wallpaper_status())
        else {
            return;
        };
        if follow && !shown.pinned() {
            self.state.stage_picture(None);
            self.wallpaper.focus(window, cx);
            cx.notify();
            return;
        }
        self.state.busy = true;
        self.state.status = if follow {
            "Loading theme wallpaper…"
        } else {
            "Choose a picture to use across themes."
        }
        .into();
        self.wallpaper.focus(window, cx);
        self.scroll.scroll_to_item(0);
        cx.notify();
        wallpaper::stage(&self.state, shown, follow, cx);
    }

    pub(crate) fn finish_open(
        &mut self,
        state: AppearanceState,
        preview_end: Option<async_channel::Receiver<()>>,
        cx: &mut Context<Settings>,
    ) {
        log::info!(
            "STUDIO event=opened theme={:?} studio={} reduced_motion={} wallpaper={:?}",
            state.draft.theme,
            state.draft.studio,
            state.draft.reduced_motion,
            state.draft.wallpaper
        );
        self.state = state;
        self.watch_preview_end(preview_end, cx);
        self.accept_pending_trial(cx);
    }

    fn accept_pending_trial(&mut self, cx: &mut Context<Settings>) {
        if let Some(invitation) = self.pending_trial_invitation.take()
            && !self.draft_blocks_preview()
        {
            self.accept_trial_invitation(invitation, cx);
        }
    }

    fn draft_blocks_preview(&mut self) -> bool {
        if !self.state.has_unsaved_edits() {
            return false;
        }
        self.state
            .error
            .get_or_insert_with(|| "Save or undo your edits before opening a preview.".into());
        true
    }

    fn watch_preview_end(&self, preview_end: Option<async_channel::Receiver<()>>, cx: &mut Context<Settings>) {
        if let Some(end) = preview_end {
            cx.spawn(async move |this, cx| {
                if end.recv().await.is_ok() {
                    let _ = this.update(cx, |this, cx| {
                        let state = &mut this.pages.appearance.state;
                        if state.trial.is_some() {
                            state.pause_preview();
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    pub(crate) fn accept_trial_invitation(&mut self, invitation: String, cx: &mut Context<Settings>) {
        if self.state.read != ReadState::Ready {
            self.pending_trial_invitation = Some(invitation);
            return;
        }
        let Some(revision) = self.revision_number().filter(|_| !self.state.load_error) else {
            self.state
                .error
                .get_or_insert_with(|| "Could not open that preview. Choose the theme again.".into());
            return;
        };
        let paths = self.state.paths.clone();
        let task = cx
            .background_executor()
            .spawn(async move { appearance::accept_trial(&paths, &invitation, revision) });
        cx.spawn(async move |this, cx| {
            let received = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.page == crate::pages::PageId::Appearance && this.pages.appearance.draft_blocks_preview() {
                    cx.notify();
                    return;
                }
                if this.page != crate::pages::PageId::Appearance
                    || this.pages.appearance.browsing_library()
                    || this.pages.any_save_busy()
                    || this.close_guard.confirming_close
                    || this.pages.has_unsaved_edits()
                    || this.pages.displays.has_pending_mode_confirm()
                {
                    return;
                }
                let preview_end = this.pages.appearance.state.apply_accepted_preview(received);
                this.pages.appearance.watch_preview_end(preview_end, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn initial_focus(&self) -> &FocusHandle {
        self.gallery.initial_focus()
    }

    pub(crate) fn active_palette(&self) -> Palette {
        self.state.active_palette()
    }

    pub(crate) fn palettes(&self, book: &crowbar_ui::FontBook) -> (Palette, Palette) {
        let state = &self.state;
        let studio = state.displayed().studio;
        let preview = self
            .active_palette()
            .with_fonts(book.resolve(state.typography()))
            .with_text_size(state.text_size())
            .with_icons(state.icons().resolve(studio));
        if state.trial.is_some() || state.desktop_preview || !state.has_unsaved_edits() {
            return (preview, preview);
        }
        let saved = state.live_theme.palette;
        let high = ContrastMode::High;
        let frame = if preview.contrast == high || studio && saved.contrast != high {
            preview
        } else {
            saved
        };
        let saved = state.latest_revision().map(AppearanceRevision::choice);
        let fonts = saved.map_or_default(store::SavedAppearance::typography);
        let icons = saved.map_or_default(store::SavedAppearance::icons);
        (
            frame
                .with_fonts(book.resolve(fonts))
                .with_text_size(state.text_size())
                .with_icons(icons.resolve(studio)),
            preview,
        )
    }

    pub(crate) fn status_line(status: String, p: Palette) -> Div {
        div().flex_shrink_0().flex().items_center().gap_3().child(
            div()
                .id("appearance-status")
                .role(Role::Status)
                .aria_label(status.clone())
                .flex_1()
                .min_w_0()
                .text_size(p.interface.px(14.))
                .text_color(rgb(p.text))
                .child(status),
        )
    }

    pub(crate) fn observe(
        &mut self,
        snapshot: crowbar_actions::watch::AppearanceSnapshot,
        appearance::ThemeCatalog { themes, shadowed }: appearance::ThemeCatalog,
        cx: &mut Context<Settings>,
    ) {
        let previous = self.revision_number();
        self.state.catalog = catalog::ordered(themes);
        self.state.shadowed = shadowed;
        self.state.results = None;
        self.pictures.invalidate();
        if self.state.read == ReadState::Ready
            && (self.state.load_error || snapshot.revision.as_ref().ok() != self.state.latest_revision())
        {
            self.state.verify_store = true;
        }
        self.state
            .apply_external_snapshot(snapshot.revision, snapshot.active_theme);
        self.check_store(cx);
        self.notify_browsers(previous);
    }

    fn check_store(&mut self, cx: &mut Context<Settings>) {
        let Some(paths) = self.state.begin_store_check() else {
            return;
        };
        let task = cx
            .background_executor()
            .spawn(async move { appearance::load_for_edit(&paths) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                let previous = page.revision_number();
                page.state.finish_store_check(result);
                page.pictures.invalidate();
                page.check_store(cx);
                page.notify_browsers(previous);
                cx.notify();
            });
        })
        .detach();
    }

    fn revision_number(&self) -> Option<u64> {
        self.state.latest_revision().map(|entry| entry.choice().revision())
    }

    fn notify_browsers(&mut self, previous: Option<u64>) {
        let changed = self.state.load_error || self.revision_number() != previous;
        if changed && let Some(browser) = &mut self.profiles {
            browser.observe();
        }
        if let Some(history) = &mut self.history {
            if changed {
                self.state.status.clear();
            }
            history.observe(changed);
        }
    }

    pub(crate) fn question_fallback(&self, window: &Window) -> Option<&FocusHandle> {
        self.history.as_ref()?.question_fallback(window)
    }

    pub(crate) fn ready_comparison(&self) -> Option<&FocusHandle> {
        self.history.as_ref()?.ready_comparison()
    }

    pub(crate) fn history_back(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Option<Stateful<Div>> {
        let history = self.history.as_ref().filter(|h| !h.confirming())?;
        let tools = Tools { palette: p, window, cx };
        Some(history.back_button(&tools, self.state.busy).h(p.grow(24.)).w(px(28.)))
    }

    pub(crate) fn history_footer(&self, p: Palette, window: &Window) -> Option<Div> {
        let history = self.history.as_ref()?;
        if self.state.busy {
            return None;
        }
        Some(
            div().flex_shrink_0().flex().items_center().gap_3().child(
                div().flex_1().min_w_0().flex().flex_wrap().gap_4().children(
                    history.shortcuts(window).into_iter().map(|(key, action)| {
                        crowbar_ui::compact::shortcut(key, action, p)
                            .id(key)
                            .role(gpui::Role::Group)
                            .aria_label(format!("{key} {action}"))
                    }),
                ),
            ),
        )
    }

    pub(crate) fn cancel_accent_drag(&mut self, cx: &mut Context<Settings>) {
        self.inspector.accents.cancel_drag(&mut self.state, cx);
    }

    pub(crate) fn needs_footer(&self) -> bool {
        !self.browsing_profiles() && (self.history.is_some() || self.state.needs_footer())
    }
}

impl SettingsPage for AppearancePage {
    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.pause_preview();
        self.inspector.accents.clear(&mut self.state);
        self.inspector.choices.hide();
        self.profiles = None;
        if let Some(history) = self.history.take() {
            history.close(cx);
        }
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.browsing_profiles() {
            if !self.close_choices(window, cx) {
                self.toggle_profiles(window, cx);
            }
            return true;
        }
        if let Some(history) = &self.history {
            self.history_command(history.escape(), window, cx);
            return true;
        }
        self.inspector.accents.cancel(&mut self.state, window, cx)
            || self.close_choices(window, cx)
            || self.inspector.styles.collapse(window, cx)
            || self.dismiss_details(window, cx)
            || self.dismiss_search(window, cx)
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.inspector.choices.close(window, cx)
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        if self.browsing_profiles() {
            self.inspector.choices.prepare(window);
            return;
        }
        if self.inspector.showing_details() && self.history.is_none() {
            self.inspector.accents.prepare(&mut self.state, p, window, cx);
        } else {
            self.inspector.accents.clear(&mut self.state);
        }
        let edit = self.state.live_edit();
        if edit.is_none() {
            self.state.desktop_preview = false;
        }
        self.live.update(&self.state.paths, edit);
        self.inspector.choices.prepare(window);
        self.inspector.typography.prepare(&self.state, window, cx);
        self.inspector.prepare_applications(&self.state, window, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if let Some(profiles) = &mut self.profiles {
            self.inspector.choices.hide();
            profiles.load(self.state.paths.clone(), cx);
            return true;
        }
        if let Some(history) = &mut self.history {
            return !self.state.in_flight() && history.reload(self.state.paths.clone(), cx);
        }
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
                page.gallery.reset();
                page.pictures.invalidate();
                if page.state.finish_reload(loaded) {
                    page.accept_pending_trial(cx);
                } else {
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
        if !self.can_primary() {
            return false;
        }
        let Some(save) = self.state.begin_save() else {
            return false;
        };
        cx.notify();
        self.inspector.clear_notice();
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
                    page.live.cancel();
                    page.state.desktop_preview = false;
                    this.close_guard.keep_editing();
                }
                if outcome == SaveOutcome::Refresh {
                    page.refresh(cx);
                }
                page.check_store(cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn undo(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.browsing_library() && self.state.undo() {
            self.inspector.accents.clear(&mut self.state);
            self.live.cancel();
            self.state.desktop_preview = false;
            if !self.state.load_error {
                self.state.status = format!("Back to {}.", self.state.saved_name());
            }
            self.inspector.clear_notice();
            log::info!("STUDIO event=undo");
            cx.notify();
            true
        } else {
            false
        }
    }

    fn footer_mode(&self) -> FooterMode {
        if self.history.as_ref().is_some_and(|history| !history.confirming()) {
            FooterMode::Refresh
        } else {
            FooterMode::SaveUndo
        }
    }

    fn primary_label(&self) -> &'static str {
        if self.state.busy { "Saving…" } else { "Save changes" }
    }

    fn can_primary(&self) -> bool {
        !self.browsing_library() && self.state.can_save() && self.inspector.accents.can_save()
    }

    fn can_refresh(&self) -> bool {
        !self.state.in_flight() && self.history.as_ref().is_none_or(history::Browser::can_refresh)
    }

    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn reload_label(&self) -> &'static str {
        "Reload saved"
    }

    fn footer_status(&self) -> String {
        let state = &self.state;
        if state.accent_preview.is_some() {
            return "Preview in Settings. Release to choose this accent or press Esc to cancel.".into();
        }
        if !state.status.is_empty() || state.in_flight() || state.load_error || !state.has_unsaved_edits() {
            return state.footer_status();
        }
        if state.trial.is_some() || state.desktop_preview {
            return format!("Previewing on your desktop. Undo returns to {}.", state.saved_name());
        }
        "Preview in Settings. Save to keep your changes.".into()
    }

    fn error(&self) -> Option<String> {
        if self.browsing_library() {
            return None;
        }
        self.state.error.clone()
    }

    fn clear_transient_status(&mut self) {
        self.inspector.clear_notice();
        self.state.status.clear();
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        if let Some(profiles) = &self.profiles {
            return profiles.render(self, Tools { palette: p, window, cx });
        }
        if let Some(history) = &self.history {
            return history.render(self.state.busy, p, window, cx);
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(short_window(window), gpui::Styled::gap_2)
            .child(self.inspector(p, window, cx).flex_shrink_0())
            .child(self.themes(p, window, cx).flex_shrink_0())
            .child(
                self.switches
                    .render(&self.state, self.inspector.expanded(), Tools { palette: p, window, cx }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree_tests::publish_accent;
    use crowbar_theme::store::{ShellAssetName, builtin_background_path};
    use std::path::PathBuf;
    fn wallpaper_path(wallpaper: Wallpaper) -> Option<PathBuf> {
        builtin_background_path(wallpaper.background_filename(), ShellAssetName::Shipped)
    }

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
            "Warm Paper saved. Reopen affected apps to see the new colors."
        );

        assert!(state.select_theme(Theme::Light));
        reload(&mut state);
        assert_eq!(state.draft.theme, Theme::WarmPaper);
        assert_eq!(state.footer_status(), "Reloaded saved preferences.");
    }

    #[test]
    fn a_saved_change_ends_the_desktop_preview_until_the_next_edit() {
        for reset in [false, true] {
            let fx = TempAppearance::new("preview-revision");
            appearance::apply_theme(&fx.paths, "nullkeel-dark", Some("nightwatch.png")).unwrap();
            let mut state = AppearanceState::load(fx.paths.clone());
            assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
            assert!(state.live_edit().is_some());
            state.desktop_preview = true;
            state.reconcile(appearance::load_for_edit(&fx.paths));
            assert!(state.live_edit().is_some());
            if reset {
                appearance::reset(&fx.paths).unwrap();
            } else {
                let expected = state.latest_revision().unwrap();
                appearance::set_personal_wallpaper(&fx.paths, expected, 1, 1, &[42; 4]).unwrap();
            }
            for _ in 0..2 {
                let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
                state.apply_external_snapshot(Ok(revision), active);
                assert!(state.live_edit().is_none());
                assert!(matches!(state.preview_scope(), Some(PreviewScope::Settings)));
                assert_eq!(state.status, PREVIEW_ENDED);
                assert_eq!(state.displayed().theme, Theme::Light);
            }
            assert!(state.toggle(AppearanceToggle::ReducedMotion));
            assert_eq!(state.live_edit().is_some(), !reset);
            assert!(state.undo());
            assert!(state.live_edit().is_none());
            assert_eq!(state.photo_lock(), !reset);
            assert!(state.select_theme(Theme::WarmPaper));
            assert!(state.live_edit().is_some());
        }
    }

    #[test]
    fn a_picture_can_start_a_preview_only_if_no_pause_followed_the_request() {
        let fx = TempAppearance::new("picture-preview");
        let path = fx.root.join("sky.png");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([14, 32, 68, 255]))
            .save(&path)
            .unwrap();
        let picture = appearance::PhotoEdit::Pin(appearance::PersonalPicture::read(&path).unwrap());
        for already_paused in [false, true] {
            for leave in [false, true] {
                let mut state = AppearanceState::load(fx.paths.clone());
                if already_paused {
                    state.pause_preview();
                }
                let epoch = state.preview_epoch;
                state.busy = true;
                if leave {
                    state.pause_preview();
                }
                state.finish_picture(Some(Ok(picture.clone())), epoch);
                assert!(state.photo_lock());
                assert_eq!(state.live_edit().is_some(), !leave);
                assert!(state.toggle(AppearanceToggle::ReducedMotion));
                assert!(state.live_edit().is_some());
                assert!(state.undo());
                assert!(!state.photo_lock());
            }
        }
    }

    #[test]
    fn selecting_another_preset_does_not_claim_the_previous_designs_held_pixels() {
        let fx = TempAppearance::new("held-pixels");
        appearance::apply_theme(&fx.paths, "nullkeel-dark", Some("nightwatch.png")).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert_eq!(state.selected_picture(), Some("nightwatch.png"));
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        assert_eq!(state.selected_picture(), Some("hoarfrost.png"));
        let saved = AppearanceState::load(fx.paths.clone());
        assert_eq!(saved.selected_picture(), Some("nightwatch.png"));
        assert!(state.live_edit().is_some());
        save_and_reload(&mut state);
        assert_eq!(state.selected_picture(), Some("hoarfrost.png"));
        assert!(state.live_edit().is_none());
        assert!(state.choose_picture(2, None));
        assert_eq!(state.selected_picture(), Some("nightwatch.png"));
        save_and_reload(&mut state);
        assert_eq!(state.selected_picture(), Some("nightwatch.png"));
    }

    #[test]
    fn follow_is_unavailable_if_a_pinned_store_becomes_unreadable() {
        let fx = TempAppearance::new("unreadable-pinned-store");
        let (base, _) = appearance::load_for_edit(&fx.paths).unwrap();
        appearance::set_personal_wallpaper(&fx.paths, &base, 1, 1, &[5; 4]).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.photo_lock());
        fs::write(fx.paths.theme_store().active_path(), b"invalid").unwrap();
        let paths = state.begin_reload().unwrap();
        assert!(state.finish_reload(AppearanceState::load(paths)));
        assert!(state.load_error);
        assert!(state.wallpaper_status().is_none());
        assert!(!state.photo_lock());
        assert!(!state.can_change_picture());
    }

    #[test]
    fn browsing_another_preset_does_not_save_its_remembered_picture_to_the_original() {
        let fx = TempAppearance::new("browse-presets");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        assert!(state.select_wallpaper(Wallpaper::QuietSignal));
        save_and_reload(&mut state);
        assert!(state.choose_design(catalog_index(&state, "nullkeel-dark")));
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        save_and_reload(&mut state);
        let baseline = state.latest_revision().unwrap().choice().revision();
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        assert_eq!(state.selected_picture(), Some("quiet-signal.png"));
        assert!(state.choose_design(catalog_index(&state, "nullkeel-dark")));
        assert_eq!(state.selected_picture(), Some("nightwatch.png"));
        assert!(!state.has_unsaved_edits());
        assert!(!state.can_save());
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        save_and_reload(&mut state);
        assert_eq!(state.latest_revision().unwrap().choice().revision(), baseline + 1);
        assert_eq!(state.selected_picture(), Some("nightwatch.png"));
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        assert_eq!(state.selected_picture(), Some("quiet-signal.png"));
    }

    #[test]
    fn a_preset_remembers_its_own_picture_in_the_preview_and_after_save() {
        let fx = TempAppearance::new("return-to-presets");
        let store = fx.paths.theme_store();
        let dir = store.system_dir().join("nullkeel-light/backgrounds");
        fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([5u8, 32, 160, 255]))
            .save(dir.join("hoarfrost.png"))
            .unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.choose_picture(1, None));
        save_and_reload(&mut state);
        assert_eq!(state.selected_picture(), Some("nightwatch.png"));
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        assert!(state.choose_picture(0, None));
        save_and_reload(&mut state);
        assert_eq!(state.selected_picture(), Some("hoarfrost.png"));
        for (id, name) in [("nullkeel-dark", "nightwatch.png"), ("nullkeel-light", "hoarfrost.png")] {
            assert!(state.choose_design(catalog_index(&state, id)));
            assert_eq!(state.selected_picture(), Some(name));
            save_and_reload(&mut state);
            assert_eq!(state.selected_picture(), Some(name));
            let saved = store.display_appearance().unwrap();
            assert_eq!(saved.identity(&store).selected_background(), Some(name));
        }
    }

    #[test]
    fn the_explicit_builtin_wallpaper_stays_selected_after_saving_beside_an_override() {
        let fx = TempAppearance::new("override-wallpaper");
        let store = fx.paths.theme_store();
        let personal = Theme::Light.builtin();
        let folder = store.user_themes_dir().join(&personal.id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        assert!(state.choose_picture(3, None));
        assert_eq!(state.selected_picture(), Some("quiet-signal.png"));
        save_and_reload(&mut state);
        assert!(!state.latest_revision().unwrap().choice().personal_theme());
        assert_eq!(state.selected_picture(), Some("quiet-signal.png"));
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
            assert!(state.toggle(AppearanceToggle::Studio));
            assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::Studio));
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.undo());
        assert_eq!(state.live_theme.id, "tokyo-night");
        assert_eq!(state.active_palette().accent, store.load_active().colors.accent);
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
        let origins: std::collections::BTreeSet<_> = state
            .app_catalog()
            .filter(|t| t.id == personal.id)
            .map(|t| t.builtin)
            .collect();
        assert_eq!(origins, [false, true].into());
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
            assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        assert_eq!(state.active_palette(), palette);
        save_and_reload(&mut state);
        assert!(!state.draft.reduced_motion);
        assert_eq!(store.load_active(), active);

        assert!(state.toggle(AppearanceToggle::Studio));
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);
        assert!(state.toggle(AppearanceToggle::Studio));
        assert_eq!(state.active_palette(), palette);
        assert!(state.undo());
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        fs::remove_dir_all(store.user_themes_dir().join(&theme.id)).unwrap();
        reload(&mut state);
        assert!(state.draft.studio);
        assert_eq!(store.load_active().theme_id, theme.id);
        assert!(state.toggle(AppearanceToggle::Studio));
        assert_eq!(state.active_palette(), palette);
        save_and_reload(&mut state);
        let restored = store.load_active();
        assert_eq!(restored.theme_id, theme.id);
        assert_eq!(restored.colors, theme.colors);
        assert_eq!(restored.background, active.background);
        assert!(!restored.studio);
        assert!(!state.draft.reduced_motion);
    }

    #[test]
    fn returning_to_a_saved_preset_and_app_choice_follows_the_next_external_edit() {
        let fx = TempAppearance::new("app-return");
        let editor = Application::Editor;
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Dark),
                apps: [(editor, AppChoice::AlwaysLight)].into(),
                ..Default::default()
            },
        )
        .unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
        state.choose_app(editor, AppChoice::AlwaysDark);
        state.choose_app(editor, AppChoice::AlwaysLight);
        state.mark_changed();
        assert!(state.choose_design(catalog_index(&state, "nullkeel-dark")));
        assert!(!state.has_unsaved_edits());
        assert!(!state.previewing);
        let current = appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        state.reconcile(appearance::load_for_edit(&fx.paths));
        assert_eq!(state.revision.as_ref().unwrap().choice().revision(), current.revision);
        assert!(state.toggle(AppearanceToggle::Studio));
        save_and_reload(&mut state);
        assert!(!appearance::get(&fx.paths).unwrap().studio);
    }

    #[test]
    fn wallpaper_edits_follow_the_effective_desktop_when_an_external_theme_switches_back_to_a_preset() {
        let fx = TempAppearance::new("app-picture");
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Dark),
                ..Default::default()
            },
        )
        .unwrap();
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));
        state.choose_app(Application::Editor, AppChoice::AlwaysLight);
        state.mark_changed();
        appearance::apply_theme(&fx.paths, "nord", None).unwrap();
        state.reconcile(appearance::load_for_edit(&fx.paths));
        assert_eq!(state.chosen_design().unwrap().id, "nullkeel-dark");
        assert_eq!(state.app_palette(Application::Editor).unwrap().id, "nullkeel-light");
        appearance::set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::WarmPaper),
                wallpaper: Some(Wallpaper::SignalFeather),
                ..Default::default()
            },
        )
        .unwrap();
        state.reconcile(appearance::load_for_edit(&fx.paths));
        assert_eq!(state.chosen_design().unwrap().id, "warm-paper");
        assert!(!state.app_edition_changed(Application::Editor));
        assert!(state.app_palette(Application::Editor).is_none());
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Refresh);
        reload(&mut state);
        let result = appearance::get(&fx.paths).unwrap();
        assert_eq!(
            result.apps[&Application::Editor].theme_id.as_deref(),
            Some("warm-paper")
        );
        assert_eq!(result.wallpaper, Wallpaper::Nightwatch);
    }

    fn catalog_index(state: &AppearanceState, id: &str) -> usize {
        state.catalog.iter().position(|entry| entry.id == id).unwrap()
    }

    #[test]
    fn unpinning_follows_the_remembered_picture_when_returning_to_the_saved_design() {
        for (id, picture) in [("nullkeel-dark", "nightwatch.png"), ("harbor", "harbor-west.png")] {
            let fx = TempAppearance::new("unpin-round-trip");
            crate::tree_tests::add_harbor(&fx.paths);
            appearance::apply_theme(&fx.paths, id, Some(picture)).unwrap();
            let (base, _) = appearance::load_for_edit(&fx.paths).unwrap();
            appearance::set_personal_wallpaper(&fx.paths, &base, 1, 1, &[42; 4]).unwrap();
            let mut state = AppearanceState::load(fx.paths.clone());
            assert!(state.choose_design(catalog_index(&state, "nullkeel-light")));
            state.stage_picture(Some(appearance::PhotoEdit::FollowSelection));
            assert_eq!(state.selected_picture(), Some("hoarfrost.png"));
            assert!(state.choose_design(catalog_index(&state, id)));
            assert!(!state.photo_lock(), "{id}");
            assert_eq!(state.selected_picture(), Some(picture));
            assert!(fx.paths.theme_store().display_appearance().unwrap().wallpaper_pinned());
            save_and_reload(&mut state);
            assert!(!state.photo_lock());
            assert_eq!(state.selected_picture(), Some(picture));
            assert_eq!(state.latest_revision().unwrap().theme_id(), id);
        }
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
        assert!(state.toggle(AppearanceToggle::Studio));
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
        assert_eq!(state.active_palette(), Palette::studio_neutral());
        for design in &state.catalog {
            assert_eq!(
                state.swatch_palette(design),
                Palette::studio_neutral(),
                "{}",
                design.name
            );
        }
        assert_eq!(state.chosen_design().unwrap().name, "Harbor");
        assert_eq!(state.live_theme.name, "Nullkeel Dark");
        assert!(!store.appearance_directory().exists());
        assert!(state.undo());
        assert_eq!(state.chosen_design().unwrap().id, "nullkeel-dark");
        assert!(!store.appearance_directory().exists());
        assert!(state.choose_design(index));
        assert!(state.choose_picture(1, None));
        assert!(state.toggle(AppearanceToggle::Studio));
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        save_and_reload(&mut state);
        assert_eq!(state.live_theme.name, "Harbor");
        assert_eq!(state.selected_picture(), Some("harbor-west.png"));
        assert!(state.displayed().studio && !state.displayed().reduced_motion);
        assert_eq!(store.appearance_history().unwrap().len(), 1);
        let pixels = store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap();
        assert!(state.toggle(AppearanceToggle::Studio));
        assert_eq!(state.active_palette(), Palette::from_theme(&harbor));
        assert_eq!(state.swatch_palette(&harbor), Palette::from_theme(&harbor));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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

    #[test]
    fn an_old_empty_account_snapshot_cannot_clear_a_first_save_accent_conflict() {
        let fx = TempAppearance::new("first-accent");
        let mut state = AppearanceState::load(fx.paths.clone());
        let (empty, initial) = appearance::load_for_edit(&fx.paths).unwrap();
        assert_eq!(empty.choice().revision(), 0);
        state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
        state.mark_changed();
        let other = publish_accent(&fx.paths, "#46c992");
        assert_eq!(other.revision, 1);
        let failure = state.begin_save().unwrap().run();
        assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
        state.set_theme_accent(None);
        state.mark_changed();
        assert!(state.has_unsaved_edits());
        state.apply_external_snapshot(Ok(empty), initial);
        assert!(state.previewing && state.has_unsaved_edits());
        let paths = state.begin_store_check().unwrap();
        assert!(state.begin_store_check().is_none());
        state.finish_store_check(appearance::load_for_edit(&paths));
        assert!(state.previewing && state.has_unsaved_edits());
        let (latest, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(latest), active);
        assert_eq!(state.active_palette().accent, 0x49d7e8);
        let failure = state.begin_save().unwrap().run();
        assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
        assert_eq!(appearance::get(&fx.paths).unwrap(), other);
        assert!(state.undo());
        assert_eq!(state.accent(), Some(other.accent));
        assert_eq!(state.active_palette().accent, 0x46c992);
    }

    #[test]
    fn a_store_removed_during_an_accent_save_is_checked_after_the_conflict_arrives() {
        for fresh in [true, false] {
            let fx = TempAppearance::new("removed-during-save");
            let mut state = AppearanceState::load(fx.paths.clone());
            if !fresh {
                save_and_reload(&mut state);
            }
            state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
            state.mark_changed();
            let green = publish_accent(&fx.paths, "#46c992");
            let failure = state.begin_save().unwrap().run();
            assert!(matches!(&failure, Err(AppearanceError::Conflict { latest, .. })
                if latest.choice().revision() == green.revision));
            fs::rename(fx.paths.theme_store().appearance_directory(), fx.root.join("prior")).unwrap();
            let (empty, active) = appearance::load_for_edit(&fx.paths).unwrap();
            state.apply_external_snapshot(Ok(empty), active);
            assert!(state.begin_store_check().is_none());
            assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
            let paths = state.begin_store_check().unwrap();
            state.finish_store_check(appearance::load_for_edit(&paths));
            assert!(state.has_unsaved_edits());
            assert_eq!(state.active_palette().accent, 0xff8c42);
            assert!(state.undo());
            assert_eq!(state.latest_revision().unwrap().choice().revision(), 0);
            assert_eq!(state.active_palette().accent, 0x49d7e8);
        }
    }

    #[test]
    fn an_accent_recheck_retries_a_racing_publication_and_preserves_the_draft_through_a_read_error() {
        let fx = TempAppearance::new("recheck-race");
        let store = fx.paths.theme_store();
        let mut state = AppearanceState::load(fx.paths.clone());
        save_and_reload(&mut state);
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        save_and_reload(&mut state);
        assert_eq!(state.latest_revision().unwrap().choice().revision(), 2);
        state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
        state.mark_changed();
        fs::rename(store.appearance_directory(), fx.root.join("prior")).unwrap();
        let (empty, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(empty), active);
        let stale = appearance::load_for_edit(&state.begin_store_check().unwrap());
        let green = publish_accent(&fx.paths, "#46c992");
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision.clone()), active.clone());
        state.finish_store_check(stale);
        assert_ne!(state.latest_revision().unwrap().choice().revision(), 0);
        let paths = state.begin_store_check().unwrap();
        let head = store.active_path();
        let healthy = fs::read(&head).unwrap();
        fs::write(&head, b"partial").unwrap();
        state.finish_store_check(appearance::load_for_edit(&paths));
        assert!(state.load_error && !state.can_save());
        assert!(state.has_unsaved_edits());
        assert_eq!(state.active_palette().accent, 0xff8c42);
        fs::write(head, healthy).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert_eq!(green.revision, 1);
        let paths = state.begin_store_check().unwrap();
        state.finish_store_check(appearance::load_for_edit(&paths));
        assert!(state.can_save());
        assert!(state.undo());
        assert_eq!(state.accent(), Some(green.accent));
    }

    #[test]
    fn a_saved_accent_is_verified_again_if_the_watcher_saw_damage_during_publication() {
        let fx = TempAppearance::new("accent-publication-damage");
        let store = fx.paths.theme_store();
        let mut state = AppearanceState::load(fx.paths.clone());
        state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
        state.mark_changed();
        let saved = state.begin_save().unwrap().run().unwrap();
        let head = store.active_path();
        let healthy = fs::read(&head).unwrap();
        fs::write(&head, b"partial").unwrap();
        state.apply_external_snapshot(
            Err(appearance::load_for_edit(&fx.paths).unwrap_err()),
            store.load_active(),
        );
        assert!(state.load_error);
        fs::write(head, healthy).unwrap();
        assert_eq!(state.finish_save(Ok(saved)), SaveOutcome::Refresh);
        reload(&mut state);
        assert_eq!(state.active_palette().accent, 0xff8c42);
        assert!(!state.has_unsaved_edits());
        assert!(!state.load_error);
    }

    #[test]
    fn a_failed_accent_reload_uses_the_pending_store_check_once() {
        for repaired in [true, false] {
            let fx = TempAppearance::new("pending-store-check");
            let store = fx.paths.theme_store();
            let mut state = AppearanceState::load(fx.paths.clone());
            let (empty, active) = appearance::load_for_edit(&fx.paths).unwrap();
            state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
            state.mark_changed();
            let saved = state.begin_save().unwrap().run().unwrap();
            state.apply_external_snapshot(Ok(empty), active);
            let head = store.active_path();
            let healthy = fs::read(&head).unwrap();
            fs::write(&head, b"partial").unwrap();
            state.apply_external_snapshot(
                Err(appearance::load_for_edit(&fx.paths).unwrap_err()),
                store.load_active(),
            );
            assert_eq!(state.finish_save(Ok(saved)), SaveOutcome::Refresh);
            let failed = AppearanceState::load(state.begin_reload().unwrap());
            assert!(failed.load_error);
            if repaired {
                fs::write(head, healthy).unwrap();
            }
            assert!(!state.finish_reload(failed));
            let retry = AppearanceState::load(state.begin_reload().unwrap());
            assert!(state.finish_reload(retry));
            assert_eq!(state.load_error, !repaired);
            assert!(!state.can_save());
            assert!(!state.has_unsaved_edits());
            assert_eq!(state.active_palette().accent, 0xff8c42);
            assert!(state.begin_store_check().is_none());
        }
    }

    #[test]
    fn a_delayed_accent_conflict_preserves_a_newer_read_error_until_verified_recovery() {
        for saw_publication in [false, true] {
            let fx = TempAppearance::new("conflict-after-damage");
            let store = fx.paths.theme_store();
            let mut state = AppearanceState::load(fx.paths.clone());
            state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
            state.mark_changed();
            let green = publish_accent(&fx.paths, "#46c992");
            let failure = state.begin_save().unwrap().run();
            assert!(matches!(&failure, Err(AppearanceError::Conflict { latest, .. })
                if latest.choice().revision() == green.revision));
            if saw_publication {
                let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
                state.apply_external_snapshot(Ok(revision), active);
            }
            let head = store.active_path();
            let healthy = fs::read(&head).unwrap();
            fs::write(&head, b"partial").unwrap();
            let damaged = appearance::load_for_edit(&fx.paths).unwrap_err();
            state.apply_external_snapshot(Err(damaged.clone()), store.load_active());
            assert!(state.load_error);
            assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
            assert!(state.load_error && !state.can_save());
            assert_eq!(state.error.as_deref(), Some(damaged.message.as_str()));
            assert!(state.personalization_conflicts().is_empty());
            assert!(state.begin_save().is_none());
            let paths = state.begin_store_check().unwrap();
            state.finish_store_check(appearance::load_for_edit(&paths));
            assert!(state.load_error && !state.can_save());
            assert!(state.has_unsaved_edits());
            assert_eq!(state.active_palette().accent, 0xff8c42);
            fs::write(head, healthy).unwrap();
            let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
            state.apply_external_snapshot(Ok(revision), active);
            assert!(state.can_save() && state.error.is_none());
            assert_eq!(state.personalization_conflicts().len(), 1);
            assert!(state.undo());
            assert_eq!(state.accent(), Some(green.accent));
        }
    }

    #[test]
    fn a_conflict_from_a_removed_store_cannot_replace_a_newer_accent() {
        for old_revision in [1, 2] {
            let fx = TempAppearance::new("accent-old-store");
            let mut state = AppearanceState::load(fx.paths.clone());
            state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
            state.mark_changed();
            for _ in 0..old_revision {
                publish_accent(&fx.paths, "#46c992");
            }
            let failure = state.begin_save().unwrap().run();
            assert!(matches!(&failure, Err(AppearanceError::Conflict { latest, .. })
                if latest.choice().revision() == old_revision));
            let (old, active) = appearance::load_for_edit(&fx.paths).unwrap();
            fs::rename(fx.paths.theme_store().appearance_directory(), fx.root.join("old")).unwrap();
            let replacement = publish_accent(&fx.paths, "#587dfb");
            assert_eq!(replacement.revision, 1);
            let (newest, current) = appearance::load_for_edit(&fx.paths).unwrap();
            state.apply_external_snapshot(Ok(newest.clone()), current);
            assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
            assert_eq!(state.latest_revision(), Some(&newest));
            let paths = state.begin_store_check().unwrap();
            state.finish_store_check(appearance::load_for_edit(&paths));
            assert_eq!(state.active_palette().accent, 0xff8c42);
            assert!(state.undo());
            assert_eq!(state.accent(), Some(replacement.accent));
            if old_revision == replacement.revision {
                state.apply_external_snapshot(Ok(old), active);
                assert_eq!(state.accent(), Some(replacement.accent));
                let paths = state.begin_store_check().unwrap();
                state.finish_store_check(appearance::load_for_edit(&paths));
                assert_eq!(state.accent(), Some(replacement.accent));
            }
        }
    }

    #[test]
    fn a_picture_conflict_keeps_the_accent_from_a_replacement_store() {
        let fx = TempAppearance::new("accent-picture-conflict");
        let mut state = AppearanceState::load(fx.paths.clone());
        let shown = state.latest_revision().unwrap().clone();
        state.busy = true;
        publish_accent(&fx.paths, "#46c992");
        let (green, _) = appearance::load_for_edit(&fx.paths).unwrap();
        appearance::set_personal_wallpaper(&fx.paths, &green, 1, 1, &[1; 4]).unwrap();
        let failure = appearance::restore_wallpaper(&fx.paths, &shown).unwrap_err();
        assert!(matches!(&failure, AppearanceError::Conflict { latest, .. } if latest.choice().revision() == 2));
        fs::rename(fx.paths.theme_store().appearance_directory(), fx.root.join("prior")).unwrap();
        let replacement = publish_accent(&fx.paths, "#587dfb");
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        state.finish_picture(Some(Err(failure)), state.preview_epoch);
        assert_eq!(state.accent(), Some(replacement.accent));
        let paths = state.begin_store_check().unwrap();
        state.finish_store_check(appearance::load_for_edit(&paths));
        assert_eq!(state.accent(), Some(replacement.accent));
        assert!(!state.has_unsaved_edits());
    }

    #[test]
    fn a_delayed_accent_conflict_cannot_replace_a_newer_watcher_revision() {
        let fx = TempAppearance::new("late-accent-conflict");
        let mut state = AppearanceState::load(fx.paths.clone());
        state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
        state.mark_changed();
        publish_accent(&fx.paths, "#46c992");
        let failure = state.begin_save().unwrap().run();
        let newest = publish_accent(&fx.paths, "#587dfb");
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        assert!(matches!(&failure, Err(AppearanceError::Conflict { latest, .. })
            if latest.choice().revision() < revision.choice().revision()));
        state.apply_external_snapshot(Ok(revision), active);
        assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
        let paths = state.begin_store_check().unwrap();
        state.finish_store_check(appearance::load_for_edit(&paths));
        assert_eq!(state.active_palette().accent, 0xff8c42);
        state.set_theme_accent(None);
        state.mark_changed();
        assert!(state.has_unsaved_edits());
        assert!(state.undo());
        assert_eq!(state.accent(), Some(newest.accent));
        assert_eq!(state.active_palette().accent, newest.accent.value.rgb());
        assert_eq!(state.latest_revision().unwrap().choice().revision(), newest.revision);
    }

    #[test]
    fn an_external_accent_revert_during_a_failed_save_ends_the_resolved_preview() {
        let fx = TempAppearance::new("resolved-while-saving");
        let mut state = AppearanceState::load(fx.paths.clone());
        let change = |choice: &str, state: &mut AppearanceState| {
            let saved = publish_accent(&fx.paths, choice);
            let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
            state.apply_external_snapshot(Ok(revision), active);
            saved
        };
        state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
        state.mark_changed();
        change("#46c992", &mut state);
        state.set_theme_accent(None);
        state.mark_changed();
        let failure = state.begin_save().unwrap().run();
        let restored = change("inherit", &mut state);
        assert_eq!(state.finish_save(failure), SaveOutcome::Failed);
        let paths = state.begin_store_check().unwrap();
        state.finish_store_check(appearance::load_for_edit(&paths));
        assert!(!state.has_unsaved_edits());
        assert!(!state.previewing);
        assert!(!state.can_save());
        assert!(state.error.is_none());
        assert_eq!(state.footer_status(), "All changes saved");
        assert_eq!(state.revision.as_ref().unwrap().choice().revision(), restored.revision);
        assert_eq!(appearance::get(&fx.paths).unwrap(), restored);
    }

    #[test]
    fn an_accent_conflict_that_returns_to_the_reviewed_color_needs_no_save() {
        let fx = TempAppearance::new("accent-returned");
        let change = |choice: &str, state: &mut AppearanceState| {
            let saved = publish_accent(&fx.paths, choice);
            let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
            state.apply_external_snapshot(Ok(revision), active);
            saved
        };
        let mut state = AppearanceState::load(fx.paths.clone());
        let original = change("#587dfb", &mut state);
        state.set_theme_accent(Some("#ff8c42".parse().unwrap()));
        state.mark_changed();
        change("#46c992", &mut state);
        state.set_theme_accent(original.theme_accent);
        state.mark_changed();
        assert!(state.has_unsaved_edits());
        assert_eq!(state.accent(), Some(original.accent));
        let restored = change("#587dfb", &mut state);
        assert!(!state.has_unsaved_edits());
        assert!(!state.previewing);
        assert!(!state.can_save());
        assert_eq!(state.revision.as_ref().unwrap().choice().revision(), restored.revision);
        assert_eq!(appearance::get(&fx.paths).unwrap(), restored);
    }

    #[test]
    fn inheriting_a_new_external_accent_keeps_the_open_motion_draft() {
        let fx = TempAppearance::new("inherit-during-motion");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        let other = publish_accent(&fx.paths, "#ff8c42");
        let (revision, active) = appearance::load_for_edit(&fx.paths).unwrap();
        state.apply_external_snapshot(Ok(revision), active);
        assert_eq!(state.active_palette().accent, 0xff8c42);
        state.set_theme_accent(None);
        state.mark_changed();
        assert_eq!(state.active_palette().accent, 0x49d7e8);
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Refresh);
        reload(&mut state);
        let saved = appearance::get(&fx.paths).unwrap();
        assert_eq!(saved.revision, other.revision + 1);
        assert!(saved.theme_accent.is_none());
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
        assert!(state.toggle(AppearanceToggle::Studio));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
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
                ..Default::default()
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
        assert!(state.toggle(AppearanceToggle::ReducedMotion));
        let save = state.begin_save().unwrap();
        assert_eq!(state.finish_save(save.run()), SaveOutcome::Saved);

        appearance::set(
            &fx_cli.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Light),
                wallpaper: Some(Wallpaper::Nightwatch),
                studio: Some(false),
                reduced_motion: Some(false),
                ..Default::default()
            },
        )
        .unwrap();

        let snapshot = |fx: &TempAppearance| {
            let store = fx.paths.theme_store();
            let saved = store.saved_appearance().unwrap().unwrap();
            let mut edits = store.appearance_history().unwrap();
            assert_eq!(edits.len(), 1);
            assert!(edits[0].unix_seconds > 0);
            let local_time = edits[0].local_time.take().unwrap();
            assert_eq!(u64::try_from(local_time.timestamp()).unwrap(), edits[0].unix_seconds);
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
