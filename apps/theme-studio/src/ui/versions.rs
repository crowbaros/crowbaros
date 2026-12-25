// SPDX-License-Identifier: MIT

use super::{
    Action, Job, Key, Page, Studio, WorkingTheme,
    controls::{Control, Look, RADIUS, quiet, status},
};
use crowbar_actions::appearance::install::{Edition, Operation, ThemeUpdateArgs, UpdateReport};
use crowbar_ui::{UiPalette, compact};
use gpui::{prelude::*, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Open,
    Back,
    Choose,
    Pin,
    Rollback,
    Accept,
}

pub(super) struct Workspace {
    args: ThemeUpdateArgs,
    report: UpdateReport,
}

impl Workspace {
    pub(super) fn failed(&mut self) {
        self.report.review = None;
    }

    fn buttons(&self) -> Vec<(Command, &'static str)> {
        let report = &self.report;
        if report.operation != Operation::Inspect {
            let label = if report.operation == Operation::Update {
                "Accept update"
            } else {
                report.operation.label()
            };
            return report.review.iter().map(|_| (Command::Accept, label)).collect();
        }
        let pin = if report.pinned {
            "Unpin…"
        } else {
            "Pin this version…"
        };
        let mut buttons = vec![(Command::Choose, "Choose update…"), (Command::Pin, pin)];
        if !report.pinned && report.previous.is_some() {
            buttons.push((Command::Rollback, "Roll back…"));
        }
        buttons
    }
}

pub(super) fn open(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let entry = s.theme().and_then(WorkingTheme::id).and_then(|id| s.library.entry(id));
    let store = s.paths.theme_store();
    let Some(id) = entry.and_then(|entry| store.release_id(&entry.theme)) else {
        return;
    };
    let args = ThemeUpdateArgs {
        id: id.to_owned(),
        proposal: None,
        accept: None,
    };
    s.run(Job::Versions(args), w, cx);
}

pub(super) fn show(
    s: &mut Studio,
    args: ThemeUpdateArgs,
    report: UpdateReport,
    w: &mut Window,
    cx: &mut Context<Studio>,
) {
    if report.accepted {
        s.leave_page(w, cx);
        let done = match report.operation {
            Operation::Pin => "This version stays until you unpin it.",
            Operation::Unpin => "Unpinned. You can update again.",
            Operation::Rollback => "Rolled back.",
            _ => "Updated.",
        };
        let changed = !matches!(report.operation, Operation::Pin | Operation::Unpin);
        if changed && desktop_waits(s, &args.id) {
            s.say(format!("{done} Apply to update the desktop."));
        } else {
            s.say(done);
        }
    } else {
        s.enter_page(Page::Versions(Box::new(Workspace { args, report })));
        s.focus_on(Key::Back, w, cx);
    }
}

fn desktop_waits(s: &Studio, release: &str) -> bool {
    let store = s.paths.theme_store();
    s.active.as_deref().is_some_and(|id| {
        let entry = s.library.entry(id);
        entry.is_some_and(|entry| store.release_id(&entry.theme) == Some(release)) && s.desktop_waits(id)
    })
}

pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(Page::Versions(page)) = &s.page else { return };
    let mut args = page.args.clone();
    if command == Command::Back {
        s.leave_page(w, cx);
        return;
    }
    if !page.buttons().iter().any(|(key, _)| *key == command) {
        return;
    }
    let (pinned, code) = (page.report.pinned, page.report.review.clone());
    s.quiet();
    match command {
        Command::Choose => s.pick(
            "Review",
            Key::Version(command),
            move |file| Job::ReviewUpdate(args.id, file),
            w,
            cx,
        ),
        Command::Pin | Command::Rollback => {
            let proposal = if command == Command::Rollback {
                "rollback"
            } else if pinned {
                "unpin"
            } else {
                "pin"
            };
            args.proposal = Some(proposal.into());
            s.run(Job::Versions(args), w, cx);
        }
        Command::Accept => {
            args.accept = code;
            s.run(Job::Versions(args), w, cx);
        }
        Command::Open | Command::Back => (),
    }
}

fn source(item: &Edition) -> String {
    if item.author.is_empty() {
        item.origin()
    } else {
        format!("{} · {}", item.author, item.origin())
    }
}

fn edition(label: &'static str, item: &Edition, p: UiPalette) -> Div {
    let title = format!("{label} · {}", item.version.as_deref().unwrap_or("no version"));
    let swatches = item
        .swatches
        .map(|color| compact::color_sample(p, color).flex_1().h(px(24.)).rounded(px(4.)));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(16.))
        .rounded(px(RADIUS + 2.))
        .bg(rgb(p.surface))
        .child(status(label, p, title).font_weight(p.interface.emphasis()))
        .child(div().w_full().flex().gap(px(4.)).children(swatches))
        .child(quiet(p, source(item)))
}

fn digest(label: &str, item: &Edition) -> String {
    let bytes = item
        .sha256
        .as_bytes()
        .chunks(8)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(" ");
    format!("{label} SHA-256 · {bytes}")
}

pub(super) fn body(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(Page::Versions(page)) = &s.page else {
        return div();
    };
    let report = &page.report;
    let inspect = report.operation == Operation::Inspect;
    let title = if inspect {
        report.current.name.clone()
    } else {
        format!("{} · {}", report.operation.label(), report.current.name)
    };
    let note = if inspect && report.pinned {
        "Pinned. Unpin it to update or roll back. You can still compare releases."
    } else if inspect {
        "Compare this release with a newer one on this computer before you take it."
    } else {
        "The desktop stays as it is until you apply the theme."
    };
    let other = if inspect {
        report.previous.as_ref().map(|item| ("Previous", item))
    } else {
        report.proposed.as_ref().map(|item| ("Proposed", item))
    };
    let mut column = div().flex().flex_col().gap(px(20.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                status("release-title", p, title)
                    .text_size(p.interface.px(16.))
                    .font_weight(p.interface.emphasis()),
            )
            .child(quiet(p, note)),
    );
    if !report.conflicts.is_empty() {
        column = column.child(status("release-conflicts", p, report.conflicts.join("\n")).text_color(rgb(p.danger)));
    }
    column = column.child(
        div()
            .flex()
            .gap(px(12.))
            .when(s.layout.narrower_than(520.), Styled::flex_col)
            .child(edition("Current", &report.current, p))
            .children(other.map(|(label, item)| edition(label, item, p))),
    );
    for (title, id, items) in [
        ("Missing in this release", "release-missing", &report.missing),
        ("Changes", "release-changes", &report.changes),
    ] {
        if !items.is_empty() {
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().font_weight(p.interface.emphasis()).child(title))
                    .child(status(id, p, items.join("\n"))),
            );
        }
    }
    let mut metadata = vec![
        format!("Theme · {}   Family · {}", report.id, report.current.family),
        digest("Current", &report.current),
    ];
    if let Some((label, item)) = other {
        metadata.push(digest(label, item));
    }
    let metadata = metadata.join("\n");
    let mut actions = div().flex().flex_wrap().gap(px(8.));
    for (key, name) in page.buttons() {
        let look = match key {
            Command::Accept | Command::Choose => Look::Primary,
            _ => Look::Tinted,
        };
        let control = Control::text(Key::Version(key), name, Action::Version(key))
            .look(look)
            .follow();
        actions = actions.child(control.draw(&mut s.controls, p, w, cx));
    }
    column.child(actions).child(
        status("release-digests", p, metadata)
            .text_color(rgb(p.muted))
            .text_size(p.interface.px(12.)),
    )
}
