use super::widgets::{
    WidgetCtx, ghost_action, input_field, message, mono_value, named_action, page, page_title, section_title,
    settings_group, settings_row, subtle_button,
};
use super::{LeverSettingsView as View, PageId};
use crate::backend::home::{Answer, Pending, Query, Source};
use crate::backend::{BackendError, LeverBackend};
use crowbar_protocol::lever::{DefinitionKind, FleetMachine, HomeReview, ReviewHome, definition_preview};
use crowbar_ui::{FONT_MONO, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, Div, Focusable, Role, Task, Window, div, prelude::*, px, rgb};

#[cfg(test)]
mod tests;

const OPEN: &str = "paired-home-open";
const BACK: &str = "paired-home-back";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Machines,
    Inspect,
    Compare,
    Save,
}

impl Activity {
    fn label(self) -> &'static str {
        match self {
            Self::Machines => "Reading paired machines…",
            Self::Inspect => "Checking the offer…",
            Self::Compare => "Reading both versions…",
            Self::Save => "Saving…",
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    project: Option<String>,
    machines: Vec<Source>,
    files: Option<Vec<ReviewHome>>,
    selected: usize,
    comparison: Option<Box<Pending>>,
    feedback: Option<(String, bool)>,
    unconfirmed: bool,
    busy: Option<Activity>,
    task: Option<Task<()>>,
}

impl Session {
    pub(super) fn saving(&self) -> bool {
        self.busy == Some(Activity::Save)
    }

    pub(super) fn reading(&self) -> bool {
        self.files.is_some()
    }

    pub(super) fn current(&self, view: &View) -> bool {
        if self.saving() || self.unconfirmed {
            return true;
        }
        view.state.connected
            && match &self.project {
                Some(id) => view.state.page == PageId::Projects && view.projects.current().is_some_and(|p| p.id == *id),
                None => view.state.page == PageId::General,
            }
    }
}

fn file_key(index: usize) -> String {
    format!("paired-home-file-{index}")
}

impl View {
    fn open_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dropdown = None;
        let project = if self.state.page == PageId::Projects {
            let Some(project) = self.projects.current() else { return };
            Some(project.id.clone())
        } else {
            None
        };
        self.paired_home = Some(Session {
            project: project.clone(),
            ..Session::default()
        });
        self.home_address.update(cx, crowbar_ui::TextInput::clear);
        self.home_work(Activity::Machines, window, cx, move |backend| {
            backend.paired_home(Query::Machines(project))
        });
    }

