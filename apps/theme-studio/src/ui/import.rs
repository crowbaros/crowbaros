// SPDX-License-Identifier: MIT

use super::{Action, ControlSpec, LiveEdit, Opened, Outcome, Studio, StudioControl as Control};
use crowbar_actions::{ActionError, appearance::library::Imported};
use crowbar_ui::{FocusPool, UiPalette, component_input, scroll};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    File,
    Preview,
    Cancel,
}

pub(super) struct Workspace {
    repository: Entity<InputState>,
    _subscription: Subscription,
    scroll: ScrollHandle,
    error: Option<String>,
    pending: Option<Arc<AtomicBool>>,
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.pending {
            cancelled.store(true, Ordering::Release);
        }
    }
}

impl Workspace {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let repository = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("https://github.com/owner/repository")
                .validate(|s, _| s.len() <= 320)
        });
        let subscription = cx.subscribe_in(&repository, w, |s, _, event, w, cx| match event {
            InputEvent::PressEnter { .. } => s.execute(Action::Import(Command::Preview), w, cx),
            InputEvent::Change => {
                if let Some(page) = &mut s.import
                    && page.error.take().is_some()
                {
                    cx.notify();
                }
            }
            _ => (),
        });
        Self {
            repository,
            _subscription: subscription,
            scroll: ScrollHandle::new(),
            error: None,
            pending: None,
        }
    }

    pub(super) fn downloading(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn fetch_palette(
        &mut self,
        read: impl FnOnce(&str, &dyn Fn() -> bool) -> Result<Imported, ActionError> + Send + 'static,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let repository = self.repository.read(cx).value().trim().to_owned();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.pending = Some(cancelled.clone());
        self.error = None;
        self.scroll = ScrollHandle::new();
        let task = cx.background_executor().spawn(async move {
            let result = read(&repository, &|| cancelled.load(Ordering::Acquire))
                .and_then(Opened::imported)
                .map_err(|error| error.message);
            (cancelled, result)
        });
        cx.spawn_in(w, async move |this, cx| {
            let (cancelled, result) = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                match result {
                    Ok(opened) => {
                        s.import = None;
                        let preview = LiveEdit::design(&opened.theme, None);
                        s.complete(Outcome::Opened(Box::new(opened), String::new()), w, cx);
                        s.saved_preview = Some(preview);
                    }
                    Err(reason) => {
                        if let Some(page) = &mut s.import {
                            page.pending = None;
                            page.error = Some(reason);
                            page.repository.read(cx).focus_handle(cx).focus(w, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Workspace {
    pub(super) fn tab(
        &self,
        backwards: bool,
        controls: &mut FocusPool<Control>,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let cancel = controls.handle(Control::ImportChoice(Command::Cancel), cx);
        if self.downloading() {
            cancel.focus(w, cx);
            return;
        }
        let handles = [
            controls.handle(Control::ImportChoice(Command::File), cx),
            self.repository.read(cx).focus_handle(cx),
            controls.handle(Control::ImportChoice(Command::Preview), cx),
            cancel,
        ];
        let index = handles.iter().position(|h| h.is_focused(w)).unwrap_or(0);
        handles[(index + if backwards { 3 } else { 1 }) % 4].focus(w, cx);
    }

    pub(super) fn scroll(&self, event: &KeyDownEvent, w: &Window, cx: &App) -> bool {
        if self.repository.read(cx).focus_handle(cx).is_focused(w) {
            scroll::page(&self.scroll, event)
        } else {
            scroll::read(&self.scroll, event)
        }
    }

    pub(super) fn panel(
        &self,
        controls: &mut FocusPool<Control>,
        p: UiPalette,
        browsing: bool,
        focus: &FocusHandle,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> (Div, Div) {
        let button = |command, label: &'static str, controls: &mut FocusPool<Control>, cx: &mut Context<Studio>| {
            ControlSpec::new(
                format!("import-{command:?}"),
                Control::ImportChoice(command),
                label,
                Action::Import(command),
            )
            .primary(command == Command::Preview)
            .draw(controls, p, command != Command::Cancel, w, cx)
        };
        let bar = div()
            .flex()
            .items_center()
            .child(button(Command::Cancel, "Cancel", controls, cx).aria_keyshortcuts("Escape"));
        let heading = |title| {
            div()
                .font_weight(p.interface.emphasis())
                .text_size(p.interface.px(16.))
                .child(title)
        };
        let note = |text| {
            div()
                .text_color(rgb(p.muted))
                .line_height(p.interface.line(21.))
                .child(text)
        };
        let status = |text: String| {
            div()
                .id("import-status")
                .role(Role::Status)
                .aria_label(text.clone())
                .child(text)
        };
        let compact = w.viewport_size().width < px(450.);
        let mut content = div()
            .w_full()
            .max_w(px(550.))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(if compact { 10. } else { 24. }))
            .py(px(if w.viewport_size().height < px(280.) { 6. } else { 28. }));
        if self.downloading() {
            content = content.child(status("Reading colors and wallpapers from GitHub…".into()));
        } else {
            let focused = self.repository.read(cx).focus_handle(cx).is_focused(w);
            let field = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w_full()
                .child(component_input(&self.repository, w, cx).aria_label("Omarchy repository URL"))
                .when_some(self.error.as_ref(), |d, error| {
                    d.child(status(error.clone()).text_color(rgb(p.danger)))
                });
            content = content
                .child(heading("Local palette"))
                .child(note("Omarchy colors.toml, Ghostty, Base16 or Base24 YAML"))
                .child(button(Command::File, "Choose file…", controls, cx).self_start())
                .child(div().my(px(12.)).h(px(1.)).bg(rgb(p.line)))
                .child(heading("Omarchy on GitHub"))
                .child(note(
                    "Paste a public repository URL. Add /tree/REF to choose a branch, tag or commit.",
                ))
                .child(scroll::target(field, focused))
                .child(button(Command::Preview, "Preview theme", controls, cx).self_start())
                .child(note(
                    "Review the colors and wallpapers here before saving. Your desktop stays unchanged.",
                ));
        }
        let panel = scroll::follow(
            div().w_full().flex().flex_col().items_center().child(content),
            &self.scroll,
            !browsing,
            Some(focus),
        )
        .id("import-panel")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&self.scroll)
        .on_scroll(cx.listener(|s, _, _, _| s.browsing = true));
        (bar, div().flex_1().min_h_0().flex().flex_col().child(panel))
    }
}
