mod diff;

use super::super::selection::SelectionRenderCtx;
use super::*;
use agent::controller::{ChangeRead, OpenChanges};
use crowbar_protocol::lever::{ChangeDetail, ChangeKind, ChangeSummary};

pub(super) fn overflow(scroll: ScrollHandle, p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let hidden = scroll.max_offset().y;
            let offset = scroll.offset().y;
            let Some((top, height)) = quotes::scroll_thumb(bounds.size.height.into(), hidden.into(), offset.into())
            else {
                return;
            };
            if hidden + offset > px(1.) {
                let fade = Bounds::new(
                    point(bounds.left(), bounds.bottom() - px(22.)),
                    size(bounds.size.width, px(22.)),
                );
                window.paint_quad(fill(
                    fade,
                    linear_gradient(
                        180.,
                        linear_color_stop(rgba(p.canvas << 8), 0.),
                        linear_color_stop(rgb(p.canvas), 1.),
                    ),
                ));
            }
            let thumb = Bounds::new(
                point(bounds.right() - px(6.), bounds.top() + px(top)),
                size(px(3.), px(height)),
            );
            window.paint_quad(fill(thumb, rgb(style::mix(p.canvas, p.muted, 0.46))).corner_radii(px(1.5)));
        },
    )
    .absolute()
    .inset_0()
}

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
                .aria_toggled(open.into())
                .text_color(rgb(tone))
                .bg(rgb(style::block_fill(p)))
                .border_color(rgb(style::mix(p.canvas, p.line, 0.4)))
                .focus(|s| s)
                .focus_visible(move |s| s.border_color(rgb(p.focus)))
                .child(icon("file-diff", tone, 15.))
                .when(state.task_parent().is_none(), |button| button.child("Changes"))
                .when(state.task_parent().is_some(), |button| {
                    button.tooltip(move |_, cx| cx.new(|_| style::Tip::new(hint, p)).into())
                })
                .when(open, |button| {
                    button
                        .aria_keyshortcuts("Escape")
                        .bg(rgb(style::mix(p.canvas, tone, 0.12)))
                        .border_color(rgb(style::mix(p.canvas, tone, 0.36)))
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
            .gap(px(8.))
            .text_size(px(style::UI))
            .text_color(rgb(p.muted));
        let number = format!("Turn {turn}");
        if previous.is_none() && later.is_none() {
            return row.child(number);
        }
        let mut face = style::face();
        std::sync::Arc::make_mut(&mut face.features.0).push(("tnum".into(), 1));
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
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::block_fill(p)))
                        .opacity(0.5)
                        .child(icon(glyph, p.muted, 16.))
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
            if earlier.is_none() && state.earlier_before().is_some() {
                "Load earlier turns"
            } else {
                "Previous turn"
            },
            &back,
        ))
        .child(div().font(face).text_size(px(style::UI)).child(number))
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
                .pt(px(24.))
                .text_color(rgb(p.text))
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
            let (folder, name) = file
                .path
                .rsplit_once('/')
                .map_or((None, file.path.as_str()), |(path, name)| (Some(path), name));
            let extra = match file.detail {
                ChangeDetail::Binary => Some("Binary file"),
                ChangeDetail::Unavailable => Some("Diff unavailable"),
                ChangeDetail::Text => None,
            };
            let inline = file.path.chars().count() <= 24;
            let name = if inline {
                let prefix = file.path.len() - name.len();
                StyledText::new(file.path.clone())
                    .with_highlights((prefix > 0).then(|| (0..prefix, HighlightStyle::color(rgb(p.muted).into()))))
            } else {
                StyledText::new(name.to_owned())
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
                        .child(name),
                )
                .when_some(folder.filter(|_| !inline), |d, path| {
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
                .when(
                    diff.is_none()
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
                                    .child(icon("file", p.muted, 14.)),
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
                    .min_h(px(36.))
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
                        .child(crate::drawer::focus::reveal_picker_row(&[self.thread_scroll()]).bottom(px(-16.)));
                }
            }
            list = list.child(row);
        }
        list.border_b_1().border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
    }
}