    pub(super) fn back_from_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.paired_home.as_mut() else {
            return;
        };
        if session.saving() {
            return;
        }
        session.task = None;
        let cancelled = session.busy.take();
        session.feedback = None;
        let focus = if session.comparison.take().is_some() || cancelled == Some(Activity::Compare) {
            let key = file_key(session.selected);
            self.focus_for(key, cx)
        } else if session.files.take().is_some() || cancelled == Some(Activity::Inspect) {
            self.home_address.focus_handle(cx)
        } else {
            self.paired_home = None;
            if self.state.connected && (self.state.page != PageId::Projects || self.projects.current().is_some()) {
                self.focus_for(OPEN, cx)
            } else {
                self.root_focus.clone()
            }
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    fn home_work(
        &mut self,
        progress: Activity,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn LeverBackend) -> Result<Answer, BackendError> + Send + 'static,
    ) {
        let Some(session) = self.paired_home.as_mut().filter(|s| s.busy.is_none()) else {
            return;
        };
        session.busy = Some(progress);
        session.feedback = None;
        let backend = self.backend.clone();
        session.task = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { work(backend.as_ref()) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.home_answer(answer, window, cx));
        }));
        window.focus(&self.focus_for(BACK, cx), cx);
        cx.notify();
    }

    fn home_answer(&mut self, answer: Result<Answer, BackendError>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.paired_home.as_mut() else {
            return;
        };
        let saving = session.saving();
        session.busy = None;
        let mut focus = None;
        match answer {
            Err(error @ (BackendError::Disconnected(_) | BackendError::Transport(_))) if saving => {
                session.unconfirmed = true;
                session.files = None;
                session.machines.clear();
                session.feedback = Some((error.to_string(), true));
            }
            Err(error) => session.feedback = Some((error.to_string(), true)),
            Ok(Answer::Machines(sources)) => {
                session.machines = sources;
                if !session.machines.is_empty() {
                    focus = Some(self.home_address.focus_handle(cx));
                }
            }
            Ok(Answer::Files(files)) => session.files = Some(files),
            Ok(Answer::Compared(pending)) => session.comparison = Some(pending),
            Ok(Answer::Saved {
                path,
                revision,
                removed,
            }) => {
                let action = if removed { "Removed" } else { "Saved" };
                session.feedback = Some((format!("{action} {path} at {revision}."), false));
                let editor = match path.kind() {
                    DefinitionKind::Role | DefinitionKind::Team => &self.saved_delegates,
                    _ => &self.instructions,
                };
                editor.update(cx, super::instructions::Instructions::reload);
            }
        }
        if saving {
            window.focus(&self.focus_for(BACK, cx), cx);
        } else if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn inspect_home(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.home_address.read(cx).text().trim().parse::<std::net::SocketAddr>();
        let Some(address) = address.ok().filter(|at| at.port() != 0 && !at.ip().is_unspecified()) else {
            if let Some(session) = &mut self.paired_home {
                session.feedback = Some((
                    "Enter the other machine’s IP address and port from fleet share-home.".into(),
                    true,
                ));
            }
            window.focus(&self.home_address.focus_handle(cx), cx);
            cx.notify();
            return;
        };
        self.home_work(Activity::Inspect, window, cx, move |backend| {
            backend.paired_home(Query::Inspect(Box::new(source), address))
        });
    }

    fn compare_home(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.paired_home else { return };
        let Some(request) = session.files.as_ref().and_then(|files| files.get(index)).cloned() else {
            return;
        };
        session.selected = index;
        self.home_work(Activity::Compare, window, cx, move |backend| {
            backend.paired_home(Query::Compare(Box::new(request)))
        });
    }

    fn save_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.paired_home.as_mut().and_then(|s| s.comparison.take()) else {
            return;
        };
        let Some(path) = pending.review.request.target() else {
            return;
        };
        let removed = pending.review.incoming.is_none();
        self.home_work(Activity::Save, window, cx, move |_| {
            let revision = (pending.save)()?;
            Ok(Answer::Saved {
                path,
                revision,
                removed,
            })
        });
    }
}

pub(super) fn entry(view: &View, window: &Window, cx: &mut Context<View>) -> Div {
    let focus = view.focus_for(OPEN, cx);
    let label = if view.state.page == PageId::Projects {
        "Review definitions from a linked project."
    } else {
        "Review global, machine and harness definitions."
    };
    settings_row(
        "From a paired machine",
        Some(label),
        subtle_button(
            OPEN,
            "Review…",
            false,
            false,
            view.state.connected,
            WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
            view.action_cb(cx, View::open_home),
        )
        .aria_label("Review definitions from a paired machine"),
        view.palette,
    )
}

fn identity(machine: &FleetMachine) -> String {
    format!("{} · {}", machine.name, machine.id.0)
}

fn note(text: impl Into<String>, palette: UiPalette) -> Div {
    div()
        .min_w_0()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .text_color(rgb(palette.muted))
        .child(text.into())
}

