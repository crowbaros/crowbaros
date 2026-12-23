// SPDX-License-Identifier: MIT
mod appearance;
mod document;
mod files;
mod spelling;
#[cfg(test)]
mod tree_tests;
use crowbar_fs::FileTarget;
use crowbar_ui::crowbar_theme::applications::Application;
use crowbar_ui::spelling::{EditMenu, MenuHost, close_menu_on_shortcuts, menu_keys};
use crowbar_ui::{
    ButtonVariant, UiPalette, WindowControlFocus, action_button, bootstrap_component_app, prompt_bar, titlebar,
    watch_user_palette, window_controls,
};
use files::FileWork;
use gpui::{
    Action, App, Bounds, Context, Entity, EntityInputHandler, FocusHandle, Focusable, KeyBinding, KeyContext,
    MouseButton, MouseDownEvent, Pixels, Point, Role, ScrollHandle, Subscription, Window, WindowBounds, WindowOptions,
    actions, div, prelude::*, px, rgb, size,
};
use gpui_component::{
    Root, Rope, RopeExt,
    input::{EditorState, GutterStyle, InputEvent, InputState, Position, Redo},
    text::TextView,
};
use std::path::{Path, PathBuf};

actions!(
    editor,
    [
        New,
        Open,
        Save,
        SaveAs,
        AskAgent,
        OpenMenu,
        Close,
        Quit,
        NextTab,
        PreviousTab,
        Replace,
        GoTo,
        Preview,
        LineNumbers,
        SoftWrap,
        CycleDiscard,
        Dismiss,
        Confirm
    ]
);

struct Tab {
    target: Option<FileTarget>,
    buffer: Entity<EditorState>,
    saved: Rope,
    preview: bool,
    ignored: crowbar_spelling::IgnoredWords,
    marks: Option<gpui_component::input::TextDecorationCollection>,
    idle: Option<(usize, spelling::Worker)>,
    _events: Subscription,
}

impl Tab {
    fn path(&self) -> Option<&Path> {
        self.target.as_ref().map(FileTarget::path)
    }

    fn name(&self) -> String {
        self.path().and_then(Path::file_name).map_or_else(
            || "Untitled".into(),
            |name| {
                let name = name.to_string_lossy();
                if name.trim().is_empty() {
                    "File with a blank name".into()
                } else {
                    name.into_owned()
                }
            },
        )
    }

    fn dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).text() != &self.saved
    }
}

#[derive(Clone, Debug)]
enum Prompt {
    Line,
    FindForReplace,
    Replacement(String),
    Discard { quit: bool },
}

impl Prompt {
    fn label(&self) -> &'static str {
        match self {
            Self::Line => "Go to line",
            Self::FindForReplace => "Find text to replace",
            Self::Replacement(_) => "Replace with",
            Self::Discard { .. } => "Discard unsaved changes?",
        }
    }
    fn confirmation(&self) -> bool {
        matches!(self, Self::Discard { .. })
    }
}

struct Editor {
    tabs: Vec<Tab>,
    active: usize,
    tab_scroll: ScrollHandle,
    prompt: Option<Prompt>,
    working: Option<FileWork>,
    field: Entity<InputState>,
    focus: FocusHandle,
    cancel_discard: FocusHandle,
    confirm_discard: FocusHandle,
    window_controls_focus: WindowControlFocus,
    message: String,
    notice: Option<String>,
    palette: UiPalette,
    numbers: bool,
    wrap: bool,
    writing: Option<spelling::Writing>,
    preview_menu: Option<EditMenu>,
}

