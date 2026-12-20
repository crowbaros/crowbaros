// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::viewer::Presentation;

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

#[derive(Default)]
pub(super) enum Launch {
    #[default]
    Ready,
    Opening,
    Failed(String),
}

fn inspect(state: &Entity<Launch>, presentation: &Presentation, cx: &mut Context<AgentSurface>) {
    if matches!(state.read(cx), Launch::Opening) {
        return;
    }
    state.update(cx, |s, _| *s = Launch::Opening);
    cx.notify();
    let state = state.clone();
    let presentation = presentation.clone();
    let task = cx
        .background_executor()
        .spawn(async move { crowbar_actions::viewer::inspect(presentation) });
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
        let detail = description(&presentation);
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
            .aria_label(format!("Inspect in Viewer, {detail}"))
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
            .child("Inspect in Viewer")
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).underline())
                    .on_click(cx.listener(move |_, _, _, cx| inspect(&click.0, &click.1, cx)))
            })
            .on_action(cx.listener(move |_, _: &SendMessage, _, cx| {
                cx.stop_propagation();
                if enabled {
                    inspect(&enter.0, &enter.1, cx);
                }
            }))
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "space" | "enter")
                    && event.keystroke.modifiers == Modifiers::default()
                {
                    cx.stop_propagation();
                    if enabled && !event.is_held {
                        inspect(&key.0, &key.1, cx);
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