fn machines(view: &View, session: &Session, window: &Window, cx: &mut Context<View>) -> Div {
    let palette = view.palette;
    let Some(first) = session.machines.first() else {
        if session.feedback.is_some() || session.busy.is_some() {
            return div();
        }
        let hint = if session.project.is_some() {
            "No paired machine has a link to this project. Review and link its folders with crowbar-agent fleet link."
        } else {
            "No paired machines. Start with crowbar-agent fleet offer in a terminal."
        };
        return note(hint, palette);
    };
    let mut list = settings_group(palette);
    for (index, source) in session.machines.iter().cloned().enumerate() {
        let key = format!("paired-home-machine-{index}");
        let focus = view.focus_for(&key, cx);
        let name = identity(&source.pair.peer);
        let title = match &source.link {
            Some(link) => format!("{} · {}", source.pair.peer.name, link.name),
            None => source.pair.peer.name.clone(),
        };
        let detail = source.pair.peer.id.0.clone();
        list = list.child(settings_row(
            title,
            Some(&detail),
            named_action(
                key,
                "Inspect",
                format!("Inspect offer from {name}"),
                false,
                session.busy.is_none(),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.inspect_home(source.clone(), window, cx);
                }),
            ),
            palette,
        ));
    }
    let address = div().flex().flex_col().gap(px(8.))
        .child(section_title("Sharing address", palette))
        .child(note("Start crowbar-agent fleet share-home on the other machine. Enter the address it shows and choose the matching machine ID.", palette))
        .child(input_field(view.home_address.clone()));
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(address)
        .child(list)
        .child(mono_value(
            format!("This machine · {}", identity(&first.pair.local)),
            palette,
        ))
}

