// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::lever::{ThreadEnding, WindowsClosing};

struct ClosingWords {
    waits: String,
    detail: &'static str,
    keep: &'static str,
    end: String,
}

fn named(closing: &WindowsClosing) -> String {
    let more = closing.count.saturating_sub(closing.windows.len());
    let more = match more {
        0 => None,
        1 => Some("1 more window".to_owned()),
        n => Some(format!("{n} more windows")),
    };
    let mut parts: Vec<String> = closing.windows.iter().cloned().chain(more).collect();
    match parts.pop() {
        None => "A window".into(),
        Some(last) if parts.is_empty() => last,
        Some(last) => format!("{} and {last}", parts.join(", ")),
    }
}

fn words(closing: &WindowsClosing, subject: &str) -> ClosingWords {
    let windows = named(closing);
    let done = match closing.end {
        ThreadEnding::Archive => "archived",
        ThreadEnding::Delete => "deleted",
    };
    ClosingWords {
        waits: format!("{windows} must close before {subject} is {done}."),
        detail: match (closing.asked, closing.count > 1) {
            (true, false) => "The app may be asking about unsaved work. End anyway loses what isn’t saved.",
            (true, true) => "The apps may be asking about unsaved work. End anyway loses what isn’t saved.",
            (false, false) => "Lever couldn’t ask it to close. Close it yourself. End anyway loses what isn’t saved.",
            (false, true) => {
                "Lever couldn’t ask them to close. Close them yourself. End anyway loses what isn’t saved."
            }
        },
        keep: if closing.project.is_some() {
            "Keep project"
        } else {
            "Keep thread"
        },
        end: format!("End anyway. Unsaved work in {windows} is lost."),
    }
}

impl AgentSurface {
    pub(super) fn closing_notice(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let state = &controller.state;
        let front = state.thread().filter(|_| !state.list_view());
        let waiting = || state.threads().iter().filter(|row| row.closing.is_some());
        let row = waiting()
            .find(|row| front == Some(row.thread.as_str()))
            .or_else(|| waiting().next())?;
        let closing = row.closing.as_deref()?;
        let project = closing.project.as_deref();
        let subject = match project {
            Some(id) => controller
                .project
                .get(id)
                .map_or_else(|| "the project".into(), |project| project.name.clone()),
            None if front == Some(row.thread.as_str()) => "this thread".into(),
            None => format!("“{}”", rows::row_title_or_untitled(&row.title)),
        };
        let words = words(closing, &subject);
        let answer = |end| ThreadAction::AnswerClosing {
            thread: row.thread.clone(),
            end,
        };
        let line = |text: SharedString, color| {
            div()
                .w_full()
                .text_size(p.interface.px(style::UI))
                .line_height(p.interface.line(20.))
                .text_color(rgb(color))
                .child(text)
        };
        Some(
            div()
                .id("closing-notice")
                .role(Role::Status)
                .aria_label(format!("{} {}", words.waits, words.detail))
                .flex_none()
                .px(px(style::GUTTER))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .bg(rgb(p.elevated()))
                .child(line(words.waits.into(), p.text))
                .child(line(words.detail.into(), p.muted))
                .child(
                    div()
                        .pt(px(4.))
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(self.button("closing-keep", words.keep, answer(false), state.connected(), p, cx))
                        .child(
                            self.danger_button("closing-end", "End anyway", answer(true), state.connected(), p, cx)
                                .aria_label(words.end),
                        ),
                ),
        )
    }
}