impl Editor {
    fn new(paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| InputState::new(w, cx));
        let palette = watch_user_palette(cx, |this, palette, cx| {
            this.palette = palette;
            appearance::apply(palette, cx);
            this.paint_spelling(cx);
            cx.notify();
        });
        appearance::apply(palette, cx);
        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            tab_scroll: ScrollHandle::new(),
            prompt: None,
            working: None,
            field,
            focus: cx.focus_handle(),
            cancel_discard: cx.focus_handle().tab_stop(true),
            confirm_discard: cx.focus_handle().tab_stop(true),
            window_controls_focus: WindowControlFocus::new(cx),
            message: String::new(),
            notice: None,
            palette,
            numbers: true,
            wrap: true,
            writing: None,
            preview_menu: None,
        };
        crowbar_ui::spelling::Dictionary::observe(cx, Editor::start_spelling);
        close_menu_on_shortcuts(OpenMenu, cx);
        this.add(None, String::new(), w, cx);
        if !paths.is_empty() {
            this.load(paths, w, cx);
        }
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |this, cx| {
                if this.working == Some(FileWork::Writing) {
                    false
                } else if this.tabs.iter().any(|t| t.dirty(cx)) {
                    this.request_close(true, w, cx);
                    false
                } else {
                    true
                }
            })
            .unwrap_or(true)
        });
        this
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    fn quote(&self, cx: &App) -> Result<crowbar_ui::quote::QuoteRequest, String> {
        let tab = self.tab();
        let input = tab.buffer.read(cx);
        let selection = (!tab.preview).then(|| (input.text(), input.selected_range()));
        crowbar_ui::quote::document("com.crowbaros.Editor", tab.path(), selection, None)
    }

    fn ask_agent(&mut self, _: &AskAgent, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() || self.working.is_some() {
            return;
        }
        let quote = self.quote(cx);
        self.focus_buffer(window, cx);
        crowbar_ui::quote::open(quote, cx, |editor, error| editor.message = error);
    }

    fn open_menu(&mut self, _: &OpenMenu, w: &mut Window, cx: &mut Context<Self>) {
        if self.tab().preview {
            let middle = Bounds::new(Point::default(), w.viewport_size()).center();
            self.open_preview_menu(middle, w, cx);
        } else {
            self.open_document_menu(w, cx);
        }
    }

    fn open_preview_menu(&mut self, anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        self.focus_buffer(w, cx);
        self.preview_menu = Some(EditMenu::of_commands("Preview", anchor, self.menu_commands(), cx));
        cx.notify();
    }

    fn focus_buffer(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.tab().preview {
            self.focus.focus(w, cx);
        } else {
            self.tab().buffer.read(cx).focus_handle(cx).focus(w, cx);
        }
    }
    fn add(&mut self, target: Option<FileTarget>, text: String, w: &mut Window, cx: &mut Context<Self>) {
        let buffer = cx.new(|cx| {
            // Folding, bracket closing, and smart indent are newer defaults; keep them off.
            EditorState::new(w, cx)
                .language(document::language(target.as_ref().map(FileTarget::path)))
                .line_number(self.numbers)
                .soft_wrap(self.wrap)
                .searchable(true)
                .folding(false)
                .auto_close(false)
                .smart_indent(false)
                .default_value(text)
        });
        let saved = buffer.read(cx).text().clone();
        let events = cx.subscribe(&buffer, |s, changed, event, cx| {
            if matches!(event, InputEvent::Blur) && s.tab().buffer == changed {
                s.leave_word(cx);
            }
            if matches!(event, InputEvent::Change) {
                if changed != s.tab().buffer
                    && let Some(tab) = s.tabs.iter_mut().find(|t| t.buffer == changed)
                {
                    tab.idle = None;
                }
                if s.working.is_none() && s.tab().buffer == changed {
                    s.notice = None;
                }
                cx.notify();
            }
        });
        self.tabs.push(Tab {
            target,
            buffer,
            saved,
            preview: false,
            ignored: crowbar_spelling::IgnoredWords::default(),
            marks: None,
            idle: None,
            _events: events,
        });
        self.select(self.tabs.len() - 1, w, cx);
    }
    fn select(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.tab_scroll.scroll_to_item(index);
        self.notice = None;
        if self.working.is_none() {
            self.message.clear();
        }
        self.prompt = None;
        self.start_spelling(cx);
        self.focus_buffer(w, cx);
        cx.notify();
    }
    fn ask(&mut self, prompt: Prompt, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_word(cx);
        if prompt.confirmation() {
            self.cancel_discard.focus(w, cx);
        } else {
            self.field.update(cx, |input, cx| {
                input.set_value("", w, cx);
                input.focus(w, cx);
            });
        }
        self.prompt = Some(prompt);
        self.notice = None;
        self.message.clear();
        cx.notify();
    }
    fn request_close(&mut self, quit: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        let dirty = if quit {
            self.tabs.iter().position(|t| t.dirty(cx))
        } else {
            self.tab().dirty(cx).then_some(self.active)
        };
        if let Some(i) = dirty {
            if self.active != i {
                self.select(i, w, cx);
            }
            self.ask(Prompt::Discard { quit }, w, cx);
        } else if quit {
            w.remove_window();
        } else {
            self.remove(w, cx);
        }
    }
    fn remove(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            w.remove_window();
        } else {
            self.tabs.remove(self.active);
            self.select(self.active.min(self.tabs.len() - 1), w, cx);
        }
    }
    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.clone() else { return };
        let value = self.field.read(cx).value().to_string();
        match prompt {
            Prompt::Discard { quit } => {
                if self.tabs.len() == 1 {
                    w.remove_window();
                    return;
                }
                self.remove(w, cx);
                if quit {
                    self.request_close(true, w, cx);
                }
            }
            Prompt::Line => {
                let count = self.tab().buffer.read(cx).text().lines_len();
                if let Some(line) = value.parse::<u32>().ok().filter(|&n| n > 0 && n as usize <= count) {
                    if self.tab().preview {
                        self.tabs[self.active].preview = false;
                        self.start_spelling(cx);
                    }
                    self.tab().buffer.update(cx, |input, cx| {
                        input.set_cursor_position(Position::new(line - 1, 0), w, cx);
                    });
                    self.prompt = None;
                    self.message.clear();
                    self.focus_buffer(w, cx);
                } else {
                    self.message = format!("Enter a line from 1 to {count}");
                }
            }
            Prompt::FindForReplace => {
                if !value.is_empty() {
                    self.ask(Prompt::Replacement(value), w, cx);
                }
            }
            Prompt::Replacement(query) => {
                let found = self.tab().buffer.update(cx, |input, cx| {
                    let text = input.value();
                    let Some(range) = document::next_match(&text, &query, input.cursor()) else {
                        return false;
                    };
                    input.set_disabled(false, cx);
                    input.replace_text_in_range(Some(range), &value, w, cx);
                    true
                });
                cx.defer_in(w, move |s, _, cx| {
                    s.notice = Some(if found { "Replaced one match" } else { "No match" }.into());
                    cx.notify();
                });
                self.prompt = None;
                self.focus_buffer(w, cx);
            }
        }
        cx.notify();
    }
}

