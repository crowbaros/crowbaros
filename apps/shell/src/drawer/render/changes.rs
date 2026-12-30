mod diff;
mod undo;

use super::super::focus::{reveal_picker_row, track_picker_focus_with};
use super::super::selection::SelectionRenderCtx;
use super::*;
use agent::controller::{ChangeRead, OpenChanges};
use crowbar_protocol::lever::{ChangeDetail, ChangeKind, ChangeSummary, RecoveryEffect, TaskSummary};

pub(super) fn effect_label<'a>(
    thread: Option<&str>,
    mut tasks: impl Iterator<Item = &'a TaskSummary>,
    effect: &RecoveryEffect,
) -> String {
    let source = if thread == Some(&effect.thread) {
        format!("Turn {}", effect.turn)
    } else {
        tasks
            .find(|task| {
                task.child.as_ref().is_some_and(|child| {
                    child.thread == effect.thread
                        && match &effect.task {
                            Some(id) => task.id == *id,
                            None => child.turn == effect.turn,
                        }
                })
            })
            .map_or_else(|| format!("Child thread · Turn {}", effect.turn), tasks::task_title)
    };
    format!("{source} · {}", effect.title)
}

pub(super) fn label(summary: ChangeSummary) -> String {
    let count = match summary.files {
        0 if summary.incomplete => return "File changes unavailable".into(),
        0 => return "No changes found".into(),
        1 => "1 file changed".to_string(),
        n => format!("{n} files changed"),
    };
    let count = if summary.incomplete {
        format!("{count} · partial")
    } else {
        count
    };
    match summary.with_others {
        0 => count,
        shared => format!("{count} · {shared} may be another thread’s"),
    }
}

pub(super) fn path_parts(path: &str) -> (&str, &str) {
    let count = path.chars().count();
    let folder = path.rfind('/').unwrap_or(0);
    let split = path
        .char_indices()
        .enumerate()
        .filter(|(_, (byte, ch))| *byte >= folder && matches!(ch, '/' | '-' | '_'))
        .map(|(index, (byte, _))| (index + 1, byte + 1))
        .filter(|(at, _)| *at * 3 >= count && *at * 3 <= count * 2)
        .min_by_key(|(at, _)| (at * 2).abs_diff(count))
        .map_or(path.len(), |(_, byte)| byte);
    path.split_at(split)
}

fn file_name(path: &str, p: Palette) -> Div {
    let (first, rest) = path_parts(path);
    let folder = first
        .rfind('/')
        .map(|end| (0..end + 1, HighlightStyle::color(rgb(p.muted).into())));
    div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .text_size(p.interface.px(style::UI))
        .text_color(rgb(p.text))
        .font_weight(FontWeight::MEDIUM)
        .child(
            div()
                .max_w_full()
                .min_w_0()
                .child(StyledText::new(first.to_owned()).with_highlights(folder)),
        )
        .when(!rest.is_empty(), |d| {
            d.child(div().max_w_full().min_w_0().child(rest.to_owned()))
        })
}

