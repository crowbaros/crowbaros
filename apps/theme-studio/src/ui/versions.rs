// SPDX-License-Identifier: MIT

use super::{Action, ControlSpec, Job, Section, Studio, StudioControl as Control};
use crowbar_actions::appearance::install::{Edition, Operation, ThemeUpdateArgs, UpdateReport};
use crowbar_ui::{ButtonLabel, FocusPool, Icon, UiPalette, compact};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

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
    pub(super) fn new(args: ThemeUpdateArgs, report: UpdateReport) -> Self {
        Self { args, report }
    }

    pub(super) fn failed(&mut self) {
        self.report.review = None;
    }

    fn buttons(&self) -> Vec<(Command, &'static str, Option<Icon>)> {
        let report = &self.report;
        if report.operation == Operation::Inspect {
            let mut buttons = vec![
                (Command::Back, "Back to themes", Some(Icon::ArrowLeft)),
                (Command::Choose, "Choose update…", None),
                (
                    Command::Pin,
                    if report.pinned {
                        "Unpin version…"
                    } else {
                        "Pin version…"
                    },
                    Some(Icon::Pin),
                ),
            ];
            if !report.pinned && report.previous.is_some() {
                buttons.push((Command::Rollback, "Roll back…", Some(Icon::Undo)));
            }
            buttons
        } else {
            let mut buttons = vec![(Command::Back, "Cancel", None)];
            if report.review.is_some() {
                let label = if report.operation == Operation::Update {
                    "Accept update"
                } else {
                    report.operation.label()
                };
                buttons.push((Command::Accept, label, None));
            }
            buttons
        }
    }

    pub(super) fn tab(
        &self,
        backwards: bool,
        controls: &mut FocusPool<Control>,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let handles = self
            .buttons()
            .into_iter()
            .map(|(key, _, _)| controls.handle(Control::Version(key), cx))
            .collect::<Vec<_>>();
        let n = handles.len();
        let index = handles.iter().position(|h| h.is_focused(w)).unwrap_or(0);
        handles[(index + if backwards { n - 1 } else { 1 }) % n].focus(w, cx);
    }

    pub(super) fn open(studio: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
        if studio.library.section != Section::Themes {
            return;
        }
        let Some(theme) = studio.library.themes.get(studio.library.index) else {
            return;
        };
        let Some(id) = studio.paths.theme_store().release_id(theme) else {
            return;
        };
        studio.run_job(
            Job::Versions(ThemeUpdateArgs {
                id: id.to_owned(),
                proposal: None,
                accept: None,
            }),
            w,
            cx,
        );
    }

    pub(super) fn show(self, studio: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
        studio.message.clear();
        studio.error = false;
        if self.report.accepted {
            studio.versions = None;
            studio.refresh_accent(cx);
            let family = studio
                .library
                .themes
                .get(studio.library.index)
                .and_then(|theme| studio.paths.theme_store().release_id(theme));
            if family != Some(self.report.id.as_str()) {
                studio.library.reveal(Section::Themes, Some(&self.report.id));
            }
            studio.browse(Section::Themes, w, cx);
            studio.message = match self.report.operation {
                Operation::Pin => "Version pinned.",
                Operation::Unpin => "Version unpinned.",
                Operation::Rollback => "Rolled back. Apply separately.",
                _ => "Updated. Apply separately.",
            }
            .into();
        } else {
            studio.versions = Some(self);
            studio.decision_scroll = ScrollHandle::new();
            studio.controls.handle(Control::Version(Command::Back), cx).focus(w, cx);
        }
    }

    pub(super) fn command(studio: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
        let Some(page) = &studio.versions else { return };
        if !page.buttons().iter().any(|(key, _, _)| *key == command) {
            return;
        }
        let mut args = page.args.clone();
        studio.message.clear();
        studio.error = false;
        match command {
            Command::Back => {
                studio.versions = None;
                studio.browse(Section::Themes, w, cx);
            }
            Command::Choose => {
                studio.pick_file(
                    "Review",
                    Control::Version(command),
                    move |file| Job::ReviewUpdate(args.id, file),
                    w,
                    cx,
                );
            }
            Command::Pin | Command::Rollback => {
                let proposal = if command == Command::Rollback {
                    "rollback"
                } else if page.report.pinned {
                    "unpin"
                } else {
                    "pin"
                };
                args.proposal = Some(proposal.into());
                studio.run_job(Job::Versions(args), w, cx);
            }
            Command::Accept => {
                let Some(code) = &page.report.review else { return };
                args.accept = Some(code.clone());
                studio.run_job(Job::Versions(args), w, cx);
            }
            Command::Open => return,
        }
        cx.notify();
    }
}

fn status(id: &'static str, text: String, p: UiPalette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w_0()
        .flex_none()
        .text_size(p.interface.px(13.))
        .line_height(p.interface.line(21.))
        .child(text)
}

fn source(item: &Edition) -> String {
    if item.author.is_empty() {
        item.origin()
    } else {
        format!("{} · {}", item.author, item.origin())
    }
}

fn edition(label: &'static str, item: &Edition, p: UiPalette, wide: bool) -> Div {
    let version = item.version.as_deref().unwrap_or("Unversioned");
    let title = format!("{label} · {version}");
    let heading = if wide {
        status(label, title, p)
    } else {
        status(label, format!("{label}\n{version}"), p)
            .aria_label(title)
            .text_size(p.interface.px(12.))
            .line_height(p.interface.line(17.))
    };
    let colors = div()
        .w_full()
        .flex()
        .gap(px(if wide { 4. } else { 2. }))
        .children(item.swatches.into_iter().map(|color| {
            compact::color_sample(p, color)
                .flex_1()
                .h(px(if wide { 23. } else { 12. }))
                .rounded(px(3.))
        }));
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(4.))
        .rounded(px(10.))
        .bg(rgb(p.surface))
        .when(wide, |d| d.p(px(16.)))
        .when(!wide, |d| d.p(px(4.)).gap(px(2.)))
        .child(heading.font_weight(p.interface.emphasis()))
        .child(colors)
        .when(wide, |d| {
            let id = if label == "Current" {
                "current-source"
            } else {
                "other-source"
            };
            d.child(status(id, source(item), p).text_color(rgb(p.muted)))
        })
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

