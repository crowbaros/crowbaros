use super::super::super::asks::{look, read_on};
use super::super::super::controls::{overflow, scroll_panel};
use super::super::super::notes::{Fields, chip, fields, line};
use super::*;
use crate::agent::controller::{NoteAction, NoteDrafts, NoteEdit, NotesPanel};
use crate::drawer::focus::reveal_chosen_row;
use crate::drawer::render::forks::relation;
use crowbar_protocol::lever::{NoteKind, NoteSource, ProjectNote};

const SHOWN: usize = 50;
const LINES: usize = 8;
const GONE: &str = "Source is no longer available in this project";
const EMPTY: &str = "Keep what later threads in this project should know: a decision, a fact, an open question or a reference. The Agent looks notes up when they help. None is added to a message by itself.";

fn note(action: NoteAction) -> ThreadAction {
    ThreadAction::Note(action)
}

pub(super) fn title(drafts: &NoteDrafts, name: &str) -> String {
    match drafts.form() {
        None => format!("Notes for {name}"),
        Some(edit) if edit.was.is_some() => "Edit note".into(),
        Some(_) => format!("New note for {name}"),
    }
}

pub(super) fn shortcuts(notes: &NotesPanel, drafts: &NoteDrafts) -> &'static [&'static str] {
    if drafts.form().is_some() {
        &["Tab next", "Ctrl+Enter save", "Esc back"]
    } else if notes.notes().is_empty() {
        &["Tab next", "Esc close"]
    } else if drafts.undo_says(&notes.project).is_some() {
        &["↑↓ move", "Enter edit", "Ctrl+Z undo", "Esc close"]
    } else {
        &["↑↓ move", "Enter edit", "Tab next", "Esc close"]
    }
}

fn about(kept: &ProjectNote, now: i64) -> String {
    let when = |at| match style::ago(now, at).as_str() {
        "now" => "just now".to_owned(),
        ago => format!("{ago} ago"),
    };
    let mut about = format!("{} · {}", kept.kind.label(), when(kept.created));
    if kept.updated != kept.created {
        about.push_str(" · changed ");
        about.push_str(&when(kept.updated));
    }
    if kept.from_agent {
        about.push_str(" · suggested by the Agent");
    }
    about
}

fn source(
    surface: &AgentSurface,
    state: &agent::AgentState,
    (project, kept): (&str, &ProjectNote),
    p: Palette,
    cx: &mut Context<AgentSurface>,
) -> Option<AnyElement> {
    if kept.source_unavailable {
        let row = line(GONE, p.muted, p);
        return Some(row.px(px(6.)).into_any_element());
    }
    let from = kept.source.clone()?;
    let id = format!("note-source:{}", kept.id);
    let opens =
        state.connected() && !state.is_busy() || !matches!(NoteSource::parse(&from), Some(NoteSource::Passage(..)));
    let link = relation(&id, surface.note_source_name(&from, cx), opens, p).child(surface.visible_control(id));
    let project = project.to_owned();
    Some(
        div()
            .w_full()
            .min_w_0()
            .child(link.when(opens, |link| {
                activate_button(
                    link,
                    move |this, w, cx| this.open_note_source(&project, &from, w, cx),
                    cx,
                )
            }))
            .into_any_element(),
    )
}

fn row(
    surface: &AgentSurface,
    controller: &AgentRenderSnapshot,
    (project, kept): (&str, &ProjectNote),
    selected: bool,
    p: Palette,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let state = &controller.state;
    let about = about(kept, agent::unix_now());
    let id = kept.id.clone();
    let enabled = state.connected();
    let button = |what: &str, label: &'static str, action, cx: &mut Context<AgentSurface>| {
        let control = format!("note-{what}:{}", kept.id);
        surface
            .button(SharedString::from(control.clone()), label, note(action), enabled, p, cx)
            .px(px(8.))
            .child(surface.visible_control(control))
    };
    let actions = selected.then(|| {
        div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .child(button("edit", "Edit", NoteAction::Edit(id.clone()), cx))
            .child(button("forget", "Forget", NoteAction::Forget(id.clone()), cx))
    });
    let origin = source(surface, state, (project, kept), p, cx);
    div()
        .id(SharedString::from(format!("note:{}", kept.id)))
        .role(Role::ListItem)
        .aria_label(format!("{about}\n{}", kept.text))
        .when(selected, StatefulInteractiveElement::aria_active_descendant)
        .relative()
        .w_full()
        .flex_none()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(style::RADIUS_M))
        .flex()
        .flex_col()
        .gap(px(4.))
        .when(selected, |row| row.bg(rgb(style::popover_row_focus(p))))
        .when(!selected, |row| {
            row.cursor_pointer()
                .hover(move |s| s.bg(rgb(style::mix(p.elevated(), p.text, 0.04))))
        })
        .child(surface.visible_control(format!("note:{}", kept.id)))
        .child(line(about, p.muted, p))
        .child(
            div()
                .w_full()
                .text_size(p.interface.px(style::BODY))
                .line_height(p.interface.line(20.))
                .text_color(rgb(p.text))
                .line_clamp(LINES)
                .child(kept.text.clone()),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .children(origin.map(|origin| div().flex_1().min_w(px(120.)).ml(px(-6.)).child(origin)))
                .children(actions),
        )
        .on_click(cx.listener(move |this, _, w, cx| this.note(NoteAction::Select(id.clone()), w, cx)))
}

