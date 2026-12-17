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
            .rounded(px(style::RADIUS_S))
            .px(px(5.))
            .py(px(2.))
            .text_size(px(style::SMALL))
            .line_height(px(18.))
            .text_color(rgb(p.text))
            .cursor_pointer()
            .focus(move |s| s.border_color(rgb(p.focus)))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .child(self.thread_control(id))
            .child(disclosure_icon(open, p.muted))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(action.clone(), w, cx);
            }));
        self.reveal_thread_button(button, window, cx)
    }

    pub(super) fn change_summary(
        &self,
        controller: &AgentRenderSnapshot,
        turn: u64,
        summary: ChangeSummary,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = label(summary);
        let color = if summary.incomplete { p.warning() } else { p.muted };
        let Some(thread) = controller
            .state
            .thread()
            .filter(|_| summary.files > 0 && controller.state.connected())
        else {
            return div()
                .text_color(rgb(color))
                .text_size(px(style::SMALL))
                .child(title)
                .into_any_element();
        };
        let open = controller
            .changes
            .as_ref()
            .is_some_and(|v| v.thread == thread && v.turn == turn);
        let action = ThreadAction::Changes {
            thread: thread.to_owned(),
            turn,
            file: None,
        };
        self.change_button(action, format!("Turn {turn}, {title}"), open, p, window, cx)
            .bg(rgb(style::block_fill(p)))
            .text_color(rgb(if summary.incomplete {
                color
            } else {
                evidence::link_ink(p)
            }))
            .child(div().min_w_0().child(title))
            .into_any_element()
    }

    pub(super) fn changed_files(
        &self,
        view: &OpenChanges,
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
            .gap(px(4.))
            .text_size(px(style::SMALL))
            .line_height(px(18.))
            .text_color(rgb(p.muted));
        let files = match &view.files {
            ChangeRead::Loading => return list.child("Loading file changes…"),
            ChangeRead::Unavailable => return list.child("File changes unavailable"),
            ChangeRead::Ready(files) => files,
        };
        list = list.child("Changes during this turn may include edits by others.");
        let turn = view.turn;
        for (index, file) in files.iter().enumerate() {
            let index = index as u32;
            let (kind, color) = match file.kind {
                ChangeKind::Modified => ("Modified", p.muted),
                ChangeKind::Added => ("Added", p.success()),
                ChangeKind::Deleted => ("Deleted", p.danger()),
            };
            let name = div()
                .min_w_0()
                .font_family("IBM Plex Mono")
                .text_color(rgb(p.text))
                .child(file.path.clone());
            let kind_label = div().flex_none().w(px(58.)).text_color(rgb(color)).child(kind);
            if file.detail != ChangeDetail::Text {
                let (description, id) = if file.detail == ChangeDetail::Binary {
                    ("Binary file", "change-binary")
                } else {
                    ("Diff unavailable", "change-unavailable")
                };
                list = list.child(
                    div()
                        .w_full()
                        .relative()
                        .flex()
                        .items_start()
                        .pl(px(22.))
                        .pr(px(6.))
                        .gap(px(4.))
                        .child(self.thread_control(format!("{id}:{turn}:{index}")))
                        .child(kind_label)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(name)
                                .child(description),
                        ),
                );
                continue;
            }
            let diff = view.diff.as_ref().filter(|(open, _)| *open == index);
            let action = ThreadAction::Changes {
                thread: view.thread.clone(),
                turn,
                file: Some(index),
            };
            list = list.child(
                self.change_button(action, format!("{kind} {}", file.path), diff.is_some(), p, window, cx)
                    .w_full()
                    .child(kind_label)
                    .child(name.flex_1()),
            );
            if let Some((_, read)) = diff {
                list = list.child(match read {
                    ChangeRead::Loading => div().child("Loading diff…"),
                    ChangeRead::Unavailable => div().child("Diff unavailable"),
                    ChangeRead::Ready(text) => {
                        let id = format!("change-diff:{turn}:{index}");
                        div()
                            .relative()
                            .w_full()
                            .min_w_0()
                            .p(px(8.))
                            .rounded(px(style::RADIUS_S))
                            .bg(rgb(style::block_fill(p)))
                            .font_family("IBM Plex Mono")
                            .text_color(rgb(p.text))
                            .child(self.thread_control(id.clone()))
                            .child(diff_text(id, text, sel, p))
                    }
                });
            }
        }
        list
    }
}
