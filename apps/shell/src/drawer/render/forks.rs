use super::*;
use crate::agent::controller::{FolderAction, ForkFolders};
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::{ForkMessage, ForkPoint, ThreadSummary};

fn source_label(point: ForkPoint) -> String {
    match point.message {
        ForkMessage::Message => format!("message {}", point.turn),
        ForkMessage::Steer(index) => format!("follow-up {} in turn {}", index + 1, point.turn),
        ForkMessage::Reply => format!("reply {}", point.turn),
    }
}

fn active(state: &agent::AgentState) -> Option<&ThreadSummary> {
    state
        .threads()
        .iter()
        .find(|row| !row.archived && Some(row.thread.as_str()) == state.thread())
}

pub(super) fn message_source(controller: &AgentRenderSnapshot) -> Option<(&ThreadSummary, bool)> {
    let state = &controller.state;
    let current = active(state).filter(|t| t.parent.is_none() && t.side.as_ref().is_none_or(|s| s.independent))?;
    let enabled = state.connected() && !state.is_busy() && current.project_choices.is_empty() && !controller.forking;
    Some((current, enabled))
}

pub(super) fn relation(id: &str, label: String, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(SharedString::from(id.to_owned()))
        .role(Role::Link)
        .aria_label(label.clone())
        .aria_disabled(!enabled)
        .relative()
        .min_w_0()
        .min_h(p.grow(26.))
        .flex()
        .items_center()
        .px(px(5.))
        .rounded(px(style::RADIUS_S))
        .border_1()
        .border_color(transparent_black())
        .text_color(rgb(if enabled { p.focus } else { p.muted }))
        .text_size(p.interface.px(style::SMALL))
        .when(enabled, |d| {
            d.tab_index(0)
                .cursor_pointer()
                .focus(style::button_focus(p))
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
        })
        .child(div().flex_1().min_w_0().text_ellipsis().child(label))
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            if !enabled {
                w.prevent_default();
            }
            cx.stop_propagation();
        })
}