fn body(studio: &Studio, page: &Workspace, w: &Window) -> Div {
    let report = &page.report;
    let p = studio.palette;
    let wide = w.viewport_size().width >= px(525.);
    let inspect = report.operation == Operation::Inspect;
    let title = match report.operation {
        Operation::Inspect => format!(
            "{} · {}",
            report.current.name,
            if report.pinned { "Pinned" } else { "Versions" }
        ),
        other => format!("{} · {}", other.label(), report.current.name),
    };
    let mut text = div()
        .w_full()
        .max_w(px(704.))
        .flex_none()
        .flex()
        .flex_col()
        .when(wide, |d| d.px(px(24.)).py(px(20.)).gap(px(12.)))
        .when(!wide, |d| d.px(px(8.)).py(px(4.)).gap(px(4.)));
    let heading = div()
        .text_size(p.interface.px(if wide { 22. } else { 15. }))
        .font_weight(p.interface.emphasis())
        .child(title);
    if studio.error || studio.busy {
        let notice = status("release-notice", studio.message.clone(), p).font_weight(p.interface.emphasis());
        text = if wide {
            text.child(heading).child(notice)
        } else {
            text.child(notice).child(heading)
        };
    } else {
        text = text.child(heading);
    }
    let note = if inspect && report.pinned {
        "Unpin to update or roll back. You can still compare releases."
    } else if inspect {
        "Choose a local theme.json to compare releases. Apply separately in Themes."
    } else {
        "Desktop unchanged. Apply separately in Themes."
    };
    let intro = || status("release-intro", note.into(), p).text_color(rgb(p.muted));
    if wide {
        text = text.child(intro());
    }
    if !report.conflicts.is_empty() {
        text =
            text.child(status("release-conflicts", report.conflicts.join("\n"), p).font_weight(p.interface.emphasis()));
    }
    let other = if inspect {
        report.previous.as_ref().map(|item| ("Previous", item))
    } else {
        report.proposed.as_ref().map(|item| ("Proposed", item))
    };
    let cards = div()
        .flex()
        .flex_none()
        .gap(px(if wide { 8. } else { 4. }))
        .child(edition("Current", &report.current, p, wide))
        .when_some(other, |d, (label, item)| d.child(edition(label, item, p, wide)));
    text = text.child(cards);
    if !wide {
        let current = source(&report.current);
        let origins = match other {
            Some((label, item)) if source(item) != current => {
                format!("Current · {current}\n{label} · {}", source(item))
            }
            _ => current,
        };
        text = text
            .child(status("release-sources", origins, p).text_color(rgb(p.muted)))
            .child(intro());
    }
    for (title, id, items) in [
        ("Missing in this release", "release-missing", &report.missing),
        ("Changes", "release-changes", &report.changes),
    ] {
        if !items.is_empty() {
            text = text
                .child(div().font_weight(p.interface.emphasis()).child(title))
                .child(status(id, items.join("\n"), p));
        }
    }
    let mut metadata = vec![
        format!("Catalog ID · {}   Family · {}", report.id, report.current.family),
        digest("Current", &report.current),
    ];
    if let Some((label, item)) = other {
        metadata.push(digest(label, item));
    }
    text.child(
        status("release-digests", metadata.join("\n"), p)
            .text_color(rgb(p.muted))
            .text_size(p.interface.px(12.)),
    )
}

pub(super) fn panel(studio: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> (Div, Div) {
    let Some(page) = &studio.versions else {
        return (div(), div());
    };
    let p = studio.palette;
    let compact = w.viewport_size().width < px(585.);
    let tiny = w.viewport_size().width < px(320.);
    let content = body(studio, page, w);
    let view = div()
        .id("release-comparison")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&studio.decision_scroll)
        .child(div().w_full().flex().flex_col().items_center().child(content));
    let mut actions = div()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .gap(px(4.))
        .when(compact, |d| d.p(px(4.)))
        .when(!compact, |d| d.p(px(12.)).gap(px(8.)))
        .bg(rgb(p.surface));
    for (key, name, icon) in page.buttons() {
        let label = match icon {
            Some(icon) if compact => ButtonLabel::icon(icon, name),
            Some(icon) => ButtonLabel::leading(icon, name),
            None if tiny && key == Command::Choose => "Update…".into(),
            None if tiny && name == "Accept update" => "Accept".into(),
            None => name.into(),
        };
        let button = ControlSpec::new(
            format!("versions-{key:?}"),
            Control::Version(key),
            label,
            Action::Version(key),
        )
        .enabled(!studio.busy)
        .primary(key == Command::Accept)
        .draw(&mut studio.controls, p, false, w, cx)
        .aria_label(name)
        .when(compact, |b| b.px(px(4.)).h(px(30.)))
        .when(compact && icon.is_some(), |b| b.w(px(30.)).px_0())
        .when(tiny, |b| b.text_size(p.interface.px(12.)))
        .tooltip(move |w, cx| Tooltip::new(name).build(w, cx));
        actions = actions.child(button);
    }
    (
        div(),
        div().flex_1().min_h_0().flex().flex_col().child(view).child(actions),
    )
}
