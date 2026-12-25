// SPDX-License-Identifier: MIT
//! Make a wallpaper with the Agent. Lever's answer names who receives the prompt before it is sent.

use crate::{
    Settings,
    pages::{
        appearance::tools::Tools,
        common::{tab_focus, toggled},
    },
    scroll,
    theme::Palette,
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{
        AppearancePaths, keep_generated,
        library::{ArtworkGeneration, ArtworkOffer, ArtworkResult, artwork_offer, generate_picture},
    },
};
use crowbar_theme::{ThemeColors, hex};
use crowbar_ui::{
    ButtonLabel, ButtonVariant, Icon, TextInput, TextInputEvent, TextInputStyle, bind_activate, compact::focus_ring,
};
use gpui::{
    Context, Div, Entity, FocusHandle, Focusable, MouseButton, Role, Stateful, Subscription, Task, Window, div,
    prelude::*, px, rgb, transparent_black,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PROMPT_LIMIT: usize = 4000;

enum Offer {
    Checking,
    Ready(ArtworkOffer),
    Missing(String),
}

struct Running {
    request: ArtworkGeneration,
    words: String,
    recipient: String,
    since: Instant,
    stopped: bool,
    _clock: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Row,
    Folded,
    Tall,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.request.cancel();
    }
}

pub(super) struct Create {
    offer: Offer,
    pub(super) prompt: Entity<TextInput>,
    _typing: Subscription,
    match_colors: bool,
    reference: Option<PathBuf>,
    running: Option<Running>,
    error: Option<String>,
    stopped: Option<Task<()>>,
    generate: FocusHandle,
    colors: FocusHandle,
    choose: FocusHandle,
    remove: FocusHandle,
    settings: FocusHandle,
    check: FocusHandle,
}

fn with_colors(prompt: &str, colors: &ThemeColors) -> String {
    let [canvas, surface, text, accent] = [colors.canvas, colors.surface, colors.text, colors.accent].map(hex);
    let [blue, magenta] = [colors.ansi[4], colors.ansi[5]].map(hex);
    format!(
        "{prompt}\n\nUse these colors: background {canvas} and {surface}, details {text}, accents {accent}, {blue} and {magenta}."
    )
}

fn failure(error: String, p: Palette) -> Stateful<Div> {
    div()
        .id("generation-failed")
        .role(Role::Alert)
        .aria_label(error.clone())
        .flex()
        .items_start()
        .gap(px(8.))
        .text_size(p.interface.px(13.))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.danger))
        .child(p.icon(Icon::Info, p.danger, 16.).flex_none().mt(px(1.)))
        .child(div().flex_1().min_w_0().child(error))
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
    name.unwrap_or_default()
}

