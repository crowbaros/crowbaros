use super::{
    Action, ControlSpec, Decision, Job, Opened, Outcome, Proceed, Studio, StudioControl as Control, WorkingTheme,
};
use crowbar_actions::appearance::library::{self, ArtworkGeneration, ArtworkOffer};
use crowbar_actions::{ActionError, ErrorKind};
use crowbar_ui::{FocusPool, scroll};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Cancel,
    Choose,
    Remove,
    Check,
    Local,
    Generate,
}

#[derive(Clone, Copy)]
enum AfterCleanup {
    Cancel,
    Close,
}

struct Running {
    request: ArtworkGeneration,
    after_cleanup: Option<AfterCleanup>,
    _observer: Task<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.request.cancel();
    }
}

pub(super) struct Workspace {
    offer: Result<ArtworkOffer, String>,
    prompt: Entity<InputState>,
    _edits: Subscription,
    reference: Option<PathBuf>,
    running: Option<Running>,
    error: Option<String>,
    scroll: ScrollHandle,
}

impl Workspace {
    pub(super) fn show(s: &mut Studio, offer: Result<ArtworkOffer, String>, w: &mut Window, cx: &mut Context<Studio>) {
        s.library.open = false;
        s.message.clear();
        s.browsing = false;
        if let Some(page) = &mut s.generation {
            page.offer = offer;
            page.error = None;
            page.prompt.read(cx).focus_handle(cx).focus(w, cx);
            return;
        }
        if let Err(detail) = offer {
            s.ask(
                Decision {
                    question: "Agent artwork".into(),
                    detail,
                    label: "Generate",
                    proceed: Proceed::Generate,
                    back: Control::CheckArtwork,
                },
                w,
                cx,
            );
            return;
        }
        let prompt = cx.new(|cx| InputState::new(w, cx).placeholder("A misty coast at sunrise"));
        let edits = cx.subscribe_in(&prompt, w, |s, _, event, _, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(page) = &mut s.generation
            {
                page.error = None;
                cx.notify();
            }
        });
        prompt.read(cx).focus_handle(cx).focus(w, cx);
        s.generation = Some(Self {
            offer,
            prompt,
            _edits: edits,
            reference: None,
            running: None,
            error: None,
            scroll: ScrollHandle::new(),
        });
    }

    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn stopping(&self) -> bool {
        self.running.as_ref().is_some_and(|run| run.after_cleanup.is_some())
    }

    pub(super) fn close_after_cleanup(&mut self) -> bool {
        let Some(running) = &mut self.running else { return false };
        running.request.cancel();
        running.after_cleanup = Some(AfterCleanup::Close);
        true
    }

    fn ready(&self, cx: &App) -> bool {
        self.running.is_none() && self.offer.is_ok() && !self.prompt.read(cx).value().trim().is_empty()
    }

    pub(super) fn tab(
        &self,
        backwards: bool,
        controls: &mut FocusPool<Control>,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let mut targets = vec![controls.handle(Control::Generation(Command::Cancel), cx)];
        if self.running.is_none() {
            targets.push(self.prompt.read(cx).focus_handle(cx));
            targets.push(controls.handle(Control::Generation(Command::Choose), cx));
            if self.reference.is_some() {
                targets.push(controls.handle(Control::Generation(Command::Remove), cx));
            }
            if self.offer.is_err() || self.error.is_some() {
                targets.push(controls.handle(Control::Generation(Command::Check), cx));
            }
            if self.ready(cx) {
                targets.push(controls.handle(Control::Generation(Command::Generate), cx));
            } else if self.offer.is_err() {
                targets.push(controls.handle(Control::Generation(Command::Local), cx));
            }
        }
        let count = targets.len();
        let index = targets.iter().position(|h| h.is_focused(w)).unwrap_or(0);
        targets[(index + if backwards { count - 1 } else { 1 }) % count].focus(w, cx);
    }

    pub(super) fn scroll(&self, event: &KeyDownEvent, w: &Window, cx: &App) -> bool {
        if self.prompt.read(cx).focus_handle(cx).is_focused(w) {
            scroll::page(&self.scroll, event)
        } else {
            scroll::read(&self.scroll, event)
        }
    }

    pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
        let joins = s.holds_work();
        let Some(page) = &mut s.generation else { return };
        s.browsing = false;
        match command {
            Command::Cancel => {
                if let Some(running) = &mut page.running {
                    if running.request.cancel() {
                        running.after_cleanup = Some(AfterCleanup::Cancel);
                    }
                } else {
                    s.generation = None;
                    s.controls.handle(Control::CheckArtwork, cx).focus(w, cx);
                }
            }
            _ if page.running.is_some() || Studio::single_row_only(w) => return,
            Command::Check => s.run_job(Job::CheckArtwork, w, cx),
            Command::Local if page.offer.is_err() => {
                s.generation = None;
                s.local_wallpaper(w, cx);
            }
            Command::Choose => {
                s.busy = true;
                let picker = crowbar_ui::choose_file("Use as reference", cx);
                cx.spawn_in(w, async move |this, cx| {
                    let result = picker.await;
                    let _ = this.update_in(cx, |s, w, cx| {
                        s.busy = false;
                        let Some(page) = &mut s.generation else { return };
                        match result {
                            Ok(Some(path)) => {
                                page.reference = Some(path);
                                page.error = None;
                            }
                            Ok(None) => (),
                            Err(reason) => page.error = Some(reason.into()),
                        }
                        s.controls.handle(Control::Generation(Command::Choose), cx).focus(w, cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            Command::Remove => {
                page.reference = None;
                page.error = None;
                s.controls.handle(Control::Generation(Command::Choose), cx).focus(w, cx);
            }
            Command::Generate if page.ready(cx) => {
                let prompt = page.prompt.read(cx).value().to_string();
                let Ok(offer) = &page.offer else { return };
                let request = ArtworkGeneration::new(offer, prompt, page.reference.clone());
                let worker = request.clone();
                let paths = s.paths.clone();
                let base = s.design.clone().filter(|_| joins);
                let (tx, rx) = async_channel::bounded(1);
                if std::thread::Builder::new()
                    .name("wallpaper-generation".into())
                    .spawn(move || {
                        let result = library::generate_picture(&paths, &worker, &|| false).and_then(|picture| {
                            let theme = if let Some(mut theme) = base {
                                theme.add_picture(&paths, picture, None)?;
                                theme
                            } else {
                                WorkingTheme::from_picture(picture)?
                            };
                            Opened::prepare(theme)
                        });
                        let _ = tx.try_send(result);
                    })
                    .is_err()
                {
                    page.error = Some("Could not start image generation. Try again.".into());
                } else {
                    page.error = None;
                    page.scroll = ScrollHandle::new();
                    let observer = cx.spawn_in(w, async move |this, cx| {
                        let result = rx
                            .recv()
                            .await
                            .unwrap_or_else(|_| Err(ActionError::internal("Image generation stopped.")));
                        let _ = this.update_in(cx, |s, w, cx| Self::finish(s, result, w, cx));
                    });
                    page.running = Some(Running {
                        request,
                        after_cleanup: None,
                        _observer: observer,
                    });
                    s.controls.handle(Control::Generation(Command::Cancel), cx).focus(w, cx);
                }
            }
            Command::Generate | Command::Local => return,
        }
        cx.notify();
    }

    fn finish(s: &mut Studio, result: Result<Opened, ActionError>, w: &mut Window, cx: &mut Context<Studio>) {
        let Some(page) = &mut s.generation else { return };
        let after_cleanup = page.running.take().and_then(|running| running.after_cleanup);
        s.browsing = false;
        if let Some(next) = after_cleanup {
            s.generation = None;
            match next {
                AfterCleanup::Close => s.execute(Action::Close, w, cx),
                AfterCleanup::Cancel => {
                    s.message = "Image generation cancelled. Nothing was added.".into();
                    s.controls.handle(Control::CheckArtwork, cx).focus(w, cx);
                }
            }
            cx.notify();
            return;
        }
        match result {
            Ok(opened) => {
                s.generation = None;
                if s.holds_work() {
                    s.wallpaper_added(opened, w, cx);
                } else {
                    s.complete(Outcome::Opened(Box::new(opened), String::new()), w, cx);
                }
            }
            Err(error) => {
                if error.kind == ErrorKind::Conflict {
                    page.offer = Err(error.message);
                } else {
                    page.error = Some(error.message);
                }
                page.prompt.read(cx).focus_handle(cx).focus(w, cx);
            }
        }
        cx.notify();
    }
}

pub(super) fn panel(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> (Div, Div) {
    let Some(page) = &s.generation else {
        return (div(), div());
    };
    let p = s.palette;
    let joins = s.holds_work();
    let narrow = w.viewport_size().width < px(480.);
    let running = page.running();
    let stopping = page.stopping();
    let mut button = |command: Command, label: &'static str, cx: &mut Context<Studio>| {
        ControlSpec::new(
            format!("generation-{command:?}"),
            Control::Generation(command),
            label,
            Action::Generation(command),
        )
        .primary(command == Command::Generate)
        .enabled(!s.busy && !stopping && (command != Command::Generate || page.ready(cx)))
        .draw(&mut s.controls, p, command != Command::Cancel, w, cx)
        .px(px(if narrow { 7. } else { 12. }))
    };
    let bar = div()
        .flex()
        .items_center()
        .child(button(Command::Cancel, "Cancel", cx).aria_keyshortcuts("Escape"));
    let status = |id: &'static str, text: String| {
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(text.clone())
            .w_full()
            .min_w_0()
            .line_height(p.interface.line(20.))
            .child(text)
    };
    let recipient = page.offer.as_ref().map(ArtworkOffer::disclosure);
    let reference = page.reference.as_ref().map_or_else(
        || "No reference image".to_owned(),
        |path| format!("Reference · {}", path.display()),
    );
    let focused = page.prompt.read(cx).focus_handle(cx).is_focused(w);
    let prompt = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(4.))
        .when_some(page.error.as_ref(), |d, reason| {
            d.child(status("generation-error", reason.clone()).text_color(rgb(p.danger)))
        })
        .child(div().font_weight(p.interface.emphasis()).child("Wallpaper prompt"))
        .child(
            crowbar_ui::component_input(&page.prompt, w, cx)
                .aria_label("Wallpaper prompt")
                .disabled(s.busy || running),
        );
    let mut content = div()
        .w_full()
        .max_w(px(568.))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(if narrow { 10. } else { 24. }))
        .child(
            status(
                "generation-title",
                if stopping {
                    "Finishing cleanup…"
                } else if running {
                    "Generating wallpaper…"
                } else {
                    "Generate a wallpaper"
                }
                .into(),
            )
            .text_size(p.interface.px(if narrow { 16. } else { 20. }))
            .font_weight(p.interface.emphasis()),
        )
        .child(scroll::target(prompt, focused))
        .child(status("generation-reference", reference));
    if !running {
        let choose = if page.reference.is_some() {
            "Change reference…"
        } else {
            "Choose reference…"
        };
        content = content.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .child(button(Command::Choose, choose, cx))
                .when(page.reference.is_some(), |d| {
                    d.child(button(Command::Remove, "Remove reference", cx))
                }),
        );
    }
    content = content
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w_full()
                .p(px(12.))
                .rounded(px(10.))
                .bg(rgb(p.surface))
                .map(|d| match &recipient {
                    Ok(label) => d
                        .child(status("generation-recipient", label.clone()).font_weight(p.interface.emphasis()))
                        .child(if stopping {
                            "Removing temporary files."
                        } else if running {
                            "Generating from your prompt and any chosen reference image."
                        } else {
                            "Generate sends your prompt and any chosen reference image to this destination."
                        }),
                    Err(reason) => d.child(status("generation-unavailable", (*reason).clone())),
                }),
        )
        .child(
            div()
                .text_color(rgb(p.muted))
                .line_height(p.interface.line(19.))
                .child(if recipient.is_ok() {
                    if joins {
                        "Lever requests 16:9. The picture joins this theme's wallpapers and its colors stay. Nothing is saved until you choose Save."
                    } else {
                        "Lever requests 16:9. The picture starts a new theme with its own colors. Nothing is saved until you choose Save."
                    }
                } else {
                    "Generate locally uses colors and patterns without the prompt or reference."
                }),
        );
    if !running {
        let mut actions = div().flex().flex_wrap().gap(px(4.)).justify_end();
        if page.error.is_some() || recipient.is_err() {
            actions = actions.child(button(Command::Check, "Check again", cx));
        }
        if let Ok(recipient) = recipient {
            actions = actions.child(button(Command::Generate, "Generate", cx).aria_description(format!(
                "Send the prompt and any chosen reference image to {recipient}."
            )));
        } else {
            actions = actions.child(button(Command::Local, "Generate locally…", cx));
        }
        content = content.child(actions);
    }
    let panel = scroll::follow(
        div().w_full().flex().flex_col().items_center().child(content),
        &page.scroll,
        !s.browsing,
        Some(&s.focus),
    )
    .id("generation-panel")
    .flex_1()
    .min_h_0()
    .overflow_y_scroll()
    .track_scroll(&page.scroll)
    .on_scroll(cx.listener(|s, _, _, _| s.browsing = true));
    (bar, div().flex_1().min_h_0().flex().flex_col().child(panel))
}
