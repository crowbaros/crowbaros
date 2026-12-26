// SPDX-License-Identifier: MIT

use crate::agent;
use crowbar_actions::time_format::{self, TimeFormat};
use gpui::{
    InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div,
};

pub(super) fn note_label(
    wait: &agent::types::WaitWire,
    scope: &str,
    today: chrono::NaiveDate,
    format: TimeFormat,
) -> Option<impl IntoElement> {
    let note = wait.display_note(|at| wait_when(at, today, format))?;
    Some(note_text(wait, scope, note))
}

pub(super) fn job_label(
    wait: &agent::types::WaitWire,
    today: chrono::NaiveDate,
    format: TimeFormat,
) -> impl IntoElement {
    let jobs = wait.display_jobs(|at| wait_when(at, today, format));
    note_text(wait, "agent", jobs)
}

fn note_text(wait: &agent::types::WaitWire, scope: &str, note: String) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("{scope}-wait-note-{}", wait.wait)))
        .role(Role::Label)
        .aria_label(note.clone())
        .w_full()
        .flex_none()
        .whitespace_normal()
        .child(note)
}

/// When a wait on the clock next comes, in the person's own time.
pub(super) fn wait_when(next: i64, today: chrono::NaiveDate, format: TimeFormat) -> String {
    use chrono::TimeZone;
    let Some(at) = chrono::Local.timestamp_opt(next, 0).single() else {
        return String::new();
    };
    let date = at.date_naive();
    let clock = time_format::clock(format, &at);
    if date == today {
        format!("today at {clock}")
    } else if today.succ_opt() == Some(date) {
        format!("tomorrow at {clock}")
    } else {
        format!("on {} at {clock}", at.format("%a, %b %-d"))
    }
}

/// What a wait waits on, as the strip says it.
pub(super) fn wait_title(wait: &agent::types::WaitWire, today: chrono::NaiveDate, format: TimeFormat) -> String {
    if let Some(calendar) = &wait.calendar {
        return calendar.label(format);
    }
    match (wait.on.as_str(), wait.repeat, wait.next) {
        ("time", false, Some(next)) => {
            let when = wait_when(next, today, format);
            let mut chars = when.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => wait.what.clone(),
            }
        }
        _ => wait.what.clone(),
    }
}