impl Create {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let prompt = cx.new(|cx| {
            TextInput::new(
                "Describe a wallpaper, such as a misty coast at sunrise",
                PROMPT_LIMIT,
                cx,
            )
            .with_style(TextInputStyle::Bare)
            .with_line_height(22.)
            .with_text_size(14.)
            .with_wrapping(3)
            .with_aria_label("Describe a wallpaper")
        });
        let typing = cx.subscribe_in(&prompt, window, |this: &mut Settings, _, event, _, cx| {
            let page = &mut this.pages.wallpapers;
            match event {
                TextInputEvent::Changed => page.create.error = None,
                TextInputEvent::Submit => page.generate(cx),
                TextInputEvent::Cancel => page.create.cancel(cx),
            }
            cx.notify();
        });
        Self {
            offer: Offer::Checking,
            prompt,
            _typing: typing,
            match_colors: true,
            reference: None,
            running: None,
            error: None,
            stopped: None,
            generate: tab_focus(cx),
            colors: tab_focus(cx),
            choose: tab_focus(cx),
            remove: tab_focus(cx),
            settings: tab_focus(cx),
            check: tab_focus(cx),
        }
    }

    pub(super) fn holds_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        let controls = [&self.generate, &self.colors, &self.choose, &self.remove];
        self.prompt.focus_handle(cx).is_focused(window) || controls.into_iter().any(|focus| focus.is_focused(window))
    }

    pub(super) fn first(&self, cx: &gpui::App) -> FocusHandle {
        if matches!(self.offer, Offer::Missing(_)) {
            self.check.clone()
        } else {
            self.prompt.focus_handle(cx)
        }
    }

    pub(super) fn beside_lost(&self, window: &Window, cx: &gpui::App) -> Option<FocusHandle> {
        let offers = [&self.settings, &self.check];
        if !self.holds_focus(window, cx) && !offers.into_iter().any(|focus| focus.is_focused(window)) {
            return None;
        }
        let missing = matches!(self.offer, Offer::Missing(_));
        Some(if self.remove.is_focused(window) && !missing {
            self.choose.clone()
        } else {
            self.first(cx)
        })
    }

    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    #[cfg(test)]
    pub(super) fn offers(&self) -> bool {
        matches!(self.offer, Offer::Ready(_))
    }

    pub(super) fn check(&mut self, paths: &AppearancePaths, cx: &mut Context<Settings>) {
        if self.running() {
            return;
        }
        if !matches!(self.offer, Offer::Ready(_)) {
            self.offer = Offer::Checking;
        }
        let paths = paths.clone();
        let check = cx.background_executor().spawn(async move { artwork_offer(&paths) });
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |this, cx| {
                let create = &mut this.pages.wallpapers.create;
                if !create.running() {
                    create.offer = match result {
                        ArtworkResult::Offered(offer) => Offer::Ready(offer),
                        reason => Offer::Missing(reason.message()),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn start(&mut self, paths: &AppearancePaths, colors: &ThemeColors, cx: &mut Context<Settings>) -> bool {
        if !self.ready(cx) {
            return false;
        }
        let Offer::Ready(offer) = &self.offer else { return false };
        let words = self.prompt.read(cx).text().trim().to_owned();
        let prompt = if self.match_colors {
            with_colors(&words, colors)
        } else {
            words.clone()
        };
        let recipient = Self::recipient(offer);
        let request = ArtworkGeneration::new(offer, prompt, self.reference.clone());
        let sending = words.clone();
        let paths = paths.clone();
        let (send, done) = async_channel::bounded(1);
        let sent = request.clone();
        let work = move || {
            let made = generate_picture(&paths, &sent, &|| false);
            let _ = send.try_send(made.and_then(|picture| keep_generated(&paths, &picture, &sending)));
        };
        let worker = std::thread::Builder::new().name("wallpaper".into());
        if worker.spawn(work).is_err() {
            self.error = Some("Could not start. Try again.".into());
            return true;
        }
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        self.error = None;
        self.stopped = None;
        self.running = Some(Running {
            request,
            words,
            recipient,
            since: Instant::now(),
            stopped: false,
            _clock: clock,
        });
        cx.spawn(async move |this, cx| {
            let made = done.recv().await;
            let _ = this.update(cx, |this, cx| {
                let made = made.unwrap_or_else(|_| Err(ActionError::internal("Image generation stopped.")));
                this.pages.wallpapers.generated(made, cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    pub(super) fn end(&mut self, made: bool, cx: &mut Context<Settings>) -> bool {
        let Some(running) = self.running.take() else {
            return false;
        };
        if made {
            self.prompt.update(cx, |prompt, cx| {
                if prompt.text().trim() == running.words {
                    let words = prompt.text().to_owned();
                    let all = 0..words.len();
                    prompt.set_text_selected(words, all, cx);
                }
            });
        } else if running.stopped {
            self.stopped = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(super::STATUS_SHOWS).await;
                let _ = this.update(cx, |this, cx| {
                    this.pages.wallpapers.create.stopped = None;
                    cx.notify();
                });
            }));
        }
        running.stopped
    }

    pub(super) fn failed(&mut self, error: ActionError, paths: &AppearancePaths, cx: &mut Context<Settings>) {
        self.error = Some(error.message);
        if error.kind == ErrorKind::Conflict {
            self.check(paths, cx);
        }
    }

    pub(super) fn cancel(&mut self, cx: &mut Context<Settings>) {
        if let Some(running) = &mut self.running
            && !running.stopped
        {
            running.stopped = running.request.cancel();
            cx.notify();
        }
    }

    fn ready(&self, cx: &gpui::App) -> bool {
        self.running.is_none()
            && matches!(self.offer, Offer::Ready(_))
            && !self.prompt.read(cx).text().trim().is_empty()
    }

    fn folds(&self, window: &Window, cx: &gpui::App) -> bool {
        self.prompt.read(cx).is_empty()
            && self.reference.is_none()
            && self.error.is_none()
            && !self.running()
            && !self.holds_focus(window, cx)
    }

    fn choose_reference(cx: &mut Context<Settings>) {
        let picker = crowbar_ui::choose_file("Use as reference", cx);
        cx.spawn(async move |this, cx| {
            let chosen = picker.await;
            let _ = this.update(cx, |this, cx| {
                let create = &mut this.pages.wallpapers.create;
                match chosen {
                    Ok(Some(path)) => create.reference = Some(path),
                    Ok(None) => {}
                    Err(message) => create.error = Some(message.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn recipient(offer: &ArtworkOffer) -> String {
        use crowbar_protocol::lever::CapabilityResolvedTarget as Target;
        let place = |url: &str| {
            let host = url.split_once("://").map_or(url, |(_, rest)| rest);
            host.split('/').next().unwrap_or(host).to_owned()
        };
        match &offer.target {
            Target::Provider {
                provider_name, model, ..
            } => {
                let host = offer.endpoint.as_deref().map_or_default(place);
                format!("{model} at {provider_name} ({host})")
            }
            Target::Harness { name, model, .. } => match model {
                Some(model) => format!("{model} through {name}"),
                None => name.clone(),
            },
        }
    }

    fn sent(&self) -> String {
        let mut parts = vec!["your description".to_owned()];
        if self.match_colors {
            parts.push("six colors of the theme".into());
        }
        if let Some(path) = &self.reference {
            parts.push(file_name(path));
        }
        let last = parts.pop().unwrap_or_default();
        if parts.is_empty() {
            last
        } else {
            format!("{} and {last}", parts.join(", "))
        }
    }

    pub(super) fn render(&self, shape: Shape, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let sends = match &self.offer {
            Offer::Missing(reason) => return self.unavailable(reason, tools),
            Offer::Ready(offer) => format!("Sends {} to {}.", self.sent(), Self::recipient(offer)),
            Offer::Checking => "Checking which Model makes pictures…".to_owned(),
        };
        let tall = shape == Shape::Tall;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(tall, gpui::Styled::flex_1)
            .child(self.prompt_bar(shape, tools))
            .when_some(self.error.clone(), |create, error| create.child(failure(error, p)))
            .when(shape != Shape::Folded || !self.folds(window, cx), |create| {
                create.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(24.))
                        .gap_y(px(4.))
                        .min_h(p.grow(32.))
                        .child(self.match_switch(tools))
                        .child(self.reference(tools))
                        .child(
                            div()
                                .id("generation-sends")
                                .role(Role::Status)
                                .aria_label(sends.clone())
                                .flex_1()
                                .min_w(p.grow(240.))
                                .when(shape != Shape::Folded, |sends| sends.ml(px(-10.)))
                                .text_size(p.interface.px(12.))
                                .line_height(p.interface.line(17.))
                                .text_color(rgb(p.muted))
                                .child(sends),
                        ),
                )
            })
    }

    fn progress(&self, shape: Shape) -> Option<(String, String)> {
        match &self.running {
            Some(running) if running.stopped => Some(("Stopping…".into(), "Stopping…".into())),
            Some(running) => {
                let seconds = running.since.elapsed().as_secs();
                let time = format!("{}:{:02}", seconds / 60, seconds % 60);
                let shown = if shape == Shape::Folded {
                    time
                } else {
                    format!("Making it… {time}")
                };
                Some((format!("Asking {}", running.recipient), shown))
            }
            None if self.stopped.is_some() => Some(("Stopped. Nothing was saved.".into(), "Stopped".into())),
            None => None,
        }
    }

    fn prompt_bar(&self, shape: Shape, tools: &Tools<'_, '_>) -> Div {
        let tall = shape == Shape::Tall;
        let Tools { palette: p, window, cx } = *tools;
        let create = self;
        let focus = create.prompt.focus_handle(cx);
        let focused = focus.is_focused(window);
        let button = match create.running.as_ref() {
            Some(running) => tools
                .link(
                    "cancel-generation",
                    &create.generate,
                    "Cancel",
                    !running.stopped,
                    |this, _, cx| {
                        this.pages.wallpapers.create.cancel(cx);
                    },
                )
                .h(p.grow(34.)),
            None => tools
                .action(
                    "generate-wallpaper",
                    &create.generate,
                    "Generate",
                    ButtonVariant::Primary,
                    create.ready(cx),
                    |this, _, cx| this.pages.wallpapers.generate(cx),
                )
                .h(p.grow(34.))
                .rounded(px(7.)),
        };
        let progress = create.progress(shape).map(|(label, shown)| {
            div()
                .id("generation-status")
                .role(Role::Status)
                .aria_label(label)
                .whitespace_nowrap()
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.muted))
                .child(shown)
        });
        scroll::target(div(), focused)
            .flex()
            .items_end()
            .gap(px(10.))
            .when(tall, |bar| bar.flex_1().min_h(p.grow(92.)))
            .pl(px(14.))
            .pr(px(5.))
            .rounded(px(10.))
            .bg(rgb(p.surface))
            .border_2()
            .border_color(rgb(if focused { p.focus } else { p.line }))
            .when(focused, gpui::Styled::border_dashed)
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(p.grow(44.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .when(tall, |text| text.self_start().items_start())
                    .child(create.prompt.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(p.grow(44.))
                    .children(progress)
                    .child(button),
            )
    }

    fn match_switch(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let on = self.match_colors;
        let focus = &self.colors;
        let focused = focus.is_focused(window);
        let label = "Match current theme colors";
        let row = div()
            .id("match-colors")
            .role(Role::CheckBox)
            .aria_label(label)
            .aria_toggled(toggled(on))
            .track_focus(focus)
            .map(|row| scroll::target(row, focused))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(p.grow(28.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(p.interface.px(13.))
            .when(focused && window.last_input_was_keyboard(), |row| focus_ring(row, p))
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if on { p.accent } else { p.muted }))
                    .when(on, |mark| {
                        mark.bg(rgb(p.accent)).child(p.icon(Icon::Check, p.on_accent, 12.))
                    }),
            )
            .child(label);
        let settings = cx.weak_entity();
        bind_activate(row, true, move |_, cx| {
            let _ = settings.update(cx, |this, cx| {
                let create = &mut this.pages.wallpapers.create;
                create.match_colors = !create.match_colors;
                cx.notify();
            });
        })
    }

    fn reference(&self, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let create = self;
        let (label, name) = match &create.reference {
            Some(path) => {
                let name = file_name(path);
                (name.clone(), format!("Change reference {name}"))
            }
            None => ("Add a reference…".to_owned(), "Add a reference picture".to_owned()),
        };
        let row = div().flex().items_center().gap(px(2.)).min_w_0().ml(px(-10.));
        row.child(
            tools
                .link(
                    "choose-reference",
                    &create.choose,
                    ButtonLabel::leading(Icon::Image, label),
                    true,
                    |_, _, cx| Self::choose_reference(cx),
                )
                .aria_label(name)
                .bg(transparent_black())
                .max_w(p.grow(260.))
                .overflow_hidden(),
        )
        .when(create.reference.is_some(), |row| {
            row.child(
                tools
                    .link(
                        "remove-reference",
                        &create.remove,
                        ButtonLabel::icon(Icon::Close, "Remove reference"),
                        true,
                        |this, _, cx| {
                            this.pages.wallpapers.create.reference = None;
                            cx.notify();
                        },
                    )
                    .bg(transparent_black()),
            )
        })
    }

    fn unavailable(&self, reason: &str, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(8.))
            .py(px(8.))
            .px(px(14.))
            .rounded(px(10.))
            .bg(rgb(p.surface))
            .child(
                div()
                    .id("generation-unavailable")
                    .role(Role::Status)
                    .aria_label(reason.to_owned())
                    .flex_1()
                    .min_w(p.grow(220.))
                    .text_size(p.interface.px(13.))
                    .text_color(rgb(p.muted))
                    .child(reason.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(tools.link(
                        "open-lever-settings",
                        &self.settings,
                        "Lever Settings",
                        true,
                        |this, _, cx| {
                            this.pages.wallpapers.open_lever_settings(cx);
                        },
                    ))
                    .child(
                        tools.link("check-generation", &self.check, "Check again", true, |this, _, cx| {
                            let page = &mut this.pages.wallpapers;
                            page.create.check(&page.appearance.paths, cx);
                            cx.notify();
                        }),
                    ),
            )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    impl Create {
        pub(in super::super) fn pretend_offered(&mut self, ready: bool) {
            let target = crowbar_protocol::lever::CapabilityResolvedTarget::Harness {
                instance: "work".into(),
                name: "Work".into(),
                model: Some("coast-1".into()),
                capability_label: None,
            };
            self.offer = if ready {
                Offer::Ready(ArtworkOffer {
                    offer: "a".repeat(64),
                    target,
                    endpoint: None,
                })
            } else {
                Offer::Missing("Image generation is off.".into())
            };
        }

        pub(in super::super) fn pretend_reference(&mut self, on: bool) {
            self.reference = on.then(|| "/pictures/Coast.png".into());
        }

        pub(in super::super) fn pretend_running(&mut self, on: bool) {
            let Offer::Ready(offer) = &self.offer else { return };
            self.running = on.then(|| Running {
                request: ArtworkGeneration::new(offer, "Dunes".into(), None),
                words: "Dunes".into(),
                recipient: "Work".into(),
                since: Instant::now(),
                stopped: false,
                _clock: Task::ready(()),
            });
        }
    }

    #[test]
    fn a_prompt_with_colors_keeps_the_words_and_adds_only_six_colors() {
        let colors = crowbar_theme::builtin::nord().colors;
        let sent = with_colors("A quiet fjord", &colors);
        assert!(sent.starts_with("A quiet fjord\n\n"));
        let named: Vec<_> = sent
            .match_indices('#')
            .map(|(at, _)| sent[at..at + 7].to_owned())
            .collect();
        let expected = [
            colors.canvas,
            colors.surface,
            colors.text,
            colors.accent,
            colors.ansi[4],
            colors.ansi[5],
        ];
        assert_eq!(named, expected.map(hex));
        assert!(!sent.contains("Nord"));
    }
}
