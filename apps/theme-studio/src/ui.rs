// SPDX-License-Identifier: MIT
mod review;

use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_theme::{Appearance, Theme as Bundle, ThemeColors, ThemeStore, extract, images};
use crowbar_ui::{
    ButtonVariant, DraftGuard, FONT_MONO, FONT_UI, FocusPool, UiPalette, WindowControlFocus, action_button,
    bootstrap_component_app, confirm_bar, status_footer, watch_component_theme, window_controls,
};
use gpui::{actions, prelude::*, *};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};
use std::{path::PathBuf, sync::Arc};
actions!(studio, [Quit, Tab, BackTab, CancelClose]);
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
    Load(bool),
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
    RemoveBackground(usize),
}
struct Loaded {
    path: PathBuf,
    pixels: (u32, u32, Vec<u8>),
    candidates: Vec<u32>,
    append: bool,
}
struct Outcome {
    message: String,
    loaded: Option<Loaded>,
}
struct Studio {
    store: ThemeStore,
    themes: Vec<Bundle>,
    active: String,
    path: Entity<InputState>,
    name: Entity<InputState>,
    appearance: Appearance,
    candidates: Vec<u32>,
    colors: ThemeColors,
    chosen_accent: u32,
    backgrounds: Vec<PathBuf>,
    preview: Option<Arc<RenderImage>>,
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
        let (_, palette) = watch_component_theme(cx, |s, active, palette, cx| {
            s.active.clone_from(&active.theme_id);
            s.palette = palette;
            cx.notify();
        });
        let path = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Image path — PNG, JPEG, WebP, GIF, BMP or TIFF")
                .validate(|s, _| s.len() <= 4096)
        });
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Name your theme")
                .validate(|s, _| s.len() <= 80)
        });
        let name_subscription = cx.subscribe_in(&name, w, |s: &mut Self, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                s.draft.changed();
                cx.notify();
            }
        });
        let mut s = Self {
            draft: DraftGuard::default(),
            _name_subscription: name_subscription,
            store,
            themes: vec![],
            active: String::new(),
            path,
            name,
            appearance: Appearance::Dark,
            candidates: vec![],
            colors: extract::palette_from_accent(0x49d7e8, Appearance::Dark),
            chosen_accent: 0x49d7e8,
            backgrounds: vec![],
            preview: None,
            review: None,
            palette,
            message: "Load an image to create your own palette.".into(),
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
                    s.controls.handle(StudioControl::KeepEditing, cx).focus(w, cx);
                    cx.notify();
                    false
                }
            })
            .unwrap_or(true)
        });
        s.path.read(cx).focus_handle(cx).focus(w, cx);
        s.execute(Action::Refresh, w, cx);
        s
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
                    self.controls.handle(StudioControl::KeepEditing, cx).focus(w, cx);
                }
                cx.notify();
                return;
            }
            Action::KeepEditing => {
                self.draft.keep_editing();
                self.name.read(cx).focus_handle(cx).focus(w, cx);
                cx.notify();
                return;
            }
            Action::DiscardClose => {
                w.remove_window();
                return;
            }
            _ => (),
        }
        if self.busy {
            return;
        }
        match action {
            Action::Review => {
                if self.review.take().is_none() {
                    let draft = (!self.candidates.is_empty()).then(|| self.colors.clone());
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
                if !self.backgrounds.is_empty() {
                    self.draft.changed();
                }
                self.appearance = mode;
                self.colors = extract::palette_from_accent(self.chosen_accent, mode);
                cx.notify();
                return;
            }
            Action::Accent(color) => {
                self.draft.changed();
                self.chosen_accent = color;
                self.colors = extract::palette_from_accent(color, self.appearance);
                cx.notify();
                return;
            }
            Action::Remove(index) => {
                if index < self.backgrounds.len() {
                    self.backgrounds.remove(index);
                    self.draft.changed();
                }
                cx.notify();
                return;
            }
            Action::Delete(ref id) if self.confirm_delete.as_ref() != Some(id) => {
                self.confirm_delete = Some(id.clone());
                self.message = "Select Delete again to remove this theme and its copied backgrounds.".into();
                cx.notify();
                return;
            }
            _ => (),
        }
        let store = self.store.clone();
        let path = PathBuf::from(self.path.read(cx).value().as_str());
        let name = self.name.read(cx).value().to_string();
        if matches!(action, Action::Save) && name.trim().is_empty() {
            self.name.read(cx).focus_handle(cx).focus(w, cx);
            self.message = "Name your theme before saving.".into();
            self.error = true;
            cx.notify();
            return;
        }
        let colors = self.colors.clone();
        let mode = self.appearance;
        let backgrounds = self.backgrounds.clone();
        let saving_revision = matches!(action, Action::Save).then_some(self.draft.revision());
        self.busy = true;
        self.error = false;
        self.message = "Working…".into();
        self.confirm_delete = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = (|| -> Result<Outcome, String> {
                let mut loaded = None;
                let message = match action {
                    Action::Refresh => "Choose a theme, or create one from an image.".into(),
                    Action::Apply(id) => crowbaros_theme_studio::saved_message(
                        crowbaros_theme_studio::apply_theme(&store, &id, None),
                        |active| format!("Applied {}", active.theme_name),
                    )?,
                    Action::Delete(id) => crowbaros_theme_studio::saved_message(
                        appearance::delete_custom_theme(&AppearancePaths::from(&store), &id),
                        |()| "Theme deleted.".into(),
                    )?,
                    Action::Load(append) => {
                        if append && backgrounds.len() >= 16 {
                            return Err("A theme can hold up to 16 backgrounds.".into());
                        }
                        let pixels = images::load(&path)?;
                        let candidates = extract::dominant_colors(pixels.as_raw())?;
                        loaded = Some(Loaded {
                            path,
                            pixels: (pixels.width(), pixels.height(), pixels.into_raw()),
                            candidates,
                            append,
                        });
                        if append {
                            "Background added.".into()
                        } else {
                            "Choose an accent and name your theme.".into()
                        }
                    }
                    Action::Save => {
                        if backgrounds.is_empty() {
                            return Err("Load an image first.".into());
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
                Ok(Outcome { message, loaded })
            })();
            (
                result,
                store.list_themes().into_iter().take(128).collect::<Vec<_>>(),
                store.load_active().theme_id,
            )
        });
        cx.spawn(async move |entity, cx| {
            let (result, themes, active) = task.await;
            let _ = entity.update(cx, |s, cx| {
                s.busy = false;
                s.themes = themes;
                s.controls.retain(|key| match key {
                    StudioControl::ApplyTheme(id) | StudioControl::DeleteTheme(id) => {
                        s.themes.iter().any(|t| &t.id == id)
                    }
                    _ => true,
                });
                s.active = active;
                match result {
                    Ok(out) => {
                        if let Some(revision) = saving_revision {
                            s.draft.saved(revision);
                        }
                        s.message = out.message;
                        if let Some(loaded) = out.loaded {
                            s.draft.changed();
                            if !loaded.append {
                                s.backgrounds.clear();
                                s.candidates = loaded.candidates;
                                s.chosen_accent = s.candidates[0];
                                s.colors = extract::palette_from_accent(s.chosen_accent, s.appearance);
                                let (width, height, rgba) = loaded.pixels;
                                s.preview = crowbar_ui::render_image_from_rgba(width, height, rgba);
                            }
                            if !s.backgrounds.contains(&loaded.path) {
                                s.backgrounds.push(loaded.path);
                            }
                        }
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
        let enabled = spec.enabled && (!self.busy || matches!(spec.action, Action::Close));
        let focus = self.controls.handle(spec.key, cx);
        let entity = cx.entity().downgrade();
        let action = spec.action;
        action_button(
            spec.id,
            &focus,
            spec.label,
            self.palette,
            w,
            if spec.primary {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            },
            enabled,
            move |w, cx| {
                let _ = entity.update(cx, |s, cx| s.execute(action.clone(), w, cx));
            },
        )
    }
}
struct ControlSpec {
    id: ElementId,
    key: StudioControl,
    label: SharedString,
    action: Action,
    enabled: bool,
    primary: bool,
}
impl ControlSpec {
    fn new(id: impl Into<ElementId>, key: StudioControl, label: impl Into<SharedString>, action: Action) -> Self {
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
impl Studio {
    fn editor(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let c = self.colors.clone();
        let themes = self.themes.clone();
        let candidates = self.candidates.clone();
        let bg_paths = self.backgrounds.clone();
        let mut library = div()
            .id("themes")
            .w(px(250.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(18.))
            .bg(rgb(p.surface))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Installed themes"),
            );
        for (i, theme) in themes.iter().enumerate() {
            let active = theme.id == self.active;
            let apply_btn = self.control(
                ControlSpec::new(
                    ("theme-apply", i),
                    StudioControl::ApplyTheme(theme.id.clone()),
                    theme.name.clone(),
                    Action::Apply(theme.id.clone()),
                )
                .primary(active),
                w,
                cx,
            );
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .py(px(8.))
                .border_b_1()
                .border_color(rgb(p.line))
                .child(apply_btn)
                .child(swatches(&theme.colors))
                .child(div().text_size(px(11.)).text_color(rgb(p.muted)).child(if active {
                    "Active theme".into()
                } else {
                    format!("{} backgrounds", theme.backgrounds.len())
                }));
            if !theme.builtin {
                let delete_label = if self.confirm_delete.as_ref() == Some(&theme.id) {
                    "Confirm delete"
                } else {
                    "Delete"
                };
                row = row.child(self.control(
                    ControlSpec::new(
                        ("theme-delete", i),
                        StudioControl::DeleteTheme(theme.id.clone()),
                        delete_label,
                        Action::Delete(theme.id.clone()),
                    ),
                    w,
                    cx,
                ));
            }
            library = library.child(row);
        }
        let mut accents = div().flex().flex_wrap().gap(px(8.));
        for (i, color) in candidates.into_iter().enumerate() {
            accents = accents.child(
                self.control(
                    ControlSpec::new(
                        ("accent", i),
                        StudioControl::Accent(color),
                        crowbar_theme::hex(color),
                        Action::Accent(color),
                    )
                    .primary(color == self.chosen_accent),
                    w,
                    cx,
                )
                .gap(px(8.))
                .font_family(FONT_MONO)
                .child(div().size(px(14.)).rounded(px(3.)).bg(rgb(color))),
            );
        }
        let mut backgrounds = div().flex().flex_col().gap(px(6.));
        for (i, path) in bg_paths.iter().enumerate() {
            let remove_btn = self.control(
                ControlSpec::new(
                    ("remove-bg", i),
                    StudioControl::RemoveBackground(i),
                    "Remove",
                    Action::Remove(i),
                ),
                w,
                cx,
            );
            backgrounds = backgrounds.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(path.file_name().unwrap_or_default().to_string_lossy().into_owned()),
                    )
                    .child(remove_btn),
            );
        }
        let preview = div()
            .flex_shrink_0()
            .h(px(144.))
            .w_full()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(rgb(c.canvas))
            .when_some(self.preview.clone(), |d, img_data| {
                d.child(img(img_data).size_full().object_fit(ObjectFit::Cover))
            })
            .when(self.preview.is_none(), |d| {
                d.flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(c.muted))
                    .child("Your image becomes your palette")
            });
        let extract_btn = self.control(
            ControlSpec::new(
                "extract-colors",
                StudioControl::Extract,
                "Extract colors",
                Action::Load(false),
            )
            .primary(true),
            w,
            cx,
        );
        let add_bg_btn = self.control(
            ControlSpec::new(
                "add-background",
                StudioControl::AddBackground,
                "Add background",
                Action::Load(true),
            )
            .enabled(self.preview.is_some()),
            w,
            cx,
        );
        let dark_btn = self.control(
            ControlSpec::new(
                "mode-dark",
                StudioControl::Mode(Appearance::Dark),
                "Dark",
                Action::Mode(Appearance::Dark),
            )
            .primary(self.appearance == Appearance::Dark),
            w,
            cx,
        );
        let light_btn = self.control(
            ControlSpec::new(
                "mode-light",
                StudioControl::Mode(Appearance::Light),
                "Light",
                Action::Mode(Appearance::Light),
            )
            .primary(self.appearance == Appearance::Light),
            w,
            cx,
        );
        let editor_content = div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Create a theme"),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Start with an image. Choose its colors. Make the desktop yours."),
            )
            .child(preview)
            .child(crowbar_ui::component_input(&self.path, w, cx))
            .child(div().flex().gap(px(8.)).child(extract_btn).child(add_bg_btn))
            .child(div().flex().gap(px(8.)).child(dark_btn).child(light_btn))
            .child(accents)
            .child(
                div()
                    .p(px(16.))
                    .rounded(px(10.))
                    .bg(rgb(c.surface))
                    .text_color(rgb(c.text))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("A readable palette, in every shade"),
                    )
                    .child(
                        div()
                            .text_color(rgb(c.muted))
                            .child("Text and accent labels meet WCAG AA contrast."),
                    )
                    .child(swatches(&c)),
            )
            .child(crowbar_ui::component_input(&self.name, w, cx))
            .child(backgrounds);
        let editor = div()
            .id("editor")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .child(editor_content);
        let footer = if self.draft.confirming_close {
            let keep_btn = self.control(
                ControlSpec::new(
                    "keep-editing",
                    StudioControl::KeepEditing,
                    "Keep editing",
                    Action::KeepEditing,
                )
                .primary(true),
                w,
                cx,
            );
            let discard_btn = self.control(
                ControlSpec::new(
                    "discard-close",
                    StudioControl::DiscardClose,
                    "Discard & close",
                    Action::DiscardClose,
                ),
                w,
                cx,
            );
            confirm_bar("Discard this unsaved theme?", p, keep_btn, discard_btn)
        } else {
            let save_btn = self.control(
                ControlSpec::new("save-apply", StudioControl::Save, "Save & apply", Action::Save)
                    .enabled(!self.backgrounds.is_empty())
                    .primary(true),
                w,
                cx,
            );
            status_footer(self.message.clone(), p)
                .when(self.error, |d| d.text_color(rgb(p.danger)))
                .child(save_btn)
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(library).child(editor))
            .child(footer)
    }
}

impl Render for Studio {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let reviewing = self.review.is_some();
        let toggle = ControlSpec::new(
            "review-scenes",
            StudioControl::Review,
            if reviewing { "Back to editor" } else { "Review scenes" },
            Action::Review,
        )
        .enabled(!self.draft.confirming_close);
        let mut toolbar = div().flex().gap_2().child(self.control(toggle, w, cx).h(px(30.)));
        if reviewing {
            for (id, title, forward) in [
                ("previous-theme", "Previous theme", false),
                ("next-theme", "Next theme", true),
            ] {
                let step = ControlSpec::new(id, StudioControl::StepTheme(forward), title, Action::StepTheme(forward));
                toolbar = toolbar.child(self.control(step, w, cx).h(px(30.)));
            }
        } else {
            let refresh = ControlSpec::new(
                "refresh-themes",
                StudioControl::Refresh,
                "Refresh themes",
                Action::Refresh,
            );
            toolbar = toolbar.child(self.control(refresh, w, cx).h(px(30.)));
        }
        let (title, content) = if let Some(sheet) = &self.review {
            (sheet.title(), sheet.content(w).into_any_element())
        } else {
            ("Theme Studio".into(), self.editor(w, cx).into_any_element())
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font_family(FONT_UI)
            .text_size(px(13.))
            .key_context("ThemeStudio")
            .track_focus(&self.focus)
            .on_action(cx.listener(|s, _: &Quit, w, cx| s.execute(Action::Close, w, cx)))
            .on_action(cx.listener(|s, _: &CancelClose, w, cx| {
                if s.draft.confirming_close {
                    s.execute(Action::KeepEditing, w, cx);
                } else if s.review.is_some() {
                    s.execute(Action::Review, w, cx);
                }
            }))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.modified()
                    && let Some(sheet) = &mut s.review
                    && sheet.key(&event.keystroke.key)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_, _: &Tab, w, cx| w.focus_next(cx)))
            .on_action(cx.listener(|_, _: &BackTab, w, cx| w.focus_prev(cx)))
            .child(
                crowbar_ui::titlebar(
                    title,
                    window_controls(p, w, {
                        let entity = cx.weak_entity();
                        move |w, cx| {
                            let _ = entity.update(cx, |s, cx| s.execute(Action::Close, w, cx));
                        }
                    })
                    .focus(&self.window_controls_focus),
                    p,
                )
                .trailing(toolbar),
            )
            .child(content)
    }
}
fn swatches(c: &ThemeColors) -> Div {
    div().flex().gap(px(5.)).children(
        [c.canvas, c.surface, c.text, c.accent, c.danger, c.success]
            .into_iter()
            .map(|color| div().w(px(24.)).h(px(14.)).rounded(px(3.)).bg(rgb(color))),
    )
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
        .run(move |cx| {
            bootstrap_component_app(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-q", Quit, Some("ThemeStudio")),
                KeyBinding::new("escape", CancelClose, Some("ThemeStudio")),
                KeyBinding::new("tab", Tab, Some("ThemeStudio")),
                KeyBinding::new("shift-tab", BackTab, Some("ThemeStudio")),
            ]);
            let bounds = Bounds::centered(None, size(px(1000.), px(850.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(820.), px(660.))),
                    app_id: Some("com.crowbaros.ThemeStudio".into()),
                    ..Default::default()
                },
                move |w, cx| {
                    let studio = cx.new(|cx| Studio::new(store, w, cx));
                    cx.new(|cx| Root::new(studio, w, cx))
                },
            )
            .expect("open Theme Studio window");
        });
    std::process::ExitCode::SUCCESS
}