impl AgentSurface {
    fn change_button(
        &self,
        action: ThreadAction,
        title: String,
        open: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = controls::control_id(&action);
        let click = action.clone();
        let button = div()
            .id(SharedString::from(id.clone()))
            .relative()
            .role(Role::Button)
            .aria_label(title)
            .aria_expanded(open)
            .min_w_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .border_1()
            .border_color(transparent_black())
            .when(open, |d| d.rounded_t(px(style::RADIUS_M)).bg(rgb(style::hover_fill(p))))
            .when(!open, |d| d.rounded(px(style::RADIUS_S)))
            .px(px(5.))
            .py(px(2.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.text))
            .cursor_pointer()
            .focus_visible(move |s| s.border_color(rgb(p.focus)))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .child(self.thread_control(id))
            .child(div().flex_none().pt(px(1.)).child(icon(
                if open { "chevron-down" } else { "chevron-right" },
                p.text,
                16.,
            )))
            .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(action.clone(), w, cx);
            }));
        self.reveal_thread_button(button, window, cx)
    }

    pub(super) fn change_view_button(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let state = &controller.state;
        if state.list_view() || !state.connected() || state.thread().is_none() || state.change_turns().next().is_none()
        {
            return None;
        }
        let open = controller.changes.is_some();
        let applying = controller.changes.as_ref().is_some_and(OpenChanges::applying);
        let ink = if applying { p.muted } else { p.text };
        let reviewing = controller.changes.as_ref().is_some_and(|view| view.undo.is_some());
        let icon_only = state.task_parent().is_some() || column < 340.;
        let (title, hint, glyph) = if open {
            (
                "Back to thread",
                if reviewing {
                    "Back to thread"
                } else {
                    "Back to thread (Esc)"
                },
                "reply",
            )
        } else {
            ("Changes", "Review file changes by turn", "file-diff")
        };
        Some(
            self.button("change-view", "", ThreadAction::ChangeView, !applying, p, cx)
                .flex_none()
                .px(px(8.))
                .justify_center()
                .aria_label(title)
                .aria_expanded(open)
                .text_color(rgb(ink))
                .bg(rgb(style::block_fill(p)))
                .when(open, |b| b.bg(rgb(style::mix(p.canvas, p.focus, 0.09))))
                .border_color(rgb(style::mix(p.canvas, p.line, 0.4)))
                .focus(|s| s)
                .focus_visible(move |s| s.border_color(rgb(p.focus)))
                .when(!icon_only, |button| {
                    button
                        .w(p.grow(128.))
                        .child(icon(glyph, ink, 15.).mr(px(6.)))
                        .child(title)
                })
                .when(icon_only, |button| {
                    button
                        .child(icon(glyph, ink, 15.))
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(hint, p)).into())
                })
                .when(open && !reviewing, |button| button.aria_keyshortcuts("Escape")),
        )
    }

    fn change_navigation(
        &self,
        state: &agent::AgentState,
        view: &OpenChanges,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let earlier = state.change_turns().rev().find(|t| t.turn < view.turn);
        let later = state.change_turns().find(|t| t.turn > view.turn);
        let turn = view.turn;
        let jump = |t: &agent::Turn| ThreadAction::Changes {
            thread: view.thread.clone(),
            turn: t.turn,
            file: None,
        };
        let previous = earlier
            .map(jump)
            .or_else(|| state.earlier_before().map(|_| ThreadAction::EarlierTurns));
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(p.interface.px(style::UI))
            .text_color(rgb(p.muted));
        let number = format!("Turn {turn}");
        if previous.is_none() && later.is_none() {
            return row.child(number);
        }
        let total = state.turns().len();
        let number = if state.earlier_before().is_none()
            && state.turns().last().is_some_and(|last| last.turn == total as u64)
            && state.change_turns().count() == total
        {
            format!("{number} of {total}")
        } else {
            number
        };
        let (back, next) = window
            .use_keyed_state("change-arrows", cx, |_, cx| {
                (cx.focus_handle().tab_stop(true), cx.focus_handle().tab_stop(true))
            })
            .read(cx)
            .clone();
        if previous.is_none() && back.is_focused(window) {
            window.focus(&next, cx);
        } else if later.is_none() && next.is_focused(window) {
            window.focus(&back, cx);
        }
        let mut arrow =
            |action: Option<ThreadAction>, id: &'static str, glyph, title: &'static str, focus: &FocusHandle| {
                let Some(action) = action else {
                    return div()
                        .id(id)
                        .role(Role::Button)
                        .aria_label(title)
                        .aria_disabled(true)
                        .size(px(style::CONTROL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(rgb(style::mix(p.canvas, p.line, 0.35)))
                        .bg(rgb(style::block_fill(p)))
                        .child(icon(glyph, p.muted, 16.).opacity(0.5))
                        .into_any_element();
                };
                self.button(id, "", action, true, p, cx)
                    .track_focus(focus)
                    .focus(|s| s)
                    .focus_visible(move |s| s.border_color(rgb(p.focus)))
                    .aria_label(title)
                    .w(px(style::CONTROL))
                    .min_h(px(style::CONTROL))
                    .px_0()
                    .justify_center()
                    .bg(rgb(style::block_fill(p)))
                    .border_color(rgb(style::mix(p.canvas, p.line, 0.5)))
                    .child(icon(glyph, p.text, 16.))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(title, p)).into())
                    .into_any_element()
            };
        row.child(arrow(
            previous,
            "earlier-change",
            "chevron-left",
            "Previous turn",
            &back,
        ))
        .child(
            div()
                .font(tabular_font(p.interface))
                .text_size(p.interface.px(style::UI))
                .child(number),
        )
        .child(arrow(
            later.map(jump),
            "later-change",
            "chevron-right",
            "Next turn",
            &next,
        ))
    }

    pub(super) fn change_heading(
        &self,
        state: &agent::AgentState,
        view: &OpenChanges,
        column: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let summary = view.summary;
        let heading = label(summary);
        let prompt = state
            .turns()
            .iter()
            .find(|t| t.turn == view.turn)
            .and_then(|t| t.message.lines().map(str::trim).find(|line| !line.is_empty()))
            .map(|line| line.chars().take(256).collect::<String>());
        div()
            .flex_none()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(16.))
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("change-count")
                                    .role(Role::Heading)
                                    .aria_label(heading.clone())
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(p.interface.px(style::TITLE))
                                    .line_height(p.interface.line(23.))
                                    .text_color(rgb(if summary.incomplete { p.warning() } else { p.text }))
                                    .child(heading),
                            )
                            .child(self.change_navigation(state, view, p, window, cx).flex_none()),
                    )
                    .when_some(prompt, |d, text| {
                        d.child(
                            div()
                                .text_color(rgb(p.muted))
                                .text_ellipsis()
                                .child(format!("“{text}”")),
                        )
                    })
                    .when_some(view.previous_notice(state), |d, text| {
                        d.child(
                            div()
                                .id("change-gap")
                                .role(Role::Status)
                                .aria_label(text.clone())
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(text),
                        )
                    }),
            )
    }

    pub(super) fn change_page(
        &self,
        state: &agent::AgentState,
        view: &OpenChanges,
        sel: &SelectionRenderCtx<'_>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let entry = window.use_keyed_state("undo-entry", cx, |_, cx| {
            (cx.focus_handle().tab_stop(true), std::cell::Cell::new(false))
        });
        let (target, reviewing) = entry.read(cx);
        let returning = reviewing.replace(view.undo.is_some());
        if let Some(stage) = &view.undo {
            return self.undo_page(state, view, stage, p, window, cx);
        }
        let target = target.clone();
        if returning && self.focus.is_focused(window) {
            window.focus(&target, cx);
        }
        let choose = ThreadAction::UndoFiles(agent::controller::UndoAction::Choose);
        let button = self.button("undo-choose", "Preview undo", choose, true, p, cx);
        let (button, focus) = track_picker_focus_with(button, Some(&target), window, cx);
        let button = button.when(focus.reveal, |b| b.child(reveal_picker_row(&[self.thread_scroll()])));
        let note = |text| {
            div()
                .pt(px(24.))
                .text_size(p.interface.px(style::UI))
                .line_height(p.interface.line(20.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let files = match &view.files {
            ChangeRead::Loading => note("Loading file changes…"),
            ChangeRead::Unavailable => note(if view.summary.files == 0 {
                "Lever couldn’t compare the files for this turn."
            } else {
                "The saved list couldn’t be opened. Return to the thread and try again."
            }),
            ChangeRead::Ready(files) if files.is_empty() => {
                note("The files Lever checked were the same at the start and end of this turn.")
            }
            ChangeRead::Ready(files) => div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(self.changed_files(view, files, sel, p, window, cx))
                .child(
                    div()
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(18.))
                        .text_color(rgb(p.muted))
                        .child(
                            "This compares the start and end of the turn. It can include edits by you or other apps.",
                        ),
                ),
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().child(button))
            .child(files)
    }

    fn changed_files(
        &self,
        view: &OpenChanges,
        files: &[crowbar_protocol::lever::ChangedFile],
        sel: &SelectionRenderCtx<'_>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted));
        let turn = view.turn;
        let preview = view
            .diff
            .as_ref()
            .and_then(|(index, read)| (!matches!(read, ChangeRead::Loading)).then_some((turn, *index)));
        let last = window
            .use_keyed_state("change-preview", cx, |_, _| std::cell::Cell::new(None))
            .read(cx)
            .replace(preview);
        for (index, file) in files.iter().enumerate() {
            let index = index as u32;
            let (kind, color) = match file.kind {
                ChangeKind::Modified => ("Modified", style::mix(p.text, style::accent_ink(p), 0.18)),
                ChangeKind::Added => ("Added", p.success()),
                ChangeKind::Deleted => ("Deleted", p.danger()),
            };
            let extra = match file.detail {
                ChangeDetail::Binary => Some("Binary file · no preview"),
                ChangeDetail::Unavailable => Some("Diff unavailable"),
                ChangeDetail::Text => None,
            };
            let path = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(file_name(&file.path, p))
                .when_some(extra, |d, description| {
                    d.child(div().text_color(rgb(p.muted)).child(description))
                });
            let status = div()
                .flex_none()
                .text_color(rgb(crowbar_theme::ensure_contrast(color, style::hover_fill(p), 4.5)))
                .child(kind);
            let diff = view.diff.as_ref().filter(|(open, _)| *open == index);
            let mut row = div()
                .w_full()
                .min_w_0()
                .when(
                    index > 0
                        && diff.is_none()
                        && view
                            .diff
                            .as_ref()
                            .is_none_or(|(open, _)| open.checked_add(1) != Some(index)),
                    |d| d.border_t_1().border_color(rgb(style::mix(p.canvas, p.line, 0.40))),
                )
                .py(px(if diff.is_some() { 8. } else { 2. }));
            if extra.is_some() {
                let id = if file.detail == ChangeDetail::Binary {
                    "change-binary"
                } else {
                    "change-unavailable"
                };
                list = list.child(
                    row.child(
                        div()
                            .w_full()
                            .relative()
                            .flex()
                            .items_start()
                            .py(px(6.))
                            .pl(px(6.))
                            .pr(px(6.))
                            .gap(px(8.))
                            .child(self.thread_control(format!("{id}:{turn}:{index}")))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(16.))
                                    .pt(px(2.))
                                    .child(icon("file", p.muted, 14.).opacity(0.75)),
                            )
                            .child(path)
                            .child(status),
                    ),
                );
                continue;
            }
            let action = ThreadAction::Changes {
                thread: view.thread.clone(),
                turn,
                file: Some(index),
            };
            row = row.child(
                self.change_button(action, format!("{kind} {}", file.path), diff.is_some(), p, window, cx)
                    .w_full()
                    .min_h(p.grow(36.))
                    .items_start()
                    .gap(px(8.))
                    .py(px(6.))
                    .child(path)
                    .child(status),
            );
            if let Some((_, read)) = diff {
                let body = div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .border_t_1()
                    .border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
                    .rounded_b(px(style::RADIUS_M))
                    .bg(rgb(style::block_fill(p)));
                row = row.child(match read {
                    ChangeRead::Loading => body.p(px(10.)).child("Loading diff…"),
                    ChangeRead::Unavailable => body.p(px(10.)).child("Diff unavailable"),
                    ChangeRead::Ready(text) => {
                        let id = format!("change-diff:{turn}:{index}");
                        body.child(self.thread_control(id.clone()))
                            .child(diff::render(&id, text, sel, p))
                    }
                });
                if preview.is_some() && preview != last {
                    row = row
                        .relative()
                        .child(reveal_picker_row(&[self.thread_scroll()]).bottom(px(-style::CONTROL)));
                }
            }
            list = list.child(row);
        }
        list.when(
            view.diff.as_ref().is_none_or(|(i, _)| *i as usize + 1 != files.len()),
            |d| d.border_b_1().border_color(rgb(style::mix(p.canvas, p.line, 0.40))),
        )
    }
}
