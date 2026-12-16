// SPDX-License-Identifier: MIT
mod artwork;
mod editor;
mod review;
#[cfg(test)]
mod tests;

use artwork::{Artwork, Pick};
use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_theme::{Appearance, Theme as Bundle, ThemeColors, ThemeStore, extract};
use crowbar_ui::{
    ButtonLabel, ButtonVariant, DraftGuard, FocusPool, UiPalette, WindowControlFocus, action_button,
    bootstrap_component_app, watch_component_theme,
};
use gpui::{actions, prelude::*, *};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};

actions!(
    studio,
    [
        Quit,
        Tab,
        BackTab,
        CancelClose,
        ChooseImage,
        AddImage,
        SaveTheme,
        ToggleMode,
        RefreshThemes
    ]
);
#[derive(Clone)]
enum Action {
    Close,
    KeepEditing,
    DiscardClose,
    Refresh,
    Review,
    StepTheme(bool),
    Apply(String),
    Delete(String),
    Choose(Pick),
    Show(usize),
    CancelDelete,
    Save,
    Mode(Appearance),
    Accent(u32),
    Remove(usize),
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum StudioControl {
    Extract,
    AddBackground,
    Mode(Appearance),
    Refresh,
    Review,
    StepTheme(bool),
    Save,
    KeepEditing,
    DiscardClose,
    Accent(u32),
    ApplyTheme(String),
    DeleteTheme(String),
    RemoveBackground,
    Wallpaper(usize),
    CancelDelete,
    ConfirmDelete,
}
struct Studio {
    store: ThemeStore,
    themes: Vec<Bundle>,
    active: String,
    studio_mode: bool,
    library_scroll: ScrollHandle,
    library_view: Option<(Pixels, bool)>,
    artwork_scroll: ScrollHandle,
    library_index: usize,
    name: Entity<InputState>,
    appearance: Appearance,
    candidates: Vec<u32>,
    colors: ThemeColors,
    chosen_accent: u32,
    backgrounds: Vec<Artwork>,
    selected: usize,
    review: Option<review::Sheet>,
    palette: UiPalette,
    message: String,
    error: bool,
    busy: bool,
    confirm_delete: Option<String>,
    focus: FocusHandle,
    window_controls_focus: WindowControlFocus,
    controls: FocusPool<StudioControl>,
    draft: DraftGuard,
    _name_subscription: Subscription,
}
impl Studio {
    fn new(store: ThemeStore, w: &mut Window, cx: &mut Context<Self>) -> Self {
        w.set_window_title("Theme Studio");
        let (active, palette) = watch_component_theme(cx, |s, active, palette, cx| {
            if s.active != active.theme_id {
                s.active.clone_from(&active.theme_id);
                s.reveal_active();
            }
            s.studio_mode = active.studio;
            s.palette = palette;
            cx.notify();
        });
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Name your theme")
                .validate(|s, _| s.len() <= 80)
        });
        let name_subscription = cx.subscribe_in(&name, w, |s: &mut Self, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                s.edit_draft();
                cx.notify();
            }
        });
        let mut s = Self {
            draft: DraftGuard::default(),
            _name_subscription: name_subscription,
            store,
            themes: vec![],
            active: active.theme_id,
            studio_mode: active.studio,
            library_scroll: ScrollHandle::new(),
            library_view: None,
            artwork_scroll: ScrollHandle::new(),
            library_index: 0,
            name,
            appearance: Appearance::Dark,
            candidates: vec![],
            colors: extract::palette_from_accent(0x49d7e8, Appearance::Dark),
            chosen_accent: 0x49d7e8,
            backgrounds: vec![],
            selected: 0,
            review: None,
            palette,
            message: String::new(),
            error: false,
            busy: false,
            confirm_delete: None,
            focus: cx.focus_handle(),
            window_controls_focus: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
        };
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |s, cx| {
                if s.busy {
                    return false;
                }
                if s.draft.request_close() {
                    true
                } else {
                    s.review = None;
                    s.confirm_delete = None;
                    s.controls.handle(StudioControl::KeepEditing, cx).focus(w, cx);
                    cx.notify();
                    false
                }
            })
            .unwrap_or(true)
        });
        s.controls.handle(StudioControl::Extract, cx).focus(w, cx);
        s.execute(Action::Refresh, w, cx);
        s
    }
    fn edit_draft(&mut self) {
        self.draft.changed();
        if !self.busy {
            self.message.clear();
            self.error = false;
        }
    }
    fn preview_palette(&self) -> UiPalette {
        let preferences = crowbar_theme::preferences::AppearancePreferences {
            studio: self.studio_mode,
            high_contrast: self.palette.contrast == crowbar_theme::accessibility::ContrastMode::High,
            ..Default::default()
        };
        UiPalette::from_display(&preferences.display_colors(self.appearance, &self.colors, Default::default()))
    }

    fn reveal_active(&mut self) {
        self.library_index = self
            .themes
            .iter()
            .position(|theme| theme.id == self.active)
            .unwrap_or(0);
        self.library_scroll
            .scroll_to_top_of_item(self.library_index.saturating_sub(2));
    }
    fn focus_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.backgrounds.is_empty() {
            self.controls.handle(StudioControl::Extract, cx).focus(w, cx);
        } else {
            self.name.read(cx).focus_handle(cx).focus(w, cx);
        }
    }
    fn execute(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Close => {
                if self.busy {
                    self.message = "Wait for the current operation to finish before closing.".into();
                } else if self.draft.request_close() {
                    w.remove_window();
                    return;
                } else {
                    self.review = None;
                    self.confirm_delete = None;
                    self.controls.handle(StudioControl::KeepEditing, cx).focus(w, cx);
                }
                cx.notify();
                return;
            }
            Action::KeepEditing => {
                self.draft.keep_editing();
                self.focus_editor(w, cx);
                cx.notify();
                return;
            }
            Action::DiscardClose => {
                w.remove_window();
                return;
            }
            _ => (),
        }
        if self.busy || self.draft.confirming_close {
            return;
        }
        if self.review.is_some() && !matches!(action, Action::Review | Action::StepTheme(_)) {
            return;
        }
        if self.confirm_delete.is_some() && !matches!(action, Action::CancelDelete | Action::Delete(_)) {
            return;
        }
        match action {
            Action::Choose(kind) => {
                self.choose(kind, w, cx);
                return;
            }
            Action::Show(index) => {
                if index < self.backgrounds.len() && index != self.selected {
                    self.selected = index;
                    self.draft.changed();
                    self.message = "This picture will be the first wallpaper.".into();
                    self.error = false;
                    self.artwork_scroll.scroll_to_item(index);
                    cx.notify();
                }
                return;
            }
            Action::CancelDelete => {
                if let Some(id) = self.confirm_delete.take() {
                    self.controls.handle(StudioControl::DeleteTheme(id), cx).focus(w, cx);
                }
                cx.notify();
                return;
            }
            Action::Review => {
                if self.review.take().is_none() {
                    let draft = (!self.candidates.is_empty()).then(|| (self.appearance, self.colors.clone()));
                    self.review = Some(review::Sheet::new(draft));
                }
                self.controls.handle(StudioControl::Review, cx).focus(w, cx);
                cx.notify();
                return;
            }
            Action::StepTheme(forward) => {
                if let Some(sheet) = &mut self.review {
                    sheet.step(forward);
                    cx.notify();
                }
                return;
            }
            Action::Mode(mode) => {
                if self.backgrounds.is_empty() || self.appearance == mode {
                    return;
                }
                self.edit_draft();
                self.appearance = mode;
                self.colors = extract::palette_from_accent(self.chosen_accent, mode);
                cx.notify();
                return;
            }
            Action::Accent(color) => {
                if self.chosen_accent == color {
                    return;
                }
                self.edit_draft();
                self.chosen_accent = color;
                self.colors = extract::palette_from_accent(color, self.appearance);
                cx.notify();
                return;
            }
            Action::Remove(index) => {
                if index < self.backgrounds.len() && self.backgrounds.len() > 1 {
                    let removed = self.backgrounds.remove(index);
                    let _ = w.drop_image(removed.preview);
                    self.selected = index.min(self.backgrounds.len() - 1);
                    self.update_title(w);
                    self.artwork_scroll.scroll_to_item(self.selected);
                    self.controls
                        .handle(StudioControl::Wallpaper(self.selected), cx)
                        .focus(w, cx);
                    self.message = "Wallpaper removed. The palette stays the same.".into();
                    self.error = false;
                    self.draft.changed();
                }
                cx.notify();
                return;
            }
            Action::Delete(ref id) if self.confirm_delete.as_ref() != Some(id) => {
                if let Some(i) = self.themes.iter().position(|t| &t.id == id) {
                    self.library_index = i;
                }
                self.confirm_delete = Some(id.clone());
                self.controls.handle(StudioControl::CancelDelete, cx).focus(w, cx);
                cx.notify();
                return;
            }
            _ => (),
        }
        let store = self.store.clone();
        let name = self.name.read(cx).value().to_string();
        if matches!(action, Action::Save) && (self.backgrounds.is_empty() || !self.draft.is_dirty()) {
            self.focus_editor(w, cx);
            return;
        }
        if matches!(action, Action::Save) && name.trim().is_empty() {
            self.name.read(cx).focus_handle(cx).focus(w, cx);
            self.message = "Name your theme before saving.".into();
            self.error = true;
            cx.notify();
            return;
        }
        let colors = self.colors.clone();
        let mode = self.appearance;
        let mut sources = self
            .backgrounds
            .iter()
            .map(|item| item.file.clone())
            .collect::<Vec<_>>();
        if self.selected > 0 {
            sources[..=self.selected].rotate_right(1);
        }
        let saving_revision = matches!(action, Action::Save).then_some(self.draft.revision());
        self.busy = true;
        self.error = false;
        self.message = "Working…".into();
        self.confirm_delete = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = (|| -> Result<String, String> {
                let message = match action {
                    Action::Refresh => String::new(),
                    Action::Apply(id) => crowbaros_theme_studio::saved_message(
                        crowbaros_theme_studio::apply_theme(&store, &id, None),
                        |active| format!("Applied {}", active.theme_name),
                    )?,
                    Action::Delete(id) => crowbaros_theme_studio::saved_message(
                        appearance::delete_custom_theme(&AppearancePaths::from(&store), &id),
                        |()| "Theme deleted.".into(),
                    )?,
                    Action::Save => {
                        let mut backgrounds = Vec::with_capacity(sources.len());
                        for source in sources {
                            source
                                .verify()
                                .map_err(|_| "A picture changed. Choose it again before saving.")?;
                            backgrounds.push(source.path().to_path_buf());
                        }
                        let theme = appearance::save_custom_theme(
                            &AppearancePaths::from(&store),
                            &name,
                            colors,
                            mode,
                            &backgrounds,
                            true,
                        );
                        crowbaros_theme_studio::saved_message(theme, |theme| {
                            format!("Saved and applied {}", theme.name)
                        })?
                    }
                    _ => unreachable!(),
                };
                Ok(message)
            })();
            (result, store.list_themes().into_iter().take(128).collect::<Vec<_>>())
        });
        cx.spawn_in(w, async move |entity, cx| {
            let (result, themes) = task.await;
            let _ = entity.update_in(cx, |s, w, cx| {
                s.busy = false;
                let first_load = s.themes.is_empty();
                s.themes = themes;
                if first_load || saving_revision.is_some() || s.library_index >= s.themes.len() {
                    s.reveal_active();
                }
                if !s.focus.contains_focused(w, cx) {
                    s.focus_editor(w, cx);
                }
                s.controls.retain(|key| match key {
                    StudioControl::ApplyTheme(id) | StudioControl::DeleteTheme(id) => {
                        s.themes.iter().any(|t| &t.id == id)
                    }
                    StudioControl::Accent(color) => s.candidates.contains(color),
                    _ => true,
                });
                match result {
                    Ok(mut message) => {
                        if let Some(revision) = saving_revision {
                            s.draft.saved(revision);
                            if s.draft.is_dirty() {
                                message.push_str(". Further edits are unsaved.");
                            }
                        }
                        s.message = message;
                    }
                    Err(error) => {
                        s.message = error;
                        s.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn control(&mut self, spec: ControlSpec, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let enabled = spec.enabled
            && !self.busy
            && match spec.key {
                StudioControl::KeepEditing | StudioControl::DiscardClose => self.draft.confirming_close,
                StudioControl::CancelDelete | StudioControl::ConfirmDelete => self.confirm_delete.is_some(),
                _ => !self.draft.confirming_close && self.confirm_delete.is_none(),
            };
        let danger = matches!(spec.key, StudioControl::ConfirmDelete | StudioControl::DiscardClose);
        let focus = self.controls.handle(spec.key, cx).tab_stop(enabled);
        let entity = cx.entity().downgrade();
        let action = spec.action;
        action_button(
            spec.id,
            &focus,
            spec.label,
            self.palette,
            w,
            if danger {
                ButtonVariant::Danger
            } else if spec.primary {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Ghost
            },
            enabled,
            move |w, cx| {
                let _ = entity.update(cx, |s, cx| s.execute(action.clone(), w, cx));
            },
        )
        .h(px(32.))
        .px_3()
        .rounded(px(7.))
        .whitespace_nowrap()
        .flex_shrink_0()
    }
}
struct ControlSpec {
    id: ElementId,
    key: StudioControl,
    label: ButtonLabel,
    action: Action,
    enabled: bool,
    primary: bool,
}
impl ControlSpec {
    fn new(id: impl Into<ElementId>, key: StudioControl, label: impl Into<ButtonLabel>, action: Action) -> Self {
        Self {
            id: id.into(),
            key,
            label: label.into(),
            action,
            enabled: true,
            primary: false,
        }
    }
    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }
}
pub(crate) fn run() -> std::process::ExitCode {
    let store = match ThemeStore::for_user() {
        Ok(store) => store,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            init(cx);
            let bounds = Bounds::centered(None, size(px(1000.), px(710.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(780.), px(520.))),
                    app_id: Some("com.crowbaros.ThemeStudio".into()),
                    ..Default::default()
                },
                move |w, cx| {
                    let studio = cx.new(|cx| Studio::new(store, w, cx));
                    cx.new(|cx| Root::new(studio, w, cx))
                },
            )
            .expect("open Theme Studio window");
        }));
    std::process::ExitCode::SUCCESS
}

fn init(cx: &mut App) {
    bootstrap_component_app(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, Some("ThemeStudio")),
        KeyBinding::new("ctrl-o", ChooseImage, Some("ThemeStudio")),
        KeyBinding::new("ctrl-shift-o", AddImage, Some("ThemeStudio")),
        KeyBinding::new("ctrl-s", SaveTheme, Some("ThemeStudio")),
        KeyBinding::new("ctrl-l", ToggleMode, Some("ThemeStudio")),
        KeyBinding::new("ctrl-r", RefreshThemes, Some("ThemeStudio")),
        KeyBinding::new("escape", CancelClose, Some("ThemeStudio")),
        KeyBinding::new("tab", Tab, Some("ThemeStudio")),
        KeyBinding::new("shift-tab", BackTab, Some("ThemeStudio")),
    ]);
}