fn files(view: &View, entries: &[ReviewHome], window: &Window, cx: &mut Context<View>) -> Div {
    let palette = view.palette;
    let Some(first) = entries.first() else {
        return note(
            "No matching definitions in this offer. Use Projects for a linked project or General for other scopes.",
            palette,
        );
    };
    let mut list = settings_group(palette);
    for (index, request) in entries.iter().enumerate() {
        let Some(path) = request.target() else { continue };
        let key = file_key(index);
        let focus = view.focus_for(&key, cx);
        let action = if request.file.entry().is_some_and(|e| e.removed_at.is_some()) {
            "Review removal"
        } else {
            "Review"
        };
        let source = &request.file.path;
        let detail = (source != &path).then(|| format!("Here · {path}"));
        list = list.child(settings_row(
            mono_value(source.to_string(), palette),
            detail.as_deref(),
            named_action(
                key,
                action,
                format!("{action} {source}"),
                false,
                true,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| this.compare_home(index, window, cx)),
            ),
            palette,
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(mono_value(identity(&first.destination.pair.peer), palette))
        .child(mono_value(
            format!("Revision {}", first.file.offer.selection.revision),
            palette,
        ))
        .child(note(
            "Choose a definition to compare. Each save has its own entry in local history.",
            palette,
        ))
        .child(list)
}

fn version(title: &'static str, path: String, revision: Option<&str>, text: Option<&str>, palette: UiPalette) -> Div {
    let mut group = settings_group(palette)
        .px(px(16.))
        .py(px(12.))
        .gap(px(6.))
        .child(section_title(title, palette))
        .child(mono_value(path, palette));
    if let Some(revision) = revision {
        group = group.child(mono_value(revision.to_owned(), palette));
    }
    if let Some(text) = text {
        let shown = definition_preview(text);
        let ending = if text.ends_with('\n') {
            "Final line break"
        } else {
            "No final line break"
        };
        group
            .child(
                div()
                    .id(format!("paired-home-text-{title}"))
                    .role(Role::Label)
                    .aria_label(shown.clone())
                    .font_family(FONT_MONO)
                    .text_size(palette.mono.px(TEXT_TECHNICAL))
                    .line_height(palette.mono.line(18.))
                    .text_color(rgb(palette.text))
                    .child(shown),
            )
            .child(note(format!("{} bytes · {ending}", text.len()), palette))
    } else {
        group.child(note("No saved definition.", palette))
    }
}

fn compare(view: &View, review: &HomeReview, window: &Window, cx: &mut Context<View>) -> Div {
    let palette = view.palette;
    let Some(target) = review.request.target() else {
        return div();
    };
    let file = &review.request.file;
    let source = &file.offer.owner.local;
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(mono_value(format!("From {}", identity(source)), palette))
        .child(version(
            "Saved here",
            target.to_string(),
            review.local_revision.as_deref(),
            review.local_text.as_deref(),
            palette,
        ))
        .child(version(
            "From the other machine",
            file.path.to_string(),
            Some(&file.offer.selection.revision),
            review.incoming.as_deref(),
            palette,
        ));
    if let Some(at) = file.entry().and_then(|entry| entry.removed_at.as_ref()) {
        body = body.child(mono_value(format!("Removed at {at}"), palette));
    }
    if review.local_text == review.incoming {
        return body.child(message(
            "paired-home-match",
            "Already the same. Nothing to save.".into(),
            palette.muted,
            palette,
        ));
    }
    let remove = review.incoming.is_none();
    let (label, notice) = if remove {
        (
            "Remove here",
            "This definition was removed on the other machine. The local version will stay in history.",
        )
    } else if review.local_text.is_some() {
        (
            "Replace here",
            "The versions differ. Keep the local version or replace it and keep both in local history.",
        )
    } else {
        (
            "Save here",
            "Review the full text before saving. The new definition will be part of local history.",
        )
    };
    body = body.child(note(notice, palette));
    if !remove && target.kind() == DefinitionKind::Project {
        body = body.child(note("Saving project choices leaves this project unchanged. Use fleet use-project with --from-local to apply them separately.", palette));
    }
    if target.kind() == DefinitionKind::Skill {
        let detail = if remove {
            "A running harness keeps the skill version it started with."
        } else {
            "A supported harness can read this skill after its next start if it applies. Saving it grants no new access."
        };
        body = body.child(note(detail, palette));
    }
    let keep = view.focus_for("paired-home-skip", cx);
    let save = view.focus_for("paired-home-save", cx);
    body.child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(ghost_action(
                "paired-home-skip",
                "Skip",
                false,
                true,
                WidgetCtx::new(&keep, keep.is_focused(window), palette),
                view.action_cb(cx, View::back_from_home),
            ))
            .child(subtle_button(
                "paired-home-save",
                label,
                !remove,
                remove,
                true,
                WidgetCtx::new(&save, save.is_focused(window), palette),
                view.action_cb(cx, View::save_home),
            )),
    )
}

pub(super) fn render(view: &View, session: &Session, window: &Window, cx: &mut Context<View>) -> Div {
    let palette = view.palette;
    let back = view.focus_for(BACK, cx);
    let header = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .items_center()
        .child(ghost_action(
            BACK,
            "Back",
            false,
            !session.saving(),
            WidgetCtx::new(&back, back.is_focused(window), palette),
            view.action_cb(cx, View::back_from_home),
        ))
        .child(page_title("Shared definitions", palette));
    let mut body = page(&view.state, palette).child(header);
    if let Some(local) = &session.project
        && let Some(project) = view.projects.current()
        && project.id == *local
    {
        body = body.child(note(format!("Receiving project · {} · {local}", project.name), palette));
    }
    if let Some(progress) = session.busy {
        let label = if session.saving()
            && let Some(path) = session
                .files
                .as_ref()
                .and_then(|files| files.get(session.selected))
                .and_then(ReviewHome::target)
        {
            format!("Saving {path}…")
        } else {
            progress.label().to_owned()
        };
        return body.child(message("paired-home-busy", label, palette.muted, palette));
    }
    if let Some((text, error)) = &session.feedback {
        body = body.child(message(
            "paired-home-feedback",
            text.clone(),
            if *error { palette.warning } else { palette.text },
            palette,
        ));
    }
    if session.unconfirmed {
        body
    } else if let Some(pending) = &session.comparison {
        body.child(compare(view, &pending.review, window, cx))
    } else if let Some(entries) = &session.files {
        body.child(files(view, entries, window, cx))
    } else {
        body.child(machines(view, session, window, cx))
    }
}