fn control(label: &'static str, action: impl Action, enabled: bool, p: UiPalette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .aria_disabled(!enabled)
        .h(p.grow(29.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded_md()
        .text_size(p.interface.px(13.))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(p.surface_elevated)))
                .on_click(move |_, w, cx| w.dispatch_action(action.boxed_clone(), cx))
        })
        .child(label)
}

impl Render for Editor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let commands = self.menu_commands();
        if let Some(menu) = self.edit_menu() {
            menu.follow(commands);
        }
        let mut keys = KeyContext::default();
        keys.add(if self.prompt.is_some() {
            "EditorPrompt"
        } else if self.working.is_some() {
            "EditorBusy"
        } else {
            "Editor"
        });
        let mut view = div()
            .size_full()
            .flex()
            .flex_col()
            .font(p.interface.font())
            .text_size(p.interface.px(14.))
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .track_focus(&self.focus)
            .when(self.preview_menu.is_some(), |view| {
                keys.add("WritingMenu");
                menu_keys(view, cx)
            })
            .key_context(keys)
            .on_action(cx.listener(Self::ask_agent))
            .on_action(cx.listener(Self::open_menu))
            .on_action(cx.listener(|s, _: &New, w, cx| s.add(None, String::new(), w, cx)))
            .on_action(cx.listener(|s, _: &Open, w, cx| s.choose_open(w, cx)))
            .on_action(cx.listener(|s, _: &SaveAs, w, cx| s.choose_save(w, cx)))
            .on_action(cx.listener(|s, _: &Save, w, cx| {
                if let Some(target) = s.tab().target.clone() {
                    s.write(target, w, cx);
                } else {
                    s.choose_save(w, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &Close, w, cx| s.request_close(false, w, cx)))
            .on_action(cx.listener(|s, _: &Quit, w, cx| s.request_close(true, w, cx)))
            .on_action(cx.listener(|s, _: &NextTab, w, cx| s.select((s.active + 1) % s.tabs.len(), w, cx)))
            .on_action(
                cx.listener(|s, _: &PreviousTab, w, cx| s.select((s.active + s.tabs.len() - 1) % s.tabs.len(), w, cx)),
            )
            .on_action(cx.listener(|s, _: &Replace, w, cx| s.ask(Prompt::FindForReplace, w, cx)))
            .on_action(cx.listener(|s, _: &GoTo, w, cx| s.ask(Prompt::Line, w, cx)))
            .on_action(cx.listener(|s, _: &Preview, w, cx| {
                s.tabs[s.active].preview = !s.tab().preview;
                s.notice = None;
                s.start_spelling(cx);
                s.focus_buffer(w, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &LineNumbers, w, cx| {
                s.numbers = !s.numbers;
                for t in &s.tabs {
                    t.buffer.update(cx, |i, cx| i.set_line_number(s.numbers, w, cx));
                }
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &SoftWrap, w, cx| {
                s.wrap = !s.wrap;
                for t in &s.tabs {
                    t.buffer.update(cx, |i, cx| i.set_soft_wrap(s.wrap, w, cx));
                }
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &Dismiss, w, cx| {
                s.prompt = None;
                s.message.clear();
                s.focus_buffer(w, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &Confirm, w, cx| s.submit(w, cx)))
            .child(titlebar(
                format!("{} — Editor", self.tab().name()),
                window_controls(p, w, {
                    let entity = cx.weak_entity();
                    move |w, cx| {
                        let _ = entity.update(cx, |s, cx| s.request_close(true, w, cx));
                    }
                })
                .focus(&self.window_controls_focus),
                p,
            ));
        let enabled = self.working.is_none();
        let can_select = enabled && self.prompt.is_none();
        let mut tabs = div()
            .id("tabs")
            .role(Role::TabList)
            .aria_label("Documents")
            .track_scroll(&self.tab_scroll)
            .flex()
            .overflow_x_scroll()
            .flex_shrink_0()
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgb(p.line));
        for (i, t) in self.tabs.iter().enumerate() {
            let dirty = t.dirty(cx);
            let name = t.name();
            let label = format!("{name}{}", if dirty { " •" } else { "" });
            tabs = tabs.child(
                div()
                    .id(("tab", i))
                    .role(Role::Tab)
                    .aria_label(format!(
                        "{name} · Tab {}{}",
                        i + 1,
                        if dirty { " · Unsaved changes" } else { "" }
                    ))
                    .aria_selected(i == self.active)
                    .aria_disabled(!can_select)
                    .flex_shrink_0()
                    .px(px(16.))
                    .py(px(8.))
                    .when(i == self.active, |d| {
                        d.border_b_2().border_color(rgb(p.focus)).bg(rgb(p.canvas))
                    })
                    .when(can_select, |tab| {
                        tab.cursor_pointer()
                            .on_click(cx.listener(move |s, _, w, cx| s.select(i, w, cx)))
                    })
                    .child(label),
            );
        }
        if self.prompt.is_none() {
            view = view.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .flex_wrap()
                    .px(px(8.))
                    .py(px(4.))
                    .bg(rgb(p.surface))
                    .relative()
                    .child(control("New", New, enabled, p))
                    .child(control("Open", Open, enabled, p))
                    .child(control("Save", Save, enabled, p))
                    .child(control("Save as", SaveAs, enabled, p))
                    .child(control(
                        if self.tab().preview { "Edit" } else { "Preview" },
                        Preview,
                        enabled,
                        p,
                    ))
                    .child(control("Ask Agent", AskAgent, enabled, p).aria_keyshortcuts("Control+Shift+A"))
                    .when(self.working.is_some(), |d| {
                        d.opacity(0.5).child(div().absolute().inset_0().occlude())
                    }),
            );
        }
        view = view.child(tabs);
        if let Some(prompt) = &self.prompt {
            let mut bar = prompt_bar(prompt.label(), p).id("editor-prompt");
            if prompt.confirmation() {
                bar = bar
                    .role(Role::AlertDialog)
                    .key_context("EditorDiscard")
                    .on_action(cx.listener(|s, _: &CycleDiscard, w, cx| {
                        if s.cancel_discard.is_focused(w) {
                            s.confirm_discard.focus(w, cx);
                        } else {
                            s.cancel_discard.focus(w, cx);
                        }
                    }))
                    .aria_label(format!(
                        "{} · {} · Tab {}",
                        prompt.label(),
                        self.tab().name(),
                        self.active + 1
                    ))
                    .flex_wrap()
                    .child(self.tab().name())
                    .child(action_button(
                        "cancel-discard",
                        &self.cancel_discard,
                        "Cancel",
                        p,
                        w,
                        ButtonVariant::Secondary,
                        true,
                        |w, cx| w.dispatch_action(Box::new(Dismiss), cx),
                    ))
                    .child(action_button(
                        "confirm-discard",
                        &self.confirm_discard,
                        "Discard",
                        p,
                        w,
                        ButtonVariant::Danger,
                        true,
                        |w, cx| w.dispatch_action(Box::new(Confirm), cx),
                    ));
            } else {
                bar = bar
                    .role(Role::Dialog)
                    .aria_label(prompt.label())
                    .child(crowbar_ui::component_input(&self.field, w, cx).aria_label(prompt.label()))
                    .child("Enter · Esc");
            }
            view = view.child(bar);
        }
        let t = self.tab();
        w.set_window_title(&format!("{} — Editor", t.name()));
        let body = if t.preview {
            TextView::markdown("preview", t.buffer.read(cx).value())
                .aria_label(format!("Markdown preview · {}", t.name()))
                .scrollable(true)
                .into_any_element()
        } else {
            // Combines with the outer 12px padding for a 24px left band inset.
            gpui_component::input::Editor::new(&t.buffer)
                .disabled(self.prompt.is_some())
                .aria_label(t.name())
                .h_full()
                .font(p.mono.font())
                .line_height(gpui::phi())
                .pl(px(12.))
                .pr(px(2.))
                .gutter_style(GutterStyle::default().with_gap(px(16.)))
                .appearance(false)
                .into_any_element()
        };
        let previewing = t.preview && self.prompt.is_none();
        let status = if !self.message.is_empty() {
            self.message.clone()
        } else if let Some(saved) = &self.notice {
            saved.clone()
        } else if t.preview {
            "Markdown preview · Ctrl+Shift+P to edit".into()
        } else {
            t.path().map_or_else(
                || "Ctrl+O  Open file     Ctrl+S  Save".into(),
                |p| p.display().to_string(),
            )
        };
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .p(px(12.))
            .child(body)
            .when(self.prompt.is_some(), |d| d.child(div().absolute().inset_0().occlude()));
        let area = if previewing {
            body.id("document").on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, e: &MouseDownEvent, w, cx| s.open_preview_menu(e.position, w, cx)),
            )
        } else {
            self.document_area(body, cx)
        };
        view.child(area).children(self.menu_overlay(w, cx)).child(
            div()
                .id("editor-status")
                .role(if !self.message.is_empty() && enabled {
                    Role::Alert
                } else {
                    Role::Status
                })
                .aria_label(status.clone())
                .flex_shrink_0()
                .px(px(16.))
                .py(px(4.))
                .bg(rgb(p.surface))
                .text_color(rgb(p.muted))
                .text_size(p.interface.px(12.))
                .child(status),
        )
    }
}

fn init(cx: &mut App) {
    bootstrap_component_app(cx);
    cx.bind_keys([
        KeyBinding::new("shift-f10", OpenMenu, Some("Editor || EditorBusy")),
        KeyBinding::new("menu", OpenMenu, Some("Editor || EditorBusy")),
        KeyBinding::new("ctrl-n", New, Some("Editor")),
        KeyBinding::new("ctrl-o", Open, Some("Editor")),
        KeyBinding::new("ctrl-shift-a", AskAgent, Some("Editor")),
        KeyBinding::new("ctrl-s", Save, Some("Editor")),
        KeyBinding::new("ctrl-shift-s", SaveAs, Some("Editor")),
        KeyBinding::new("ctrl-w", Close, Some("Editor")),
        KeyBinding::new("ctrl-q", Quit, Some("Editor")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Editor")),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some("Editor")),
        KeyBinding::new("ctrl-h", Replace, Some("Editor")),
        // The text field binds ctrl-h to its own replace panel; keep ours.
        KeyBinding::new("ctrl-h", Replace, Some("Editor > Input")),
        KeyBinding::new("ctrl-g", GoTo, Some("Editor")),
        KeyBinding::new("ctrl-shift-p", Preview, Some("Editor")),
        KeyBinding::new("alt-l", LineNumbers, Some("Editor")),
        KeyBinding::new("alt-z", SoftWrap, Some("Editor")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("Editor")),
        KeyBinding::new("enter", Confirm, Some("EditorPrompt > Input")),
        KeyBinding::new("escape", Dismiss, Some("EditorPrompt > Input")),
        KeyBinding::new("escape", Dismiss, Some("EditorPrompt")),
        KeyBinding::new("ctrl-enter", Confirm, Some("EditorPrompt")),
        KeyBinding::new("tab", CycleDiscard, Some("EditorDiscard")),
        KeyBinding::new("shift-tab", CycleDiscard, Some("EditorDiscard")),
    ]);
}

fn main() {
    let paths = document::cli_paths(std::env::args_os().skip(1));
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_app_theme(Application::Editor, move |cx| {
            init(cx);
            spelling::install(cx);
            let bounds = Bounds::centered(None, size(px(900.), px(600.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    app_id: Some("com.crowbaros.Editor".into()),
                    ..Default::default()
                },
                move |w, cx| {
                    let editor = cx.new(|cx| Editor::new(paths, w, cx));
                    cx.new(|cx| Root::new(editor, w, cx))
                },
            )
            .expect("open Editor window");
        }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn syntax_can_depart_from_shared_status_and_focus_colors(cx: &mut TestAppContext) {
        use crowbar_ui::crowbar_theme::{builtin, color::Rgb};
        use gpui_component::Theme;

        cx.update(init);
        cx.update(|cx| {
            let mut theme = builtin::nullkeel_dark();
            let d = &mut theme.colors.details;
            d.keyword = Some(Rgb::from_color(0xfeddaa));
            d.string = Some(Rgb::from_color(0xaafedd));
            d.number = Some(Rgb::from_color(0xddf0aa));
            d.comment = Some(Rgb::from_color(0xbbccdd));
            d.punctuation = Some(Rgb::from_color(0xfefefe));
            let p = UiPalette::from_theme(&theme);
            appearance::apply(p, cx);
            let style = &Theme::global(cx).highlight_theme.style;
            let syntax = &style.syntax;
            for (token, expected) in [
                (syntax.keyword, 0xfeddaa),
                (syntax.function, 0xfeddaa),
                (syntax.string, 0xaafedd),
                (syntax.number, 0xddf0aa),
                (syntax.comment, 0xbbccdd),
                (syntax.punctuation, 0xfefefe),
                (syntax.operator, 0xfefefe),
            ] {
                let styled: gpui::HighlightStyle = token.unwrap().into();
                assert_eq!(styled.color, Some(rgb(expected).into()));
            }
            assert_eq!(style.editor_active_line_number, Some(rgb(p.focus).into()));
            let source = "fn tide() { let high = 27; let full = true; let level = 2.5; }";
            let mut parser = gpui_component::highlighter::SyntaxHighlighter::new("rust");
            assert!(parser.update(None, &gpui_component::Rope::from(source), None));
            let spans = parser.styles(&(0..source.len()), Theme::global(cx).highlight_theme.as_ref());
            for (text, expected) in [
                ("fn", 0xfeddaa),
                ("27", 0xddf0aa),
                ("true", 0xddf0aa),
                ("2.5", 0xddf0aa),
                (";", 0xfefefe),
                ("{", 0xfefefe),
            ] {
                let position = source.find(text).unwrap();
                let ink = spans.iter().find(|(span, _)| span.contains(&position)).unwrap().1.color;
                assert_eq!(ink, Some(rgb(expected).into()), "{text}");
            }
        });
    }

    #[gpui::test]
    fn the_toolbar_and_the_document_both_follow_the_text_size(cx: &mut TestAppContext) {
        use crowbar_ui::crowbar_theme::typography::TextSize;
        use gpui_component::Theme;

        cx.update(init);
        cx.update(|cx| {
            for (text, interface, document) in [(11, 14., 12.), (13, 16., 14.), (20, 25., 22.)] {
                let size = TextSize::new(text).unwrap();
                appearance::apply(UiPalette::default().with_text_size(size), cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.font_size, px(interface), "{text}px");
                assert_eq!(theme.mono_font_size, px(document), "{text}px");
                assert_eq!(theme.font_size, px(size.scale(16.)), "{text}px");
                assert_eq!(theme.mono_font_size, px(size.scale(14.)), "{text}px");
            }
        });
    }

    #[gpui::test]
    fn the_toolbar_grows_with_larger_text_never_shrinks_and_keeps_its_controls_apart(cx: &mut TestAppContext) {
        use crowbar_ui::crowbar_theme::typography::TextSize;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        cx.update(init);
        let mut handle = None;
        let (_, win) = cx.add_window_view(|w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![path.clone()], w, cx));
            handle = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = handle.unwrap();
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        for (width, height) in [(520_f32, 320_f32), (960., 640.)] {
            win.simulate_resize(gpui::size(px(width), px(height)));
            let mut heights = Vec::new();
            let mut spacing = Vec::new();
            for text in [11, 13, 20] {
                let size = TextSize::new(text).unwrap();
                editor.update(win, |editor, cx| {
                    editor.palette = UiPalette::default().with_text_size(size);
                    appearance::apply(editor.palette, cx);
                    cx.notify();
                });
                win.run_until_parked();
                let at = format!("{width}x{height} at {text}px");
                assert_eq!(win.update(|w, _| w.rem_size()), px(size.scale(16.)), "{at}");
                let tree = crowbar_ui::assert_window_tree(win);
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                let label = px(size.scale(13.)) * std::f32::consts::GOLDEN_RATIO;
                for name in ["New", "Open", "Save", "Save as", "Ask Agent"] {
                    let b = tree.find(gpui::Role::Button, name).unwrap().bounds.unwrap();
                    assert!(
                        b.x0 >= 0. && b.x1 <= f64::from(width) * scale && b.y1 <= f64::from(height) * scale,
                        "{at}: {name} {b:?}"
                    );
                    assert!(
                        b.height() / scale >= f64::from(f32::from(label)) - 0.5,
                        "{at}: {name} {b:?}"
                    );
                }
                heights.push(tree.find(gpui::Role::Button, "Save").unwrap().bounds.unwrap().height());
                let new = tree.find(gpui::Role::Button, "New").unwrap().bounds.unwrap();
                let open = tree.find(gpui::Role::Button, "Open").unwrap().bounds.unwrap();
                spacing.push((new.x0, open.x0 - new.x1));
            }
            assert!(
                spacing.iter().all(|(inset, gap)| *gap > 0.
                    && (inset - spacing[0].0).abs() < 0.5
                    && (gap - spacing[0].1).abs() < 0.5),
                "{width}: {spacing:?}"
            );
            assert!(
                (heights[0] - heights[1]).abs() < 0.5 && heights[1] < heights[2],
                "{width}: {heights:?}"
            );
        }
    }

    #[gpui::test]
    fn a_save_belongs_to_its_snapshot_and_its_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "original").unwrap();
        cx.update(init);
        let mut editor = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let view = cx.new(|cx| Editor::new(vec![path.clone()], w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        cx.run_until_parked();
        let editor = editor.unwrap();
        cx.simulate_keystrokes("ctrl-a a");
        cx.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.write(e.tab().target.clone().unwrap(), w, cx);
                e.tab()
                    .buffer
                    .update(cx, |input, cx| input.replace_text_in_range(None, "b", w, cx));
            });
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a");
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.tab().dirty(cx));
            assert_eq!(e.tab().buffer.read(cx).value().as_str(), "ab");
            assert!(e.notice.as_deref().unwrap().contains("unsaved"));
        });
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab");
        cx.simulate_keystrokes("c");
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.tab().dirty(cx));
            assert!(e.notice.is_none());
        });
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-n");
        cx.update(|_, cx| assert!(editor.read(cx).notice.is_none()));
    }

    #[gpui::test]
    fn a_file_changed_on_disk_survives_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared file.txt");
        std::fs::write(&path, "first").unwrap();
        cx.update(init);
        let mut editor = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let view = cx.new(|cx| Editor::new(vec![path.clone()], w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-a l o c a l");
        std::fs::write(&path, "external edit").unwrap();
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "external edit");
        cx.update(|_, cx| {
            let e = editor.as_ref().unwrap().read(cx);
            assert!(e.tab().dirty(cx));
            assert_eq!(e.tab().buffer.read(cx).value().as_str(), "local");
            assert!(e.message.contains("changed"));
        });
    }

    #[gpui::test]
    fn picker_round_trip_preserves_dirty_work_and_uses_the_reviewed_destination(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Field notes.md");
        let other = dir.path().join("Travel notes.txt");
        std::fs::write(&path, "original").unwrap();
        std::fs::write(&other, "other").unwrap();
        cx.update(init);
        let mut editor = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        cx.simulate_keystrokes("d r a f t ctrl-o");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            None
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("s ctrl-s");
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.tab().dirty(cx) && e.tab().path().is_none());
            assert_eq!(e.tab().buffer.read(cx).value().as_str(), "drafts");
        });
        cx.simulate_keystrokes("ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![dir.path().join("missing")]));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.message.contains("Could not open"));
            assert!(e.tab().dirty(cx));
            assert_eq!(e.tabs.len(), 1);
        });
        cx.simulate_keystrokes("ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tabs.len(), 2);
            assert!(e.tabs[0].dirty(cx));
            assert_eq!(e.tab().path(), Some(path.as_path()));
        });
        cx.simulate_keystrokes("ctrl-a n e w ctrl-shift-s");
        cx.simulate_new_path_selection(|folder| {
            assert_eq!(folder, dir.path());
            Some(other.clone())
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(editor.read(cx).prompt.is_none()));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tab().path(), Some(other.as_path()));
            assert!(!e.tab().dirty(cx) && e.tabs[0].dirty(cx));
        });
    }

    #[gpui::test]
    fn keyboard_edits_undo_redo_replace_and_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        std::fs::write(&path, "original").unwrap();
        cx.update(init);
        let mut editor_handle = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![path.clone()], w, cx));
            editor_handle = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = editor_handle.unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_keystrokes("d r a f t");
        // Typing over a selection is one undo step and the typing after it another.
        cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-s");
        cx.run_until_parked();
        assert_eq!(document::read(&path).unwrap(), "original");
        cx.simulate_keystrokes("ctrl-shift-z ctrl-shift-z ctrl-s");
        cx.run_until_parked();
        assert_eq!(document::read(&path).unwrap(), "draft");
        cx.simulate_keystrokes("ctrl-h");
        cx.update(|_, cx| assert!(matches!(editor.read(cx).prompt, Some(Prompt::FindForReplace))));
        cx.simulate_keystrokes("d r a f t");

        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| assert!(matches!(&editor.read(cx).prompt, Some(Prompt::Replacement(q)) if q=="draft")));
        cx.simulate_keystrokes("r e v i s e d");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| assert_eq!(editor.read(cx).tab().buffer.read(cx).value().as_str(), "revised"));
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        assert_eq!(document::read(&path).unwrap(), "revised");
        cx.simulate_keystrokes("ctrl-n n ctrl-tab ctrl-shift-p");
        cx.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tabs.len(), 2);
            assert_eq!(e.tab().path(), Some(path.as_path()));
            assert!(e.tab().preview);
        });
        cx.simulate_keystrokes("ctrl-tab ctrl-w");
        cx.update(|_, cx| assert!(matches!(editor.read(cx).prompt, Some(Prompt::Discard { quit: false }))));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert_eq!(editor.read(cx).tab().buffer.read(cx).value().as_str(), "n"));
        cx.simulate_keystrokes("ctrl-w ctrl-enter");
        cx.update(|_, cx| assert_eq!(editor.read(cx).tabs.len(), 1));
    }

    #[gpui::test]
    fn a_quote_from_an_edited_tab_leaves_the_buffer_selection_and_saved_file_intact(cx: &mut TestAppContext) {
        use crowbar_ui::quote::QuoteRequest;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Book.txt");
        let original = "Private line\nSecond\nMore notes";
        std::fs::write(&path, original).unwrap();
        cx.update(init);
        let mut handle = None;
        let (_, win) = cx.add_window_view(|w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![path.clone()], w, cx));
            handle = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = handle.unwrap();
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-home down home shift-end");
        win.simulate_input("Revised words");
        win.simulate_keystrokes("shift-home");
        win.run_until_parked();
        win.update(|_, cx| {
            let editor = editor.read(cx);
            let QuoteRequest::Submit {
                text, images, metadata, ..
            } = editor.quote(cx).unwrap();
            assert_eq!(text.as_deref(), Some("Revised words"));
            assert_eq!(metadata.file_path.as_deref(), path.to_str());
            assert_eq!(metadata.app.as_deref(), Some("com.crowbaros.Editor"));
            assert_eq!((metadata.line_start, metadata.line_end), (Some(2), Some(2)));
            assert!(images.is_empty() && editor.tab().dirty(cx));
            assert_eq!(editor.tab().buffer.read(cx).selected_range(), 13..26);
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        win.simulate_keystrokes("ctrl-n");
        win.run_until_parked();
        win.simulate_input("An unsaved line");
        win.update(|_, cx| assert_eq!(editor.read(cx).tab().buffer.read(cx).value(), "An unsaved line"));
        win.simulate_keystrokes("ctrl-shift-a");
        win.run_until_parked();
        win.update(|_, cx| assert!(editor.read(cx).message.contains("Select text")));
        let scale = win.update(|w, _| w.scale_factor());
        let at = crowbar_ui::assert_window_tree(win)
            .find(gpui::Role::Button, "Ask Agent")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        editor.update(win, |editor, _| editor.message.clear());
        win.simulate_click(at, Default::default());
        win.run_until_parked();
        win.update(|_, cx| assert!(editor.read(cx).message.contains("Select text")));
        win.update(|w, cx| assert!(editor.read(cx).tab().buffer.focus_handle(cx).is_focused(w)));
        win.simulate_keystrokes("ctrl-a");
        win.update(|_, cx| {
            let QuoteRequest::Submit { text, metadata, .. } = editor.read(cx).quote(cx).unwrap();
            assert_eq!(text.as_deref(), Some("An unsaved line"));
            assert!(metadata.file_path.is_none());
        });
    }
}
