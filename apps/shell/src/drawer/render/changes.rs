use super::super::selection::{BlockKind, SelectableSegmentSpec, SelectionRenderCtx};
use super::*;
use agent::controller::{ChangeRead, OpenChanges};
use crowbar_protocol::lever::{ChangeDetail, ChangeKind, ChangeSummary};

pub(super) fn label(summary: ChangeSummary) -> String {
    let count = match summary.files {
        0 if summary.incomplete => return "File changes unavailable".into(),
        0 => return "No files changed".into(),
        1 => "1 file changed".to_string(),
        n => format!("{n} files changed"),
    };
    if summary.incomplete {
        format!("{count} · partial")
    } else {
        count
    }
}

fn diff_text(scope: String, text: &str, sel: &SelectionRenderCtx<'_>, p: Palette) -> AnyElement {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let ink =
        |color| HighlightStyle::color(rgb(crowbar_theme::ensure_contrast(color, style::block_fill(p), 4.5)).into());
    let (added, deleted, hunk) = (ink(p.success()), ink(p.danger()), ink(p.muted));
    let mut start = 0;
    let accents = text.split_inclusive('\n').filter_map(|line| {
        let range = start..start + line.len();
        start = range.end;
        let tone = match line.as_bytes().first()? {
            b'+' => added,
            b'-' => deleted,
            b'@' => hunk,
            _ => return None,
        };
        Some((range, tone))
    });
    sel.selectable(SelectableSegmentSpec {
        block_kind: BlockKind::CodeLine {
            block_id: scope.clone(),
            language: Some("diff".into()),
        },
        scope,
        text: StyledText::new(text.to_owned()).with_highlights(accents),
        display_text: text.to_owned(),
        spans: Vec::new(),
        join_plain: "".into(),
        join_markdown: "".into(),
        links: Vec::new(),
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
            .text_size(px(style::SMALL))
            .line_height(px(18.))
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
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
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
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let state = &controller.state;
        if state.list_view() || !state.connected() || state.thread().is_none() || state.change_turns().next().is_none()
        {
            return None;
        }
        let open = controller.changes.is_some();
        let (title, hint) = if open {
            ("Close changes and return to thread", "Back to thread (Esc)")
        } else {
            ("Changes", "Review file changes by turn")
        };
        let tone = if open { style::accent_ink(p) } else { p.text };
        Some(
            self.button("change-view", "", ThreadAction::ChangeView, true, p, cx)
                .flex_none()
                .px(px(8.))
                .gap(px(6.))
                .aria_label(title)
                .aria_expanded(open)
                .text_color(rgb(tone))
                .focus(|s| s)
                .focus_visible(move |s| s.border_color(rgb(p.focus)))
                .when(!open, |b| b.child(icon("file-diff", tone, 15.)))
                .when(state.task_parent().is_none(), |button| button.child("Changes"))
                .when(state.task_parent().is_some(), |button| {
                    button.tooltip(move |_, cx| cx.new(|_| style::Tip::new(hint, p)).into())
                })
                .when(open, |button| {
                    button
                        .aria_keyshortcuts("Escape")
                        .bg(rgb(style::mix(p.canvas, tone, 0.12)))
                        .child(icon("close", tone, 15.))
                }),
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
            .gap(px(4.))
            .text_size(px(style::UI))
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
                        .w(px(style::CONTROL))
                        .h(px(style::CONTROL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.4)
                        .child(icon(glyph, p.muted, 15.))
                        .into_any_element();
                };
                self.button(id, "", action, true, p, cx)
                    .track_focus(focus)
                    .focus(|s| s)
                    .focus_visible(move |s| s.border_color(rgb(p.focus)))
                    .aria_label(title)
                    .w(px(style::CONTROL))
                    .px_0()
                    .justify_center()
                    .child(icon(glyph, p.text, 15.))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(title, p)).into())
                    .into_any_element()
            };
        row.mr(px(-6.))
            .child(arrow(
                previous,
                "earlier-change",
                "chevron-left",
                if earlier.is_none() && state.earlier_before().is_some() {
                    "Load earlier turns"
                } else {
                    "Previous turn"
                },
                &back,
            ))
            .child(
                div()
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::SMALL))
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

    pub(super) fn change_page(
        &self,
        state: &agent::AgentState,
        view: &OpenChanges,
        sel: &SelectionRenderCtx<'_>,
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
        let note = |text| {
            div()
                .border_t_1()
                .border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
                .pt(px(20.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        let content = match &view.files {
            ChangeRead::Loading => note("Loading file changes…"),
            ChangeRead::Unavailable => note(if summary.files == 0 {
                "Lever couldn’t compare the files for this turn."
            } else {
                "The saved list couldn’t be opened. Return to the thread and try again."
            }),
            ChangeRead::Ready(files) if files.is_empty() => {
                note("The project files were the same at the start and end of this turn.")
            }
            ChangeRead::Ready(files) => self.changed_files(view, files, sel, p, window, cx),
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(style::UI))
            .line_height(px(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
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
                                    .text_size(px(style::TITLE))
                                    .line_height(px(23.))
                                    .text_color(rgb(if summary.incomplete { p.warning() } else { p.text }))
                                    .child(heading),
                            )
                            .child(self.change_navigation(state, view, p, window, cx).flex_none()),
                    )
                    .when_some(prompt, |d, text| {
                        d.child(div().text_color(rgb(p.muted)).text_ellipsis().child(format!("“{text}”")))
                    }),
            )
            .child(content)
            .when(matches!(&view.files, ChangeRead::Ready(files) if !files.is_empty()), |d| {
                d.child(
                    div()
                        .text_size(px(style::SMALL))
                        .line_height(px(18.))
                        .text_color(rgb(p.muted))
                        .child("This compares the start and end of the turn. It can include edits by you or other apps."),
                )
            })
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
            .text_size(px(style::SMALL))
            .line_height(px(18.))
            .text_color(rgb(p.muted));
        let turn = view.turn;
        for (index, file) in files.iter().enumerate() {
            let index = index as u32;
            let (kind, color) = match file.kind {
                ChangeKind::Modified => ("Modified", style::mix(p.text, style::accent_ink(p), 0.44)),
                ChangeKind::Added => ("Added", p.success()),
                ChangeKind::Deleted => ("Deleted", p.danger()),
            };
            let (folder, name) = file
                .path
                .rsplit_once('/')
                .map_or((None, file.path.as_str()), |(path, name)| (Some(path), name));
            let extra = match file.detail {
                ChangeDetail::Binary => Some("Binary file"),
                ChangeDetail::Unavailable => Some("Diff unavailable"),
                ChangeDetail::Text => None,
            };
            let path = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(style::UI))
                        .text_color(rgb(p.text))
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.to_owned()),
                )
                .when_some(folder, |d, path| {
                    d.child(div().text_color(rgb(p.muted)).child(format!("{path}/")))
                })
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
                .when(diff.is_none(), |d| {
                    d.border_t_1().border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
                })
                .py(px(if diff.is_some() { 10. } else { 4. }));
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
                            .pl(px(30.))
                            .pr(px(6.))
                            .gap(px(8.))
                            .child(self.thread_control(format!("{id}:{turn}:{index}")))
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
                        body.p(px(10.))
                            .font_family("IBM Plex Mono")
                            .text_size(px(style::UI))
                            .line_height(px(20.))
                            .text_color(rgb(p.text))
                            .child(self.thread_control(id.clone()))
                            .child(diff_text(id, text, sel, p))
                    }
                });
            }
            list = list.child(row);
        }
        list.border_b_1().border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
    }
}