impl AgentSurface {
    fn copy_reply_button(
        &self,
        thread: &str,
        turn: &agent::Turn,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let number = turn.turn;
        let id = format!("reply-copy:{number}");
        let feedback = format!("reply-copy:{thread}:{number}");
        let copied = self.is_copied(&feedback);
        let owner = thread.to_owned();
        let title = if copied {
            "Copied"
        } else if turn.next_answer_offset().is_some() {
            "Copy visible reply"
        } else {
            "Copy reply"
        };
        let copy = move |this: &mut Self, cx: &mut Context<Self>| {
            this.copy_reply(&owner, number, &feedback, cx);
        };
        let click = copy.clone();
        let button = style::icon_button(
            SharedString::from(id.clone()),
            if copied { "check" } else { "copy" },
            title,
            true,
            p,
        )
        .size(px(26.))
        .child(self.thread_control(id))
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            click(this, cx);
        }))
        .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
            cx.stop_propagation();
            copy(this, cx);
        }));
        self.reveal_thread_button(button, window, cx)
    }

    pub(super) fn message_menu_button(
        &self,
        (current, enabled): (&ThreadSummary, bool),
        point: ForkPoint,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = view.palette;
        let scroll = &view.reading.handle;
        let thread = current.thread.clone();
        let keyboard = thread.clone();
        let name = match point.message {
            ForkMessage::Reply => "reply".into(),
            ForkMessage::Message => "message".into(),
            ForkMessage::Steer(index) => format!("steer-{index}"),
        };
        let id = format!("message-menu:{}:{name}", point.turn);
        div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(format!("More for {}", source_label(point)))
            .aria_disabled(!enabled)
            .relative()
            .flex_none()
            .size(px(26.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(transparent_black())
            .when(enabled, |d| {
                reveal_on_focus(d, &[scroll], window, cx)
                    .cursor_pointer()
                    .focus(style::button_focus(p))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            })
            .child(icon("more", p.muted, 15.))
            .child(self.thread_control(id.clone()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled && let Some(at) = this.control_anchor(&id) {
                    this.open_message_menu(keyboard.clone(), point, at, w, cx);
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if enabled {
                    cx.stop_propagation();
                    this.open_message_menu(thread.clone(), point, event.position(), w, cx);
                }
            }))
    }

    pub(super) fn branch_message(
        &self,
        controller: &AgentRenderSnapshot,
        (turn, message): (&agent::Turn, ForkMessage),
        row: Div,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let point = ForkPoint {
            turn: turn.turn,
            message,
        };
        let p = view.palette;
        let scroll = &view.reading.handle;
        let state = &controller.state;
        let Some(source @ (current, enabled)) = message_source(controller) else {
            return view.reading.message(point, row);
        };
        let right = current.thread.clone();
        let content = if point.message == ForkMessage::Reply {
            let tools = div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(self.copy_reply_button(&current.thread, turn, p, window, cx))
                .child(self.message_menu_button(source, point, view, window, cx));
            let reply = div().w_full().flex().flex_col().gap(px(6.));
            if chrome::tiny_display(window, p) {
                reply.child(tools).child(row)
            } else {
                reply.child(row).child(tools)
            }
        } else {
            row
        };
        let mut group = div().w_full().flex().flex_col().child(content).on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                if enabled {
                    cx.stop_propagation();
                    this.open_message_menu(right.clone(), point, event.position, w, cx);
                }
            }),
        );
        let can_open = state.connected() && !state.is_busy() && self.quote_send_blocker(cx).is_none();
        for child in state.threads().iter().filter(|child| {
            !child.archived
                && child
                    .fork
                    .as_ref()
                    .is_some_and(|f| f.thread == current.thread && f.point == point)
        }) {
            let thread = child.thread.clone();
            let keyboard = thread.clone();
            let id = format!("fork-child:{thread}");
            group = group.child(
                relation(
                    &id,
                    format!("Fork · {}", child.title.trim_start_matches("Fork · ")),
                    can_open,
                    p,
                )
                .child(self.thread_control(id))
                .when(can_open, |d| {
                    reveal_on_focus(d, &[scroll], window, cx)
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            this.open_thread_link(keyboard.clone(), None, w, cx);
                        }))
                        .on_click(cx.listener(move |this, _, w, cx| this.open_thread_link(thread.clone(), None, w, cx)))
                }),
            );
        }
        view.reading.message(point, group)
    }

    pub(super) fn fork_origin(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let current = active(state)?;
        let fork = current.fork.as_ref()?;
        let source = state.threads().iter().find(|t| !t.archived && t.thread == fork.thread);
        let label = format!(
            "{} {} · {}",
            if fork.before { "Edited from" } else { "From" },
            source_label(fork.point),
            source.map_or("Source unavailable", |t| t.title.as_str())
        );
        let action = ThreadAction::OpenOrigin {
            thread: fork.thread.clone(),
            point: fork.point,
        };
        let id = controls::control_id(&action);
        let keyboard = action.clone();
        let enabled =
            source.is_some() && state.connected() && !state.is_busy() && self.quote_send_blocker(cx).is_none();
        Some(
            div()
                .flex_none()
                .w(px(column))
                .mx_auto()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .child(
                    relation(&id, label, enabled, p)
                        .flex_1()
                        .child(self.control(id, false))
                        .when(enabled, |d| {
                            d.on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                cx.stop_propagation();
                                this.action(keyboard.clone(), w, cx);
                            }))
                            .on_click(cx.listener(move |this, _, w, cx| this.action(action.clone(), w, cx)))
                        }),
                )
                .when(fork.native, |d| {
                    d.child(
                        div()
                            .text_size(p.interface.px(style::META))
                            .text_color(rgb(p.muted))
                            .child("Native fork"),
                    )
                }),
        )
    }

    pub(super) fn fork_history_note(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<(u64, Div)> {
        let state = &controller.state;
        if controller.forking {
            let pending = div()
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child("Opening fork…");
            return Some((state.turns().last()?.turn, pending));
        }
        let row = active(state)?;
        let fork = row.fork.as_ref()?;
        let inherited = fork.inherited_turns();
        let fresh = row.turns == inherited && state.turns().last().is_some_and(|t| t.turn == inherited);
        if fork.native && fork.copy.is_none() {
            return None;
        }
        let folder = display_folder_path(&row.cwd, controller.project.browse_home.as_deref());
        let label = if fork.copy.is_some() {
            format!("Separate copy · {folder}")
        } else {
            format!("Working in {folder}")
        };
        let detail = if fresh && fork.copy.is_none() && fork.at_turn_boundary() {
            "If the harness cannot fork here, the Agent starts with up to 64 KiB of conversation text and can read the rest on demand."
        } else {
            "Separate session · Up to 64 KiB of conversation text at the start. The Agent can read the rest on demand."
        };
        let mut note = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(17.))
            .text_color(rgb(p.muted))
            .child(detail)
            .child("Attachments, tool activity, shares and root allowance stay with the source. The mode carries over.")
            .child(div().text_color(rgb(p.text)).child(label));
        if fresh && row.project.is_some() {
            let action = ThreadAction::ForkFolder(FolderAction::Show);
            note = note.child(div().flex().child(self.button(
                "fork-folders",
                if fork.copy.is_some() {
                    "Change folder"
                } else {
                    "Separate copy…"
                },
                action,
                state.connected() && !state.is_busy(),
                p,
                cx,
            )));
        }
        Some((fork.point.turn, note))
    }

    fn folder_choices(&self, folder: &ForkFolders, connected: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut list = div().w_full().flex().flex_col().gap(px(10.));
        if let Some(error) = &folder.error {
            list = list.child(div().text_color(rgb(p.danger())).child(error.clone()));
        }
        if folder.selected.is_some() {
            list = list.child(div().flex().child(self.button(
                "fork-original",
                "Use project folder",
                ThreadAction::ForkFolder(FolderAction::Original),
                connected,
                p,
                cx,
            )));
        }
        if folder.source.is_none() && folder.copies.is_empty() && connected && folder.error.is_none() {
            list = list.child("No matching project folder is available to copy.");
        }
        if let Some(path) = &folder.source {
            let detail = "Copy current work. Git projects get a new branch in a separate worktree. Sensitive and generated files may be excluded.";
            let create = self.button(
                "fork-create",
                "Create and use a copy",
                ThreadAction::ForkFolder(FolderAction::Create),
                connected,
                p,
                cx,
            );
            list = list
                .child(div().text_color(rgb(p.text)).child(path.clone()))
                .child(detail)
                .child(div().flex().child(create));
        }
        for row in folder
            .copies
            .iter()
            .filter(|s| folder.source.as_ref().is_none_or(|path| path == &s.copy.source.path))
        {
            let copy = &row.copy;
            let selected = folder.selected.as_ref() == Some(&copy.id);
            let available = row.source_available && row.working_available;
            let omitted: u64 = copy.exclusions.iter().map(|e| e.count).sum();
            let mut choice = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_color(rgb(p.text)).child(copy.working.path.clone()))
                .child(format!("{} files · {omitted} excluded", copy.files));
            if let Some(git) = &copy.git {
                choice = choice.child(format!("Branch · {}", git.branch));
            }
            let label = if !available {
                "Folder unavailable"
            } else if selected {
                "Selected"
            } else {
                "Use this copy"
            };
            list = list.child(choice.child(div().flex().child(self.button(
                SharedString::from(format!("copy-{}", copy.id)),
                label,
                ThreadAction::ForkFolder(FolderAction::Choose(copy.id.clone())),
                connected && available && !selected,
                p,
                cx,
            ))));
        }
        if folder.before.is_some() {
            list = list.child(div().flex().child(self.button(
                "fork-more",
                "Earlier copies",
                ThreadAction::ForkFolder(FolderAction::More),
                connected,
                p,
                cx,
            )));
        }
        list
    }

    pub(super) fn fork_folder_layer(
        &self,
        folder: &ForkFolders,
        connected: bool,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let size = window.viewport_size();
        let panel = div()
            .id("fork-folders-panel")
            .role(Role::Dialog)
            .aria_label("Separate copy")
            .w((size.width - px(28.)).min(px(420.)))
            .max_h(size.height - px(32.))
            .p(px(14.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(rgb(p.text))
            .child(
                div()
                    .flex_none()
                    .text_size(p.interface.px(style::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Separate copy"),
            )
            .child(
                div()
                    .id("fork-copy-list")
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(17.))
                    .text_color(rgb(p.muted))
                    .when(!folder.busy(), |list| {
                        list.child(self.folder_choices(folder, connected, p, cx))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if folder.busy() { "Checking your choice…" } else { "" })
                    .child(self.button(
                        "fork-close",
                        "Close",
                        ThreadAction::ForkFolder(FolderAction::Close),
                        !folder.busy(),
                        p,
                        cx,
                    )),
            );
        div().size_full().flex().items_center().justify_center().child(panel)
    }
}
