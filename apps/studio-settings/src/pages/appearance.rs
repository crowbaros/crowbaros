// SPDX-License-Identifier: MIT
//! Appearance page: theme, wallpaper, Studio Mode, and reduced motion.

use crate::Settings;
use crate::pages::common::{tab_focus, toggled};
use crate::pages::{FooterMode, MotionConnector, SettingsPage};
use crate::session;
use crate::theme::{self, Palette};
use crowbar_actions::appearance::{
    self, AppearancePaths, AppearancePreferences as Preferences, SaveResult, Theme, Wallpaper,
};
use crowbar_actions::watch::AppearanceSnapshot;
use crowbar_theme::ActiveTheme;
use crowbar_ui::{divider, toggle_pill};
use gpui::{Context, Div, FocusHandle, FontWeight, ObjectFit, Role, Stateful, Window, div, img, prelude::*, px, rgb};
use std::path::PathBuf;

pub(crate) fn wallpaper_path(wallpaper: Wallpaper) -> Option<PathBuf> {
    let installed = PathBuf::from("/usr/share/crowbaros-shell").join(wallpaper.asset_name());
    if installed.is_file() {
        return Some(installed);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let shell_asset = manifest_dir.join("../shell/assets").join(wallpaper.asset_name());
    if shell_asset.is_file() {
        return Some(shell_asset);
    }
    let brand_kit_name = match wallpaper {
        Wallpaper::SignalFeather => "signal-feather.png",
        Wallpaper::Nightwatch => "nightwatch.png",
        Wallpaper::QuietSignal => "quiet-signal-4k.png",
    };
    let brand_kit = manifest_dir
        .join("../../docs/branding/crowbaros-brand-kit/wallpapers")
        .join(brand_kit_name);
    if brand_kit.is_file() {
        return Some(brand_kit);
    }
    None
}

/// Pure, GPUI-independent state machine for Appearance preferences and live theme previewing.
pub(crate) struct AppearanceState {
    pub(crate) paths: AppearancePaths,
    pub(crate) saved: Option<Preferences>,
    pub(crate) draft: Preferences,
    pub(crate) builtin_wallpaper_selected: bool,
    pub(crate) live_theme: ActiveTheme,
    pub(crate) previewing: bool,
    pub(crate) load_error: bool,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    pub(crate) status: String,
}

impl AppearanceState {
    pub(crate) fn load(paths: AppearancePaths) -> Self {
        let loaded = appearance::load_preferences(&paths);
        let error = loaded.as_ref().err().map(|e| e.message.clone());
        let saved = loaded.unwrap_or_default();
        let draft = saved.clone().unwrap_or_default();
        let live_theme = appearance::load_active_theme(&paths);
        Self {
            paths,
            saved,
            draft,
            builtin_wallpaper_selected: false,
            live_theme,
            previewing: false,
            load_error: error.is_some(),
            error,
            busy: false,
            status: String::new(),
        }
    }

    pub(crate) fn active_palette(&self) -> Palette {
        theme::resolve_palette(&self.live_theme, &self.draft, self.previewing)
    }

    pub(crate) fn dirty(&self) -> bool {
        self.builtin_wallpaper_selected || self.saved.as_ref() != Some(&self.draft)
    }

    pub(crate) fn has_unsaved_edits(&self) -> bool {
        self.builtin_wallpaper_selected || (self.dirty() && self.draft != self.saved.clone().unwrap_or_default())
    }

    pub(crate) fn can_save(&self) -> bool {
        self.dirty() && !self.load_error && !self.busy
    }

    pub(crate) fn select_theme(&mut self, theme: Theme) -> bool {
        if self.busy {
            return false;
        }
        self.draft.theme = theme;
        self.mark_changed();
        true
    }

    pub(crate) fn select_wallpaper(&mut self, wallpaper: Wallpaper) -> bool {
        if self.busy {
            return false;
        }
        self.draft.wallpaper = wallpaper;
        self.builtin_wallpaper_selected = true;
        self.mark_changed();
        true
    }

    pub(crate) fn toggle_studio(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.draft.studio = !self.draft.studio;
        self.mark_changed();
        true
    }

    pub(crate) fn toggle_reduced_motion(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.draft.reduced_motion = !self.draft.reduced_motion;
        self.mark_changed();
        true
    }

    fn mark_changed(&mut self) {
        self.previewing = true;
        self.status.clear();
        if !self.load_error {
            self.error = None;
        }
    }

    pub(crate) fn begin_save(&mut self) -> Option<(AppearancePaths, Option<Preferences>, Preferences, bool)> {
        if !self.can_save() {
            return None;
        }
        self.busy = true;
        self.error = None;
        self.status = "Saving…".into();
        Some((
            self.paths.clone(),
            self.saved.clone(),
            self.draft.clone(),
            self.builtin_wallpaper_selected,
        ))
    }

    pub(crate) fn finish_save(&mut self, draft: Preferences, result: Result<SaveResult, String>) -> bool {
        self.busy = false;
        match result {
            Ok(saved) => {
                self.live_theme = saved.active_theme;
                self.previewing = false;
                self.saved = Some(draft);
                if let Some(ref warning) = saved.theme_sync_warning {
                    log::warn!("STUDIO event=theme-sync-failed {warning}");
                }
                match (saved.custom_wallpaper_warning, saved.theme_sync_warning) {
                    (None, None) => {
                        self.builtin_wallpaper_selected = false;
                        self.status = "Saved.".into();
                    }
                    (Some(wallpaper_warn), None) => {
                        self.error = Some(wallpaper_warn);
                        self.status = "Appearance saved; wallpaper unchanged.".into();
                    }
                    (None, Some(theme_warn)) => {
                        self.builtin_wallpaper_selected = false;
                        self.error = Some(theme_warn);
                        self.status = "Appearance saved; theme files not synced.".into();
                    }
                    (Some(wallpaper_warn), Some(theme_warn)) => {
                        self.error = Some(format!("{wallpaper_warn} {theme_warn}"));
                        self.status = "Appearance saved; wallpaper and theme files not synced.".into();
                    }
                }
                true
            }
            Err(error) => {
                self.error = Some(error);
                self.status = "Changes not saved.".into();
                false
            }
        }
    }

    pub(crate) fn undo(&mut self) -> bool {
        if self.busy || (!self.has_unsaved_edits() && !self.previewing) {
            return false;
        }
        self.draft = self.saved.clone().unwrap_or_default();
        self.builtin_wallpaper_selected = false;
        self.previewing = false;
        self.status = "Preview reset.".into();
        if !self.load_error {
            self.error = None;
        }
        true
    }

    pub(crate) fn reload(&mut self) -> bool {
        if self.busy {
            return false;
        }
        match appearance::load_preferences(&self.paths) {
            Ok(saved) => {
                self.saved = saved;
                self.draft = self.saved.clone().unwrap_or_default();
                self.builtin_wallpaper_selected = false;
                self.live_theme = appearance::load_active_theme(&self.paths);
                self.previewing = false;
                self.error = None;
                self.load_error = false;
                self.status = "Reloaded saved preferences.".into();
                true
            }
            Err(e) => {
                self.error = Some(e.message);
                self.load_error = true;
                false
            }
        }
    }

    /// Reconciles an external appearance change reported by
    /// `crowbar_actions::watch::AppearanceWatcher` (for example from `crowbar`
    /// or the Agent).
    pub(crate) fn apply_external_snapshot(
        &mut self,
        snapshot: AppearanceSnapshot,
        appearance_unsaved: bool,
        any_busy: bool,
    ) {
        self.live_theme = snapshot.active_theme;
        if !self.previewing && !appearance_unsaved && !any_busy {
            match snapshot.preferences {
                Ok(reloaded) => {
                    let changed = reloaded != self.saved;
                    self.saved = reloaded;
                    self.draft = self.saved.clone().unwrap_or_default();
                    if changed || self.load_error {
                        self.error = None;
                    }
                    self.load_error = false;
                }
                Err(err) => {
                    log::warn!("STUDIO event=appearance-watch-invalid-preferences {}", err.message);
                }
            }
        }
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.status.is_empty() {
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
    motion_connect: MotionConnector,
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
    pub(crate) fn new(paths: AppearancePaths, motion_connect: MotionConnector, cx: &mut Context<Settings>) -> Self {
        let state = AppearanceState::load(paths);
        log::info!(
            "STUDIO event=opened theme={:?} studio={} reduced_motion={} wallpaper={:?}",
            state.draft.theme,
            state.draft.studio,
            state.draft.reduced_motion,
            state.draft.wallpaper
        );
        Self {
            state,
            motion_connect,
            wallpaper_paths: Wallpaper::ALL.map(wallpaper_path),
            theme_handles: [tab_focus(cx), tab_focus(cx), tab_focus(cx)],
            wallpaper_handles: [tab_focus(cx), tab_focus(cx), tab_focus(cx)],
            studio_handle: tab_focus(cx),
            reduced_motion_handle: tab_focus(cx),
        }
    }

    pub(crate) fn initial_focus(&self) -> &FocusHandle {
        &self.theme_handles[0]
    }

    pub(crate) fn active_palette(&self) -> Palette {
        self.state.active_palette()
    }

    fn log_preview(&self) {
        log::info!(
            "STUDIO event=preview theme={:?} studio={} reduced_motion={} wallpaper={:?}",
            self.state.draft.theme,
            self.state.draft.studio,
            self.state.draft.reduced_motion,
            self.state.draft.wallpaper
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
        let selected = self.state.draft.theme == theme;
        let preview = theme::palette_for_preferences(&Preferences {
            theme,
            studio: self.state.draft.studio,
            ..Preferences::default()
        });
        let handle = &self.theme_handles[index];
        let focus = handle.is_focused(window);
        let focus_click = handle.clone();
        div()
            .id(("theme", index))
            .role(Role::RadioButton)
            .aria_label(format!("Theme: {}", theme.label()))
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
            .hover(|s| s.opacity(0.86))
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
        let selected = self.state.draft.wallpaper == wallpaper;
        let handle = &self.wallpaper_handles[index];
        let focus = handle.is_focused(window);
        let focus_click = handle.clone();
        let preview = if self.state.draft.studio {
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
            .hover(|s| s.opacity(0.86))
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
        let ok = self.state.reload();
        cx.notify();
        ok
    }

    fn dirty(&self) -> bool {
        self.state.dirty()
    }

    fn has_unsaved_edits(&self) -> bool {
        self.state.has_unsaved_edits()
    }

    fn save(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some((paths, expected, draft, builtin_wallpaper_selected)) = self.state.begin_save() else {
            return false;
        };
        let motion_connect = self.motion_connect.clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = motion_connect().and_then(|motion| {
                appearance::save_checked(&paths, &draft, &expected, builtin_wallpaper_selected, motion.as_ref())
                    .map_err(|e| e.message)
            });
            (draft, result)
        });
        cx.spawn(async move |this, cx| {
            let (draft, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(_) => {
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
                if this.pages.appearance.state.finish_save(draft, result) {
                    this.close_guard.keep_editing();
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
        !self.state.busy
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
                            .child(if self.state.draft.studio {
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
                    .when(self.state.draft.studio, |d| {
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
                            value: self.state.draft.studio,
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
                            title: if session::on_crowbaros() {
                                "Reduced motion preference"
                            } else {
                                "Reduced motion"
                            },
                            description: if session::on_crowbaros() {
                                "Saved for compatible desktops. This desktop has no animations."
                            } else {
                                "Turn off desktop window and workspace animations when you save."
                            },
                            value: self.state.draft.reduced_motion,
                        },
                        p,
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(if session::on_crowbaros() {
                        "Saved appearance and wallpaper also apply to the shell. Other applications keep their own themes."
                    } else {
                        "Appearance currently styles Studio Settings. Reduced motion applies to your Hyprland desktop and is restored at login."
                    }),
            )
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
        assert!(state.dirty(), "first run allows saving default preferences");
        assert!(
            !state.has_unsaved_edits(),
            "closing without edits on a fresh account must not prompt"
        );

        assert!(state.select_theme(Theme::Light));
        assert!(state.previewing);
        assert!(state.has_unsaved_edits());
        assert_eq!(state.footer_status(), "Preview · not saved");

        assert!(state.undo());
        assert!(!state.previewing);
        assert!(!state.has_unsaved_edits());
        assert_eq!(state.draft.theme, Theme::Dark);
    }

    #[test]
    fn save_roundtrip_and_reload_go_through_crowbar_actions() {
        let fx = TempAppearance::new("roundtrip");
        let mut state = AppearanceState::load(fx.paths.clone());
        assert!(state.select_theme(Theme::WarmPaper));
        assert!(state.select_wallpaper(Wallpaper::Nightwatch));

        let (paths, expected, draft, builtin_selected) = state.begin_save().unwrap();
        assert!(state.busy);
        assert!(!state.select_theme(Theme::Light), "edits locked while saving");

        let motion = session::Session::NoAnimations;
        let result =
            appearance::save_checked(&paths, &draft, &expected, builtin_selected, &motion).map_err(|e| e.message);
        assert!(state.finish_save(draft, result));
        assert!(!state.busy);
        assert!(!state.dirty());
        assert!(!state.has_unsaved_edits());
        assert!(!state.undo(), "undo on clean appearance must be a no-op");
        assert_eq!(state.footer_status(), "Saved.");

        assert!(state.select_theme(Theme::Light));
        assert!(state.reload());
        assert_eq!(state.draft.theme, Theme::WarmPaper);
        assert_eq!(state.footer_status(), "Reloaded saved preferences.");
    }

    #[test]
    fn external_action_change_updates_open_appearance_state_via_watcher() {
        let fx = TempAppearance::new("external-watch");
        let mut state = AppearanceState::load(fx.paths.clone());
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
        state.apply_external_snapshot(snapshot, false, false);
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
        let (paths, expected, draft, builtin_selected) = state.begin_save().unwrap();
        let motion = session::Session::NoAnimations;
        let res = appearance::save_checked(&paths, &draft, &expected, builtin_selected, &motion).map_err(|e| e.message);
        assert!(state.finish_save(draft, res));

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

        for rel in [
            "crowbaros/appearance.json",
            "foot/theme.ini",
            "gtk-3.0/colors.css",
            "gtk-4.0/colors.css",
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
        let (paths, expected, draft, builtin_selected) = state.begin_save().unwrap();
        let motion = session::Session::NoAnimations;
        let res = appearance::save_checked(&paths, &draft, &expected, builtin_selected, &motion).map_err(|e| e.message);
        assert!(state.finish_save(draft.clone(), res));
        assert_eq!(state.saved, Some(draft.clone()));
        assert!(!state.has_unsaved_edits());
        assert!(state.error.is_some());

        let echo = crowbar_actions::watch::AppearanceSnapshot {
            preferences: Ok(Some(draft.clone())),
            appearance: Ok(crowbar_actions::appearance::Appearance::from_preferences(&draft, false)),
            active_theme: appearance::load_active_theme(&fx.paths),
        };
        state.apply_external_snapshot(echo, false, false);
        assert!(
            state.error.is_some(),
            "watcher self-echo must not clear post-commit warning banner"
        );

        assert!(state.select_theme(Theme::WarmPaper));
        let (paths2, expected2, draft2, builtin2) = state.begin_save().unwrap();
        let res2 = appearance::save_checked(&paths2, &draft2, &expected2, builtin2, &motion).map_err(|e| e.message);
        assert!(state.finish_save(draft2.clone(), res2));
        assert_eq!(state.saved, Some(draft2));
        assert!(!state.has_unsaved_edits());
    }

    #[test]
    fn wallpaper_paths_resolve_in_checkout() {
        for wallpaper in Wallpaper::ALL {
            let path = wallpaper_path(wallpaper).unwrap_or_else(|| panic!("expected preview asset for {wallpaper:?}"));
            assert!(path.is_file(), "resolved path must exist: {}", path.display());
        }
    }
}
