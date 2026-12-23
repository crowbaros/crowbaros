// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::ThreadRecording;
use crowbar_protocol::viewer::{OpenArgs, Presentation};

fn description(presentation: &Presentation) -> String {
    let location = |page: Option<u32>, at: Option<&str>| {
        page.map(|n| format!(" · Page {n}"))
            .or_else(|| at.map(|t| format!(" · {t}")))
            .unwrap_or_default()
    };
    match presentation {
        Presentation::Open(a) => format!("{}{}", a.paths.join(" · "), location(a.page, a.at.as_deref())),
        Presentation::Compare(a) => format!("{} · {}", a.mode.name(), a.paths.join(" · ")),
        Presentation::Jump(crowbar_protocol::viewer::BoundJump { citation: a, .. }) => format!(
            "Window {}{}{}",
            a.window,
            location(a.page, a.at.as_deref()),
            a.highlight.as_deref().map_or_else(String::new, |q| format!(" · {q}"))
        ),
    }
}

/// Something of a turn that opens in Viewer.
struct Offer<'a> {
    id: &'a str,
    name: &'static str,
    detail: String,
    presentation: Presentation,
}

/// What a recording is of, how long it is and what is heard in it.
fn recorded(recording: &ThreadRecording) -> String {
    let mut words = vec![format!("Recorded {}", recording.what)];
    words.extend(recording.length_words());
    words.extend(recording.sound_words().map(str::to_owned));
    words.join(" · ")
}

#[derive(Default)]
pub(super) enum Launch {
    #[default]
    Ready,
    Opening,
    Failed(String),
}

fn inspect(
    surface: &AgentSurface,
    state: &Entity<Launch>,
    presentation: &Presentation,
    cx: &mut Context<AgentSurface>,
) {
    if matches!(state.read(cx), Launch::Opening) {
        return;
    }
    state.update(cx, |s, _| *s = Launch::Opening);
    cx.notify();
    let state = state.clone();
    let presentation = presentation.clone();
    let launcher = surface.launcher_socket(cx);
    let task = cx
        .background_executor()
        .spawn(async move { crowbar_actions::viewer::inspect(&launcher, presentation) });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |_, cx| {
            state.update(cx, |s, _| {
                *s = match result {
                    Ok(()) => Launch::Ready,
                    Err(e) => Launch::Failed(e.to_string()),
                }
            });
            cx.notify();
        });
    })
    .detach();
}

impl AgentSurface {
    pub(super) fn viewer_offer(
        &self,
        id: &str,
        presentation: Presentation,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let offer = Offer {
            id,
            name: "Inspect in Viewer",
            detail: description(&presentation),
            presentation,
        };
        self.offer(offer, scroll, p, window, cx)
    }

    /// A recording made for the thread, with how long it is and what is heard in it.
    pub(super) fn recording_offer(
        &self,
        id: &str,
        recording: &ThreadRecording,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let presentation = Presentation::Open(OpenArgs {
            paths: recording.path.iter().cloned().collect(),
            page: None,
            at: None,
            target: None,
        });
        let offer = Offer {
            id,
            name: "Open recording",
            detail: recorded(recording),
            presentation,
        };
        self.offer(offer, scroll, p, window, cx)
    }

    fn offer(
        &self,
        Offer {
            id,
            name,
            detail,
            presentation,
        }: Offer<'_>,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = format!("viewer-inspect:{id}");
        let tip = detail.clone();
        let state = window.use_keyed_state(format!("viewer-launch:{id}"), cx, |_, _| Launch::Ready);
        let (status, enabled) = match state.read(cx) {
            Launch::Ready => (None, true),
            Launch::Opening => (Some("Opening…".to_owned()), false),
            Launch::Failed(error) => (Some(error.clone()), true),
        };
        let click = (state, presentation);
        let enter = click.clone();
        let key = click.clone();
        let button = div()
            .id(SharedString::from(control.clone()))
            .role(Role::Button)
            .aria_label(format!("{name}, {detail}"))
            .aria_disabled(!enabled)
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
            .relative()
            .min_h(p.grow(style::CONTROL))
            .max_w_full()
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_M))
            .border_2()
            .border_color(transparent_black())
            .text_size(p.interface.px(style::UI))
            .text_color(rgb(style::accent_ink(p)))
            .font_weight(FontWeight::MEDIUM)
            .focus(move |s| s.border_dashed().border_color(rgb(p.focus)))
            .child(self.thread_control(control))
            .child(name)
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).underline())
                    .on_click(cx.listener(move |this, _, _, cx| inspect(this, &click.0, &click.1, cx)))
            })
            .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                cx.stop_propagation();
                if enabled {
                    inspect(this, &enter.0, &enter.1, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "space" | "enter")
                    && event.keystroke.modifiers == Modifiers::default()
                {
                    cx.stop_propagation();
                    if enabled && !event.is_held {
                        inspect(this, &key.0, &key.1, cx);
                    }
                }
            }));
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .child(div().max_w_full().truncate().text_ellipsis_middle().child(detail))
            .child(reveal_on_focus(button, &[scroll], window, cx))
            .when_some(status, |d, text| {
                d.child(
                    div()
                        .id(SharedString::from(format!("viewer-status:{id}")))
                        .role(Role::Status)
                        .aria_label(text.clone())
                        .text_color(rgb(p.text))
                        .child(text),
                )
            })
    }
}