fn filters(surface: &AgentSurface, notes: &NotesPanel, p: Palette, cx: &mut Context<AgentSurface>) -> Stateful<Div> {
    let kinds = std::iter::once(None).chain(NoteKind::ALL.map(Some));
    kinds.fold(
        div()
            .id("note-filters")
            .role(Role::RadioGroup)
            .aria_label("Show")
            .w_full()
            .flex_none()
            .px(px(12.))
            .pb(px(6.))
            .flex()
            .flex_wrap()
            .gap(px(4.)),
        |row, kind| {
            let (word, label) = match kind {
                None => ("all", "All"),
                Some(NoteKind::Decision) => ("decision", "Decisions"),
                Some(NoteKind::Fact) => ("fact", "Facts"),
                Some(NoteKind::Question) => ("question", "Questions"),
                Some(NoteKind::Reference) => ("reference", "References"),
            };
            let id = format!("note-filter:{word}");
            let chip = chip(id.clone(), label, notes.kind == kind, p.elevated(), p)
                .tab_index(0)
                .child(surface.control(id, false));
            row.child(activate_button(
                chip,
                move |this, w, cx| this.note(NoteAction::Filter(kind), w, cx),
                cx,
            ))
        },
    )
}

fn says(id: &'static str, text: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .w_full()
        .flex_none()
        .px(px(14.))
        .py(px(8.))
        .text_size(p.interface.px(style::UI))
        .line_height(p.interface.line(20.))
        .text_color(rgb(p.muted))
        .child(text)
}

