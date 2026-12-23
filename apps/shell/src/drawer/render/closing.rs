// SPDX-License-Identifier: MIT

use super::*;
use crate::agent::AgentState;
use crowbar_protocol::lever::{ThreadEnding, ThreadSummary, WindowsClosing};

struct ClosingWords {
    waits: String,
    detail: String,
    keep: &'static str,
    end: &'static str,
    ends: String,
}

pub(super) fn waiting_for_windows(state: &AgentState) -> Option<&ThreadSummary> {
    let front = state.thread().filter(|_| !state.list_view());
    let waiting = || state.threads().iter().filter(|row| row.closing.is_some());
    waiting()
        .find(|row| front == Some(row.thread.as_str()))
        .or_else(|| waiting().next())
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
    let many = closing.count > 1;
    let (done, now) = match closing.end {
        ThreadEnding::Archive => ("archived", "archive"),
        ThreadEnding::Delete => ("deleted", "delete"),
    };
    let project = closing.project.is_some();
    let keep = if project { "Keep project" } else { "Keep thread" };
    if closing.count == 0 {
        let end = match closing.end {
            ThreadEnding::Delete => "Delete thread",
            ThreadEnding::Archive if project => "Archive project",
            ThreadEnding::Archive => "Archive thread",
        };
        let (waits, detail) = if closing.paused {
            (
                format!("The windows have closed, but {subject} was not {done}."),
                format!("Keep it, or {now} it now."),
            )
        } else {
            (
                format!("The windows have closed, but the desktop isn’t answering, so {subject} isn’t {done} yet."),
                "Lever goes on once the desktop answers.".into(),
            )
        };
        return ClosingWords {
            waits,
            detail,
            keep,
            end,
            ends: end.into(),
        };
    }
    let waits = if closing.paused {
        let are = if many { "are" } else { "is" };
        format!("{windows} {are} still open, so {subject} was not {done}.")
    } else {
        format!("{windows} must close before {subject} is {done}.")
    };
    let why = match (closing.paused, closing.asked, many) {
        (true, ..) => "",
        (_, true, false) => "The app may be asking about unsaved work. ",
        (_, true, true) => "The apps may be asking about unsaved work. ",
        (_, false, false) => "Lever couldn’t ask it to close. Close it yourself. ",
        (_, false, true) => "Lever couldn’t ask them to close. Close them yourself. ",
    };
    ClosingWords {
        waits,
        detail: format!("{why}End anyway loses what isn’t saved."),
        keep,
        end: "End anyway",
        ends: format!("End anyway. Unsaved work in {windows} is lost."),
    }
}

impl AgentSurface {
    pub(super) fn closing_notice(
        &self,
        controller: &AgentRenderSnapshot,
        row: &ThreadSummary,
        width: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let state = &controller.state;
        let front = state.thread().filter(|_| !state.list_view());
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
            revision: closing.revision.clone(),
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
        let id = |part: &str| {
            ElementId::from(SharedString::from(format!(
                "{part}:{}:{}",
                row.thread, closing.revision
            )))
        };
        let harmless = closing.count == 0 && closing.end == ThreadEnding::Archive;
        let end = if harmless {
            self.button(id("closing-end"), words.end, answer(true), state.connected(), p, cx)
        } else {
            self.danger_button(id("closing-end"), words.end, answer(true), state.connected(), p, cx)
        };
        Some(
            div()
                .id("closing-notice")
                .when_some(self.closing_notice_shown(), |notice, shown| {
                    notice.track_focus(&shown.panel)
                })
                .role(Role::Status)
                .aria_label(format!("{} {}", words.waits, words.detail))
                .flex_none()
                .px(px(style::column_inset(width)))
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
                        .child(self.button(id("closing-keep"), words.keep, answer(false), state.connected(), p, cx))
                        .child(end.aria_label(words.ends)),
                ),
        )
    }
}