fn actions() -> Div {
    div()
        .w_full()
        .flex_none()
        .px(px(12.))
        .pt(px(8.))
        .pb(px(8.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
}

fn list(
    surface: &AgentSurface,
    controller: &AgentRenderSnapshot,
    notes: &NotesPanel,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Vec<AnyElement> {
    let ready = controller.state.connected();
    let kept = notes.found.as_ref().map(|found| found.total);
    let search = project_field(
        &surface.frame,
        surface.project_search.clone(),
        "notes-search",
        Some("search"),
        p,
        window,
        cx,
    );
    let mut parts = Vec::new();
    if kept.is_some_and(|total| total > 0) {
        parts.push(
            div()
                .flex_none()
                .px(px(12.))
                .pb(px(6.))
                .child(search)
                .into_any_element(),
        );
        parts.push(filters(surface, notes, p, cx).into_any_element());
    }
    let shown = notes.notes();
    let place = surface.project_search.focus_handle(cx);
    let waits = |id, text: &str| says(id, text.into(), p).track_focus(&place).into_any_element();
    match kept {
        None if notes.reading => parts.push(waits("notes-loading", "Reading notes…")),
        None if ready => parts.push(waits("notes-loading", "The notes could not be read.")),
        None => parts.push(waits("notes-loading", "Reconnecting to Lever…")),
        Some(0) => parts.push(waits("notes-empty", EMPTY)),
        Some(total) if shown.is_empty() => {
            let one = if total == 1 { "The 1 note doesn’t match." } else { "" };
            let text = if one.is_empty() {
                format!("None of the {total} notes matches. Try another word or kind.")
            } else {
                one.to_owned()
            };
            parts.push(says("notes-none", text, p).into_any_element());
        }
        Some(_) => {
            let selected = notes.selected().unwrap_or_default();
            let first = selected.saturating_sub(SHOWN - 1);
            let scroll = surface.project_review_scroll();
            let mut list = div()
                .id("notes")
                .role(Role::List)
                .aria_label("Notes")
                .w_full()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .px(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.));
            for (at, kept) in shown.iter().enumerate().skip(first).take(SHOWN) {
                let on = at == selected;
                let placed = surface.note_form().placed.clone();
                list = list.child(
                    row(surface, controller, (&notes.project, kept), on, p, cx)
                        .when(on, |row| row.child(reveal_chosen_row(scroll, at, placed))),
                );
            }
            let more = shown.len().saturating_sub(first + SHOWN);
            if more > 0 {
                list = list.child(
                    line(format!("{more} more. Search to find one."), p.muted, p)
                        .px(px(10.))
                        .py(px(4.)),
                );
            }
            parts.push(
                div()
                    .relative()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(overflow(scroll.clone(), p.elevated(), p, false))
                    .into_any_element(),
            );
        }
    }
    let drafts = &controller.project.note_drafts;
    let unsaved = drafts.unfinished(&notes.project);
    let unsaved = (unsaved > 0).then(|| {
        let label = match unsaved {
            1 => "Unsaved note".to_owned(),
            more => format!("Unsaved notes ({more})"),
        };
        surface.button("note-resume", label, note(NoteAction::Resume), true, p, cx)
    });
    let undo = drafts.undo_says(&notes.project).map(|says| {
        div()
            .id("note-undo-bar")
            .role(Role::Status)
            .aria_label(says)
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(p.interface.px(style::UI))
            .text_color(rgb(p.muted))
            .child(says)
            .child(
                surface
                    .button("note-undo", "Undo", note(NoteAction::Undo), ready, p, cx)
                    .aria_keyshortcuts("Control+Z")
                    .px(px(8.))
                    .child(surface.control("note-undo".into(), false)),
            )
    });
    parts.push(
        actions()
            .child(surface.primary_button("note-new", "New note", note(NoteAction::Write), ready, p, cx))
            .children(unsaved)
            .children(undo)
            .into_any_element(),
    );
    parts
}

fn conflict(surface: &AgentSurface, edit: &NoteEdit, p: Palette, window: &Window, cx: &App) -> Stateful<Div> {
    let now = edit.was.as_ref();
    let text = if now.is_some() {
        "This note changed somewhere else. Yours is not saved yet. It now says:"
    } else {
        "This note was forgotten somewhere else. Save to keep yours as a new note."
    };
    let about = now.map(|now| {
        let source = match &now.source {
            _ if now.source_unavailable => GONE.into(),
            Some(source) => surface.note_source_name(source, cx),
            None => "No source".into(),
        };
        format!("{} · {source}", now.kind.label())
    });
    let said: Vec<_> = about.into_iter().chain(now.map(|now| now.text.clone())).collect();
    let aria = format!("{text}\n{}", said.join("\n"));
    let lines = (window.viewport_size().height / p.grow(110.)).clamp(2., 6.);
    let now = (!said.is_empty()).then(|| {
        let body = div()
            .id("note-now")
            .role(Role::Group)
            .aria_label("The note as it is now")
            .max_h(p.interface.line(18.) * lines)
            .overflow_y_scroll()
            .pr(px(12.))
            .children(said.into_iter().map(|part| line(part, p.text, p)));
        let scroll = surface.note_form().now.clone();
        scroll_panel(body, scroll, p.interface.line(18.), p, None)
    });
    div()
        .id("note-conflict")
        .role(Role::Alert)
        .aria_label(aria)
        .flex_none()
        .mx(px(12.))
        .mb(px(8.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::block_fill(p)))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(line(text, p.text, p).font_weight(FontWeight::SEMIBOLD))
        .children(now)
}

pub(super) fn panel(
    surface: &AgentSurface,
    controller: &AgentRenderSnapshot,
    notes: &NotesPanel,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Vec<AnyElement> {
    let Some(edit) = controller.project.note_drafts.form() else {
        return list(surface, controller, notes, p, window, cx);
    };
    let drafts = &controller.project.note_drafts;
    let saving = drafts.waits();
    let form = surface.note_form();
    let read = !edit.must_be_read() || form.seen.get().all();
    let ready = controller.state.connected() && !saving && read && edit.draft.clone().checked().is_ok();
    let parts = Fields {
        form,
        scope: "note",
        fill: p.elevated(),
        folders: surface.project_folders(Some(&notes.project), cx),
        shortened: edit.shortened && edit.draft.text.len() > 3 * 1024,
        pick: AgentSurface::pick_note_kind,
    };
    let body = div().id("note-body").child(
        div()
            .relative()
            .px(px(12.))
            .pt(px(4.))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(fields(surface, parts, p, window, cx))
            .child(look(form.seen.clone(), p.interface.line(18.))),
    );
    let label = match &edit.was {
        _ if saving => "Saving…",
        Some(_) if edit.conflict => "Replace it",
        Some(_) => "Save changes",
        None => "Keep note",
    };
    let changed = edit.conflict.then(|| conflict(surface, edit, p, window, cx));
    let mut parts: Vec<_> = changed.map(IntoElement::into_any_element).into_iter().collect();
    parts.extend([
        surface.scrolling_form(body, p).into_any_element(),
        actions()
            .child(
                surface
                    .primary_button("note-save", label, note(NoteAction::Save), ready, p, cx)
                    .when(ready, |button| button.aria_keyshortcuts("Control+Enter")),
            )
            .child(surface.button("note-cancel", "Cancel", note(NoteAction::Cancel), !saving, p, cx))
            .children((!read).then(|| read_on(surface, "note", p, AgentSurface::read_note, cx)))
            .into_any_element(),
    ]);
    parts
}
