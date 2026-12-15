// SPDX-License-Identifier: MIT
use super::controls::FolderRowSpec;
use super::picker::folder_rows;
use super::turn::{failure_card, field_fill, yolo_amber};
use super::*;

pub(super) fn wait_came_line(message: &str) -> String {
    let first = message.lines().next().unwrap_or_default();
    match first
        .strip_prefix("[A wait you set came: ")
        .and_then(|rest| rest.strip_suffix(".]"))
    {
        Some(what) if !what.trim().is_empty() => format!("A wait came: {what}"),
        _ => "A wait the Agent set came".to_string(),
    }
}

/// The tallest the rows of the waits strip grow before they scroll: three
/// rows and a part of the fourth, so it shows there are more.
const WAITS_STRIP_MAX: f32 = 196.;

/// How a wait's line in the strip reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WaitTone {
    Held,
    Came,
    Quiet,
}

pub(super) fn wait_icon(on: &str) -> &'static str {
    match on {
        "time" => "clock",
        "process_exited" => "terminal",
        _ => "application",
    }
}

/// When a wait on the clock next comes, in the person's own time.
fn wait_when(next: i64, today: chrono::NaiveDate) -> String {
    use chrono::TimeZone;
    let Some(at) = chrono::Local.timestamp_opt(next, 0).single() else {
        return String::new();
    };
    let date = at.date_naive();
    let clock = at.format("%H:%M");
    if date == today {
        format!("today at {clock}")
    } else if today.succ_opt() == Some(date) {
        format!("tomorrow at {clock}")
    } else {
        format!("on {} at {clock}", at.format("%a, %b %-d"))
    }
}

/// Why one of the header's further actions cannot be taken now.
pub(super) fn header_action_off(connected: bool) -> &'static str {
    if connected {
        "Not while a turn is working"
    } else {
        "Lever is out of reach"
    }
}

/// What a wait waits on, as the strip says it: a time for once in the
/// person's own time, and anything else as Lever says it.
pub(super) fn wait_title(wait: &agent::types::WaitWire, today: chrono::NaiveDate) -> String {
    match (wait.on.as_str(), wait.repeat, wait.next) {
        ("time", false, Some(next)) => {
            let when = wait_when(next, today);
            let mut chars = when.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => wait.what.clone(),
            }
        }
        _ => wait.what.clone(),
    }
}

/// The line under a wait in the strip: why it is held, that it came, or when
/// it comes and how often.
pub(super) fn wait_line(wait: &agent::types::WaitWire, today: chrono::NaiveDate) -> (String, WaitTone) {
    match wait.held.as_deref() {
        Some("too-often") => {
            return (
                "Held: it came too often. Your next message lifts it.".into(),
                WaitTone::Held,
            );
        }
        Some("passed") => {
            return ("Passed while it was held. It will not come.".into(), WaitTone::Quiet);
        }
        Some(_) => return ("Held until your next message".into(), WaitTone::Held),
        None => {}
    }
    if wait.came {
        return ("Came. Its turn starts when the thread is free.".into(), WaitTone::Came);
    }
    let mut parts = Vec::new();
    match (wait.on.as_str(), wait.repeat, wait.next) {
        ("time", true, Some(next)) => parts.push(format!("Next: {}", wait_when(next, today))),
        (_, true, _) => parts.push("Each time".to_string()),
        _ => parts.push("Once".to_string()),
    }
    match wait.turns {
        0 => {}
        1 => parts.push("started 1 turn".into()),
        n => parts.push(format!("started {n} turns")),
    }
    (parts.join(" · "), WaitTone::Quiet)
}

/// What the drawer shows in its main part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    /// Where Models come from, before the first thread.
    Choice,
    /// The list of threads.
    List,
    /// The thread in front, or a new one.
    Thread,
    /// A question about the thread in front: make it a project, or delete it.
    Form,
}

/// Whether the header carries the New thread button: over the list and over
/// a thread, unless the list is beside the thread, as a split layout has it,
/// and carries it at its own head.
pub(super) fn bar_offers_new_thread(view: View, layout: Layout) -> bool {
    matches!(view, View::List | View::Thread) && layout != Layout::Split
}

pub(super) struct HeaderContext {
    pub(super) beside: bool,
    pub(super) width: f32,
    pub(super) layout: Layout,
    pub(super) view: View,
    pub(super) mark: ImageSource,
    pub(super) palette: Palette,
}

impl AgentSurface {
    /// Where the person types to narrow the list of threads.
    pub(super) fn filter_field(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.filter_input.focus_handle(cx).is_focused(window);
        div()
            .relative()
            .w_full()
            .h(px(30.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(field_fill(p)))
            .border_1()
            .border_color(rgb(if focused {
                p.focus
            } else {
                style::mix(p.canvas, p.line, 0.30)
            }))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(div().flex_none().child(icon("search", p.muted, 14.)))
            .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
            .child(tracked(&self.frame, "filter".into(), false))
    }

    /// The control that starts a thread: in the header, and at the head of
    /// the list where it is beside a thread.
    pub(super) fn new_thread_button(&self, enabled: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        style::icon_button("new-agent-thread", "new-thread", "New thread (Ctrl+N)", enabled, p)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(tracked(&self.frame, "new-thread".into(), false))
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.action(ThreadAction::New, w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled {
                    this.action(ThreadAction::New, w, cx);
                }
            }))
    }

    /// The mark and a name, at the start of a bar.
    fn brand(&self, name: &'static str, state: &agent::AgentState, mark: ImageSource, p: Palette) -> Div {
        let waiting = state.threads().iter().filter(|t| t.waiting && !t.archived).count();
        let trouble = if !state.configured() || !state.connected() {
            Some(if name == "Threads" { "Offline" } else { "Not reachable" })
        } else if state.no_harness() {
            Some("No harness")
        } else {
            None
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(img(mark).flex_none().size(px(16.)).object_fit(ObjectFit::Contain))
            .child(
                div()
                    .flex_none()
                    .text_size(px(style::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .when(name == "Threads" && waiting > 0 && trouble.is_none(), |d| {
                let label = format!("{waiting} waiting");
                d.child(
                    div()
                        .id("waiting-count")
                        .role(Role::Status)
                        .aria_label(label.clone())
                        .min_w_0()
                        .text_ellipsis()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::mix(p.canvas, p.warning(), 0.16)))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.warning()))
                        .child(label),
                )
            })
            .when_some(trouble, |d, trouble| {
                d.child(
                    div()
                        .id("thread-connection")
                        .role(Role::Status)
                        .aria_label(trouble)
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::hover_fill(p)))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(trouble),
                )
            })
    }

    pub(super) fn thread_back_button(
        &self,
        back: ThreadAction,
        show_label: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fill = style::hover_fill(p);
        let review = matches!(back, ThreadAction::Open(_));
        let (label, action) = match back {
            ThreadAction::List => ("Threads", "threads"),
            ThreadAction::Open(_) => ("Back", "review-back"),
            _ => ("Back", "back"),
        };
        let click = back.clone();
        div()
            .id("agent-thread-list")
            .tab_index(0)
            .role(Role::Button)
            .aria_label(if review { "Back to parent thread" } else { label })
            .border_1()
            .border_color(transparent_black())
            .focus(move |s| s.border_color(rgb(p.focus)))
            .relative()
            .flex_none()
            .h(px(style::CONTROL))
            .pl(px(2.))
            .pr(px(8.))
            .mr(px(4.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .text_size(px(style::UI))
            .text_color(rgb(p.muted))
            .hover(move |s| s.bg(rgb(fill)).text_color(rgb(p.text)))
            .child(icon("chevron-left", p.muted, 16.))
            .when(show_label, |b| b.child(label))
            .child(tracked(&self.frame, action.into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(back.clone(), w, cx);
            }))
    }

    fn hide_review(
        &self,
        parent: &crowbar_protocol::lever::TaskParent,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let action = ThreadAction::Open(parent.thread.clone());
        let click = action.clone();
        let label = match parent.kind {
            crowbar_protocol::lever::TaskKind::Review => "Hide review",
            crowbar_protocol::lever::TaskKind::Research => "Hide research",
            crowbar_protocol::lever::TaskKind::Other(_) => "Hide task",
        };
        div()
            .id("hide-review")
            .relative()
            .flex_none()
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!enabled)
            .text_size(px(style::SMALL))
            .text_color(rgb(if enabled { evidence::link_ink(p) } else { p.muted }))
            .h(px(24.))
            .px(px(5.))
            .font_weight(FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(move |s| s.border_color(rgb(p.focus)))
            .child(label)
            .child(self.control("review-hide".into(), false))
            .tooltip(move |_, cx| {
                cx.new(|_| style::Tip::new("Return to the parent without stopping work", p))
                    .into()
            })
            .when(enabled, |b| {
                b.tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.action(action.clone(), w, cx);
                    }))
            })
    }

    /// The bar over the drawer's main part: where the person is, and the
    /// controls of the surface itself.
    pub(super) fn header(
        &self,
        controller: &AgentRenderSnapshot,
        meta: HeaderContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let HeaderContext {
            beside,
            width,
            layout,
            view,
            mark,
            palette: p,
        } = meta;
        let state = &controller.state;
        let free = state.connected() && !state.loading() && !state.sending();
        let back_to = state
            .attached_parent()
            .filter(|_| view == View::Thread)
            .map(|link| link.thread.clone());
        let split = layout == Layout::Split && back_to.is_none();
        let titled = matches!(view, View::Thread | View::Form);
        let popped = self.popped;
        let client_frame = matches!(window.window_decorations(), Decorations::Client { .. });
        let mut bar = div()
            .flex_none()
            .h(px(AGENT_HEADER_HEIGHT))
            .pl(px(if beside || split {
                style::column_inset(width)
            } else if titled {
                8.
            } else {
                style::GUTTER
            }))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .when(popped && client_frame, |d| {
                d.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
                    if event.click_count >= 2 {
                        window.zoom_window();
                    } else {
                        window.start_window_move();
                    }
                })
            });
        if titled {
            if !split && !beside {
                let back_to_parent = back_to.is_some();
                let back = if let Some(parent) = back_to {
                    ThreadAction::Open(parent)
                } else if view != View::Form {
                    ThreadAction::List
                } else if controller.confirm_delete {
                    ThreadAction::CancelDelete
                } else {
                    ThreadAction::CancelMakeProject
                };
                bar = bar.child(self.thread_back_button(
                    back,
                    width >= 400. || view == View::Form || back_to_parent,
                    p,
                    cx,
                ));
            }
            // Show the targeted thread when confirming deletion of a non-active thread.
            let asked = controller
                .delete_target
                .as_deref()
                .filter(|_| controller.confirm_delete)
                .and_then(|id| state.threads().iter().find(|t| t.thread == id));
            let (title, cwd) = match asked {
                Some(thread) => (rows::row_title_or_untitled(&thread.title), Some(thread.cwd.as_str())),
                None => (
                    state.title().map_or_else(|| "New thread".into(), str::to_string),
                    state.cwd(),
                ),
            };
            // Omit "~" subtitle because non-project threads run in home.
            let folder = cwd
                .filter(|cwd| !cwd.is_empty())
                .map(|cwd| display_folder_path(cwd, controller.project.browse_home.as_deref()))
                .filter(|folder| folder != "~");
            let origin = state.attached_parent().filter(|_| view == View::Thread);
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .text_size(px(style::UI))
                            .line_height(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_ellipsis()
                            .when(origin.is_none() && folder.is_none(), |d| d.line_clamp(2))
                            .child(title),
                    )
                    .when_some(origin, |d, parent| {
                        let mut row = div()
                            .w_full()
                            .min_w_0()
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.muted));
                        let turn = format!("Parent turn {}", parent.turn);
                        if beside {
                            row = row
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .mb(px(-3.))
                                .child(div().min_w_0().text_ellipsis().child(turn))
                                .child("·")
                                .child(self.hide_review(parent, state.connected() && !state.is_busy(), p, cx));
                        } else {
                            let name = state
                                .threads()
                                .iter()
                                .find(|t| t.thread == parent.thread)
                                .map_or_else(|| "Parent thread".into(), |t| rows::row_title_or_untitled(&t.title));
                            row = row.text_ellipsis().child(format!("{turn} · {name}"));
                        }
                        d.child(row)
                    })
                    .when_some(folder.filter(|_| origin.is_none()), |d, folder| {
                        d.child(
                            div()
                                .w_full()
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .text_ellipsis()
                                .child(folder),
                        )
                    }),
            );
        } else if split {
            bar = bar.child(div().flex_1());
        } else {
            let name = if view == View::List { "Threads" } else { "Agent" };
            bar = bar.child(self.brand(name, state, mark, p));
        }
        if !beside && (view != View::Thread || state.attached_parent().is_none()) && bar_offers_new_thread(view, layout)
        {
            bar = bar.child(self.new_thread_button(free, p, cx));
        }
        let workspace_thread = state
            .thread()
            .filter(|_| view == View::Thread)
            .filter(|thread| crate::agent_workspaces::thread_has_windows(&self.model.read(cx).snapshot, thread))
            .map(str::to_string);
        if let Some(thread) = workspace_thread {
            bar = bar.child(
                style::icon_button("agent-workspace", "display", "Go to the Agent's workspace", true, p)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(tracked(&self.frame, "agent-workspace".into(), false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        log::info!("SHELL agent workspace show thread={thread}");
                        this.model.read(cx).compositor.show_agent_workspace(thread.clone());
                    })),
            );
        }
        let in_thread = view == View::Thread && state.thread().is_some() && state.thread_options_available();
        let can_project = state.connected() && !state.mode_locked();
        if in_thread && state.thread_has_root_allowance() {
            bar = bar.child(self.root_allowance_control(state, p, cx));
        }
        let show_actions = split && width >= 520.;
        if in_thread && show_actions {
            let can_root = state.connected();
            let why_not = header_action_off(state.connected());
            let labelled = move |id: &'static str, glyph: &'static str, label: &'static str, enabled: bool| {
                div()
                    .id(id)
                    .relative()
                    .flex_none()
                    .h(px(style::CONTROL))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .tab_index(0)
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .when(enabled, |b| {
                        b.cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    })
                    .when(!enabled, |b| {
                        b.opacity(0.55)
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(why_not, p)).into())
                    })
                    .child(icon(glyph, p.muted, 15.))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            };
            if !state.thread_has_root_allowance() {
                bar = bar.child(
                    labelled("agent-root-allowance", "shield-root", "Act as root", can_root)
                        .child(tracked(&self.frame, "root-allowance".into(), false))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if can_root {
                                this.dispatch_intent(AgentIntent::SwitchRootAllowance(true), w, cx);
                            }
                        })),
                );
            }
            bar = bar.child(
                labelled("agent-make-project", "folder-plus", "Make a project", can_project)
                    .child(tracked(&self.frame, "make-project".into(), false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if can_project {
                            this.action(ThreadAction::AskMakeProject, w, cx);
                        }
                    })),
            );
        }
        if in_thread && !show_actions {
            bar = bar.child(
                style::icon_button("agent-thread-more", "more", "More for this thread", true, p)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(controller.header_menu, |b| b.bg(rgb(style::hover_fill(p))))
                    .child(tracked(&self.frame, "thread-more".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.action(ThreadAction::HeaderMenu, w, cx);
                    })),
            );
        }
        let dock_button = style::icon_button(
            "agent-pop-out",
            if popped { "dock-right" } else { "pop-out" },
            if popped {
                "Back to the drawer (Ctrl+O)"
            } else {
                "Pop out into a window (Ctrl+O)"
            },
            !controller.project_form_open,
            p,
        )
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.prevent_default();
            cx.stop_propagation();
        })
        .child(tracked(
            &self.frame,
            if popped { "dock".into() } else { "pop-out".into() },
            false,
        ))
        .on_click(cx.listener(move |this, _, w, cx| this.move_to(!popped, w, cx)));

        let dock_button = dock_button.when(!popped && state.task_parent().is_none(), |d| d.ml(px(8.)));
        if !popped {
            let close = style::icon_button(
                "close-agent-surface",
                "close",
                "Put away the drawer (Super+Space)",
                true,
                p,
            )
            .child(tracked(&self.frame, "close".into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(|this, _, w, cx| this.put_away(w, cx)));
            return bar.child(
                div()
                    .id("drawer-controls")
                    .role(Role::Group)
                    .aria_label("Drawer controls")
                    .flex_none()
                    .flex()
                    .gap(px(4.))
                    .when(beside, |d| {
                        d.rounded(px(style::RADIUS_M))
                            .bg(rgb(style::block_fill(p)))
                            .items_center()
                            .pl(px(8.))
                            .text_size(px(style::META))
                            .text_color(rgb(p.muted))
                            .child("Drawer")
                    })
                    .child(dock_button)
                    .child(close),
            );
        }

        if !client_frame {
            return bar.child(dock_button);
        }
        let controls_focus = window
            .use_keyed_state("agent-window-controls-focus", cx, |_, cx| {
                crowbar_ui::WindowControlFocus::new(cx)
            })
            .read(cx)
            .clone();
        let surface = cx.entity().downgrade();
        let controls = crowbar_ui::window_controls(p.to_ui_palette(), window, move |w, cx| {
            let _ = surface.update(cx, |this, cx| this.put_away(w, cx));
        })
        .id_prefix("agent-window")
        .focus(&controls_focus);

        bar.child(dock_button.mr(px(8.))).child(controls)
    }

    /// The further actions of a thread, under its header where the drawer is
    /// too narrow to show each as its own control: letting it act as root,
    /// and making it a project.
    pub(super) fn header_menu_layer(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let state = &controller.state;
        if !controller.header_menu || state.thread().is_none() || !state.thread_options_available() {
            return None;
        }
        let can_root = state.connected();
        let can_project = state.connected() && !state.mode_locked();
        let why_not = header_action_off(state.connected());
        let item = move |id: &'static str, glyph: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(id)
                .relative()
                .w_full()
                .min_h(px(32.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(style::UI))
                .text_color(rgb(if enabled { p.text } else { p.muted }))
                .when(enabled, |row| {
                    row.cursor_pointer()
                        .hover(move |s| s.bg(rgb(style::popover_row_focus(p))))
                })
                .child(div().flex_none().child(icon(glyph, p.muted, 15.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(label)
                        .when(!enabled, |col| {
                            col.child(
                                div()
                                    .text_size(px(style::META))
                                    .line_height(px(15.))
                                    .text_color(rgb(p.muted))
                                    .child(why_not),
                            )
                        }),
                )
        };
        let mut menu = div()
            .id("agent-thread-menu")
            .absolute()
            .top(px(AGENT_HEADER_HEIGHT - 6.))
            .right(px(44.))
            .w(px(248.))
            .p(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if !state.thread_has_root_allowance() {
            menu = menu.child(
                item("agent-root-allowance", "shield-root", "Act as root", can_root)
                    .child(tracked(&self.frame, "root-allowance".into(), false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if can_root {
                            this.action(ThreadAction::HeaderMenu, w, cx);
                            this.dispatch_intent(AgentIntent::SwitchRootAllowance(true), w, cx);
                        }
                    })),
            );
        }
        menu = menu.child(
            item("agent-make-project", "folder-plus", "Make a project", can_project)
                .child(tracked(&self.frame, "make-project".into(), false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if can_project {
                        this.action(ThreadAction::AskMakeProject, w, cx);
                    }
                })),
        );
        Some(
            deferred(
                div()
                    .id("agent-thread-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.action(ThreadAction::HeaderMenu, w, cx);
                        }),
                    )
                    .child(menu),
            )
            .with_priority(2),
        )
    }

    /// The thread's root allowance, in its header. Off, a shield
    /// that asks Fulcrum for its ask; on, an amber `Root ✕` that turns it off
    /// at once.
    pub(super) fn root_allowance_control(
        &self,
        state: &agent::AgentState,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let thread = state.thread().map_or_default(str::to_string);
        if state.thread_has_root_allowance() {
            let amber = yolo_amber(p);
            let ground = style::mix(p.canvas, amber, 0.16);
            let hover = style::mix(p.canvas, amber, 0.30);
            return div()
                .id("agent-root-allowance")
                .relative()
                .flex_none()
                .h(px(24.))
                .pl(px(8.))
                .pr(px(6.))
                .mr(px(2.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(ground))
                .border_1()
                .border_color(rgb(amber))
                .flex()
                .items_center()
                .gap(px(4.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(hover)))
                .text_size(px(style::META))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(p.text))
                .child("Root")
                .child(icon("close", p.text, 12.))
                .child(tracked(&self.frame, "root-allowance".into(), false))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .tooltip(move |_, cx| {
                    cx.new(|_| style::Tip {
                        label: format!("Thread {thread} acts as root. Click to end it.").into(),
                        palette: p,
                    })
                    .into()
                })
                .on_click(cx.listener(|this, _, w, cx| {
                    this.dispatch_intent(AgentIntent::SwitchRootAllowance(false), w, cx);
                }));
        }
        let can = state.connected();
        style::icon_button(
            "agent-root-allowance",
            "shield-root",
            format!("Let thread {thread} act as root with no ask"),
            can,
            p,
        )
        .child(tracked(&self.frame, "root-allowance".into(), false))
        .on_click(cx.listener(move |this, _, w, cx| {
            if can {
                this.dispatch_intent(AgentIntent::SwitchRootAllowance(true), w, cx);
            }
        }))
    }

    /// The list of threads beside the thread, when the drawer is wide.
    pub(super) fn sidebar(
        &self,
        controller: &AgentRenderSnapshot,
        mark: ImageSource,
        width: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let free = state.connected() && !state.loading() && !state.sending() && !state.needs_first_run_card();
        let fill = if p.is_dark() {
            style::mix(p.canvas, p.surface, 0.3)
        } else {
            style::mix(p.canvas, p.surface, 0.6)
        };
        let mut list = div()
            .id("agent-sidebar")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(6.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(24.));
        list = list.child(self.thread_rows(controller, false, p, cx));
        div()
            .flex_none()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(fill))
            .child(
                div()
                    .flex_none()
                    .h(px(AGENT_HEADER_HEIGHT))
                    .pl(px(style::GUTTER))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(self.brand("Threads", state, mark, p))
                    .child(self.new_thread_button(free, p, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .pt(px(12.))
                    .child(self.filter_field(p, window, cx)),
            )
            .child(list)
            .child(self.thread_list_footer("sidebar-settings", p, cx))
    }

    /// Quiet footer at the foot of the thread list with a gear at its left to
    /// open Lever Settings.
    pub(super) fn thread_list_footer(&self, id: &'static str, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .w_full()
            .h(px(40.))
            .px(px(8.))
            .flex()
            .items_center()
            .child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label("Lever Settings")
                    .relative()
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(px(style::UI))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    .child(icon("gear", p.muted, 14.))
                    .child("Lever Settings")
                    .child(tracked(&self.frame, id.to_string(), false))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.action(ThreadAction::OpenSettings { page: None }, w, cx);
                    })),
            )
    }

    /// The popup that makes the thread a project: the ways to do it, then
    /// the one taken. A new project is named and goes in ~/Projects; a local
    /// folder is looked for and used as it is.
    pub(super) fn project_popup(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let proj = &controller.project;
        let home = proj.browse_home.as_deref();
        let step = self.project_step;
        let query = self.project_search.read(cx).text().trim().to_lowercase();
        let busy = state.loading();
        let label = |text: &'static str| {
            div()
                .text_size(px(style::SMALL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .child(text)
        };
        let field = |input: Entity<crowbar_ui::TextInput>, control: &'static str, glyph: Option<&'static str>| {
            let focused = input.focus_handle(cx).is_focused(window);
            div()
                .relative()
                .w_full()
                .h(px(34.))
                .pl(px(8.))
                .pr(px(4.))
                .rounded(px(style::RADIUS_M))
                .bg(rgb(field_fill(p)))
                .border_1()
                .border_color(rgb(if focused { p.focus } else { p.line }))
                .flex()
                .items_center()
                .gap(px(6.))
                .when_some(glyph, |d, glyph| {
                    d.child(div().flex_none().child(icon(glyph, p.muted, 14.)))
                })
                .child(div().flex_1().min_w_0().child(input))
                .child(tracked(&self.frame, control.into(), false))
        };
        let title = match step {
            ProjectStep::Sources => "Make this thread a project",
            ProjectStep::Name => "New project",
            ProjectStep::Folder => "Local folder",
        };
        let mut bar = div()
            .w_full()
            .h(px(44.))
            .pl(px(if step == ProjectStep::Sources { 14. } else { 6. }))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(4.));
        if step != ProjectStep::Sources {
            bar = bar.child(
                style::icon_button("agent-project-back", "chevron-left", "Back (Esc)", true, p)
                    .child(tracked(&self.frame, "project-back".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| this.project_back(w, cx))),
            );
        }
        bar = bar
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(style::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .text_ellipsis()
                    .child(title),
            )
            .child(
                style::icon_button("agent-project-close", "close", "Close", true, p)
                    .child(tracked(&self.frame, "project-close".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.action(ThreadAction::CancelMakeProject, w, cx);
                    })),
            );
        let mut card = div()
            .id("agent-project")
            .w(px((column - 2. * style::GUTTER).min(520.)))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, w, cx| {
                this.action(ThreadAction::CancelMakeProject, w, cx);
            }))
            .child(bar);

        match step {
            ProjectStep::Sources => {
                let sources = project_sources("");
                let on = self.project_row.min(sources.len().saturating_sub(1));
                let mut rows = div().w_full().p(px(6.)).flex().flex_col().gap(px(2.));
                for (at, (key, glyph, name, says)) in sources.into_iter().enumerate() {
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!("project-source-{key}")))
                            .relative()
                            .w_full()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(style::RADIUS_M))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .cursor_pointer()
                            .when(at == on, |r| {
                                r.bg(rgb(p.surface)).child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(10.))
                                        .bottom(px(10.))
                                        .w(px(2.))
                                        .rounded_full()
                                        .bg(rgb(p.focus)),
                                )
                            })
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(div().flex_none().child(icon(glyph, p.text, 18.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(style::BODY))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(p.text))
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(style::SMALL))
                                            .text_color(rgb(p.muted))
                                            .text_ellipsis()
                                            .child(says),
                                    ),
                            )
                            .child(div().flex_none().child(icon("chevron-right", p.muted, 14.)))
                            .child(tracked(&self.frame, format!("project-source:{key}"), false))
                            .on_click(cx.listener(move |this, _, w, cx| this.project_pick(key, w, cx))),
                    );
                }
                card = card.child(rows);
            }
            ProjectStep::Name => {
                let name = proj.name.trim();
                let checked = validate_project_form(&proj.name, &proj.folder, proj.place.as_deref());
                let can_confirm = state.connected() && !busy && !state.mode_locked() && checked.is_ok();
                let says = match (&checked, name.is_empty()) {
                    (_, true) => "The project's folder is made in ~/Projects.".to_string(),
                    (Ok(_), _) => "Will be made at".to_string(),
                    (Err(why), _) => why.clone(),
                };
                card = card.child(
                    div()
                        .w_full()
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(8.))
                        .child(label("Name"))
                        .child(field(self.project_name_input.clone(), "project-name", None))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(style::UI))
                                .line_height(px(20.))
                                .text_color(rgb(if checked.is_err() && !name.is_empty() {
                                    p.danger()
                                } else {
                                    p.muted
                                }))
                                .child(says)
                                .when(checked.is_ok() && !name.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .font_family("IBM Plex Mono")
                                            .text_size(px(style::SMALL))
                                            .text_color(rgb(p.text))
                                            .child(join_project_place("~/Projects", name)),
                                    )
                                }),
                        )
                        .child(div().pt(px(2.)).child(self.primary_button(
                            "confirm-make-project-btn",
                            if busy { "Making project…" } else { "Make project" },
                            ThreadAction::ConfirmMakeProject,
                            can_confirm,
                            p,
                            cx,
                        ))),
                );
            }
            ProjectStep::Folder => {
                let shown_dir = proj.browse_dir.as_deref().map(|dir| display_folder_path(dir, home));
                card = card.child(div().w_full().px(px(12.)).pt(px(12.)).child(field(
                    self.project_search.clone(),
                    "project-search",
                    Some("search"),
                )));
                if let Some(dir) = proj.browse_dir.clone() {
                    let listed = folder_rows(proj, &query);
                    let on = self.project_row.min(listed.len().saturating_sub(1));
                    let mut rows = div()
                        .id("agent-project-folders")
                        .w_full()
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .track_scroll(&self.project_scroll)
                        .px(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(2.));
                    for (at, (name, up, path)) in listed.iter().enumerate() {
                        rows = rows.child(self.folder_row(
                            FolderRowSpec {
                                id: SharedString::from(format!("project-dir-{at}")),
                                name: name.clone(),
                                note: up.then_some("up one folder"),
                                action: ThreadAction::BrowseProjectDir(path.clone()),
                                on: at == on,
                            },
                            p,
                            cx,
                        ));
                    }
                    if listed.is_empty() {
                        rows = rows.child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(if query.is_empty() {
                                    "No folders in here."
                                } else {
                                    "No folder here has that in its name."
                                }),
                        );
                    }
                    let can_use = state.connected() && !busy && !state.mode_locked();
                    card = card
                        .child(
                            div()
                                .px(px(14.))
                                .pt(px(10.))
                                .pb(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(label("Folders in"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::SMALL))
                                        .text_color(rgb(p.text))
                                        .text_ellipsis()
                                        .child(shown_dir.clone().unwrap_or_default()),
                                ),
                        )
                        .child(rows)
                        .child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .py(px(10.))
                                .mt(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .id("project-use-folder")
                                        .relative()
                                        .flex_none()
                                        .tab_index(0)
                                        .h(px(style::CONTROL))
                                        .px(px(12.))
                                        .rounded(px(style::RADIUS_S))
                                        .bg(rgb(p.accent))
                                        .border_2()
                                        .border_color(rgb(p.accent))
                                        .flex()
                                        .items_center()
                                        .text_size(px(style::UI))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.on_accent))
                                        .focus(move |s| s.border_dashed().border_color(rgb(style::primary_focus(p))))
                                        .when(can_use, |b| b.cursor_pointer().hover(Styled::underline))
                                        .when(!can_use, |b| b.opacity(0.5))
                                        .child(if busy { "Making project…" } else { "Use this folder" })
                                        .child(tracked(&self.frame, "project-use-folder".into(), false))
                                        .on_click({
                                            let dir = dir.clone();
                                            cx.listener(move |this, _, w, cx| {
                                                if can_use {
                                                    this.project_use_folder(dir.clone(), w, cx);
                                                }
                                            })
                                        })
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            if can_use {
                                                this.project_use_folder(dir.clone(), w, cx);
                                            }
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::SMALL))
                                        .text_color(rgb(p.muted))
                                        .text_ellipsis()
                                        .child(shown_dir.unwrap_or_default()),
                                ),
                        );
                } else {
                    card = card.child(
                        div()
                            .px(px(14.))
                            .py(px(12.))
                            .text_size(px(style::UI))
                            .text_color(rgb(p.muted))
                            .child(if proj.browse_loading {
                                "Reading folders…".to_string()
                            } else if busy {
                                format!("Making {} a project…", display_folder_path(&proj.folder, home))
                            } else {
                                display_folder_path(&proj.folder, home)
                            }),
                    );
                }
            }
        }
        if let Some(err) = proj.error.clone().or_else(|| state.error().map(str::to_string)) {
            card = card.child(div().w_full().px(px(12.)).pb(px(12.)).child(failure_card(err, p)));
        }
        card = card.child(
            div()
                .w_full()
                .px(px(14.))
                .py(px(8.))
                .font_family("IBM Plex Mono")
                .text_size(px(style::META))
                .text_color(rgb(p.muted))
                .child(match step {
                    ProjectStep::Sources => "↑↓ move   Enter pick   Esc close",
                    ProjectStep::Name => "Enter make project   Esc back",
                    ProjectStep::Folder => "↑↓ move   Enter open   Ctrl+Enter use   Esc back",
                }),
        );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(if p.is_dark() {
                rgba((p.canvas << 8) | 0xcc)
            } else {
                rgba((p.text << 8) | 0x47)
            })
            .flex()
            .justify_center()
            .items_start()
            .pt(px(AGENT_HEADER_HEIGHT + 24.))
            .child(card)
    }

    /// The thread's waits that outlast their turn, just above the message box:
    /// what each waits on, how it stands, and End.
    pub(super) fn waits_strip(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let waits = state.waits_of(state.thread()?);
        if waits.is_empty() {
            return None;
        }
        let enabled = state.connected();
        let today = chrono::Local::now().date_naive();
        let folded = controller.waits_folded;
        let held = waits.iter().filter(|wait| wait.held.is_some()).count();
        let heading = match waits.len() {
            1 => "1 wait".to_string(),
            n => format!("{n} waits"),
        };
        let rows = waits
            .into_iter()
            .map(|wait| {
                let (line, tone) = wait_line(wait, today);
                let title = wait_title(wait, today);
                let color = match tone {
                    WaitTone::Held => p.warning(),
                    WaitTone::Came => p.focus,
                    WaitTone::Quiet => p.muted,
                };
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_none().child(icon(
                        wait_icon(&wait.on),
                        if tone == WaitTone::Held { color } else { p.muted },
                        14.,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(style::UI))
                                    .line_height(px(18.))
                                    .text_color(rgb(p.text))
                                    .text_ellipsis()
                                    .line_clamp(2)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(style::SMALL))
                                    .text_color(rgb(color))
                                    .text_ellipsis()
                                    .child(line),
                            ),
                    )
                    .child(self.button(
                        SharedString::from(format!("end-wait-{}", wait.wait)),
                        "End",
                        ThreadAction::EndWait(wait.wait.clone()),
                        enabled,
                        p,
                        cx,
                    ))
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .w_full()
                .rounded(px(style::RADIUS_L))
                .bg(rgb(field_fill(p)))
                .py(px(4.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("agent-waits-fold")
                        .relative()
                        .w_full()
                        .px(px(12.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.text_color(rgb(p.text)))
                        .child(div().flex_none().child(heading))
                        .when(held > 0, |row| {
                            row.child(div().flex_none().child("·")).child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(p.warning()))
                                    .child(format!("{held} held")),
                            )
                        })
                        .child(div().flex_1())
                        .child(div().flex_none().child(icon(
                            if folded { "chevron-right" } else { "chevron-down" },
                            p.muted,
                            13.,
                        )))
                        .child(tracked(&self.frame, "waits".into(), true))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.action(ThreadAction::Waits, w, cx);
                        })),
                )
                .when(!folded, |strip| {
                    strip.child(
                        div()
                            .id("agent-waits-rows")
                            .w_full()
                            .max_h(px(WAITS_STRIP_MAX))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                }),
        )
    }

    pub(super) fn stop_control(
        &self,
        state: &agent::AgentState,
        narrow: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = state.task_parent().map_or("Stop", |task| match task.kind {
            _ if task.independent => "Stop thread",
            crowbar_protocol::lever::TaskKind::Review => "Stop review",
            crowbar_protocol::lever::TaskKind::Research => "Stop research",
            crowbar_protocol::lever::TaskKind::Other(_) => "Stop task",
        });
        self.stop_button(
            Some(if narrow { "Stop" } else { label }),
            label,
            AgentIntent::StopTurn,
            p,
            cx,
        )
    }

    pub(super) fn stop_button(
        &self,
        label: Option<&'static str>,
        tip: &'static str,
        intent: AgentIntent,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let parent = matches!(intent, AgentIntent::StopParent { .. });
        let id = if parent { "stop-parent" } else { "stop" };
        let click = intent.clone();
        div()
            .id(if parent {
                "stop-review-parent"
            } else {
                "stop-agent-turn"
            })
            .relative()
            .flex_none()
            .role(Role::Button)
            .aria_label(tip)
            .tab_index(0)
            .focus(move |s| s.border_color(rgb(p.focus)))
            .h(px(style::CONTROL))
            .when(label.is_none(), |b| {
                b.w(px(style::CONTROL))
                    .rounded_full()
                    .bg(rgb(style::mix(field_fill(p), p.danger(), 0.13)))
            })
            .when(label.is_some(), |b| {
                b.px(px(9.))
                    .gap(px(6.))
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(style::mix(p.canvas, p.text, 0.065)))
            })
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| {
                s.bg(rgb(style::mix(p.canvas, p.danger(), 0.21)))
                    .text_color(rgb(p.danger()))
            })
            .child(div().size(px(9.)).rounded(px(2.)).bg(rgb(p.danger())))
            .children(label)
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
            .child(tracked(&self.frame, id.into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, _, w, cx| {
                this.dispatch_intent(click.clone(), w, cx);
                this.focus_composer(w, cx);
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.dispatch_intent(intent.clone(), w, cx);
                this.focus_composer(w, cx);
            }))
    }

    fn question_button(
        &self,
        question: &agent::PendingQuestionSnapshot,
        label: &'static str,
        advance: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ready = self.reachable
            && !question.sending
            && (!advance
                || if question.is_last_question {
                    question.is_complete
                } else {
                    question.can_advance
                });
        let thread = question.thread.clone();
        let request = question.request_id.clone();
        let intent = if advance {
            AgentIntent::QuestionAdvance { request }
        } else {
            AgentIntent::QuestionPrevious { request }
        };
        let activate = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if ready && this.answering_thread(&thread, cx) {
                this.cancel_question_auto_advance();
                this.dispatch_intent(intent.clone(), w, cx);
                this.focus_composer(w, cx);
            }
        };
        let click = activate.clone();
        let id = if advance { "submit-answer" } else { "previous-question" };
        div()
            .id(if advance {
                "pending-question-advance"
            } else {
                "pending-question-previous"
            })
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!ready)
            .relative()
            .child(tracked(&self.frame, id.into(), false))
            .h(px(28.))
            .px(px(if advance { 11. } else { 9. }))
            .rounded(px(style::RADIUS_M))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(p.text))
            .when(advance, |b| {
                b.font_weight(FontWeight::SEMIBOLD)
                    .when(ready, |b| b.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
                    .when(!ready, |b| {
                        b.bg(rgb(style::mix(field_fill(p), p.line, 0.5)))
                            .text_color(rgb(p.muted))
                    })
            })
            .when(!ready, |b| b.opacity(0.45))
            .when(ready, |b| {
                b.tab_index(0)
                    .cursor_pointer()
                    .focus(move |s| s.border_color(rgb(if advance { p.on_accent } else { p.focus })))
                    .hover(move |s| {
                        s.bg(rgb(if advance {
                            style::mix(p.accent, p.text, 0.08)
                        } else {
                            style::hover_fill(p)
                        }))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| click(this, w, cx)))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        activate(this, w, cx);
                    }))
            })
            .child(label)
    }

    /// The message box, with the list above it and what the thread runs on
    /// under what is typed.
    pub(super) fn composer_area(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        focused: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let review = state.task_parent().is_some();
        // Enter takes a row of an open list, so the send control is quiet then.
        let can_send = state.can_send()
            && (!controller.draft.trim().is_empty()
                || !controller.staged_quotes.is_empty()
                || !controller.staged_images.is_empty()
                || !controller.staged_documents.is_empty())
            && controller.menu.is_none();
        let with_children = !review && state.attached_work() && controller.pending_question.is_none();
        let stop_control = (state.can_stop() && !review).then(|| {
            let tip = if state.attached_work() {
                "Stop all work in this thread and its attached threads"
            } else {
                "Stop"
            };
            self.stop_button(with_children.then_some("Stop all"), tip, AgentIntent::StopTurn, p, cx)
        });
        let send = if let Some(ref pq) = controller.pending_question {
            let compact = column < 520.;
            let primary_label = if pq.sending {
                "Submitting…"
            } else if !pq.is_last_question {
                if compact { "Next" } else { "Next question" }
            } else if compact && (!review || pq.question_count > 1) {
                "Submit"
            } else if pq.question_count > 1 {
                "Submit answers"
            } else {
                "Submit answer"
            };
            let mut actions = div().flex_none().flex().items_center().gap(px(6.));
            if pq.question_index > 0 {
                actions = actions.child(self.question_button(pq, "Previous", false, p, cx));
            }
            actions = actions.child(self.question_button(pq, primary_label, true, p, cx));
            if let Some(stop_btn) = stop_control {
                actions = actions.child(stop_btn);
            }
            actions.into_any_element()
        } else {
            let quote_count = controller.staged_quotes.len();
            let sends_quotes = matches!(agent::slash::typed(controller.draft.trim()), agent::slash::Typed::Words);
            let show_quote_pill = can_send && quote_count > 0 && sends_quotes && column >= 520.;
            let send_message = |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                if this.quote_editing_id().is_some() {
                    this.confirm_quote_popover(w, cx);
                }
                this.dispatch_intent(AgentIntent::Enter, w, cx);
                this.focus_composer(w, cx);
            };
            let send_btn = div()
                .id("send-agent-message")
                .role(Role::Button)
                .aria_label("Send message")
                .aria_disabled(!can_send)
                .border_1()
                .border_color(transparent_black())
                .relative()
                .flex_none()
                .h(px(style::CONTROL))
                .when(show_quote_pill, |btn| btn.pl(px(12.)).pr(px(10.)).gap(px(5.)))
                .when(!show_quote_pill, |btn| btn.w(px(style::CONTROL)))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(can_send, |btn| {
                    btn.bg(rgb(p.accent))
                        .tab_index(0)
                        .focus(move |s| s.border_color(rgb(style::primary_focus(p))))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(move |this, _, w, cx| send_message(this, w, cx)))
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            send_message(this, w, cx);
                        }))
                        .when(show_quote_pill, |btn| {
                            btn.text_size(px(style::SMALL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.on_accent))
                                .child(format!("Send {quote_count}"))
                        })
                        .child(icon("arrow-up", p.on_accent, if show_quote_pill { 14. } else { 16. }))
                })
                .when(!can_send, |btn| {
                    btn.bg(rgb(style::mix(field_fill(p), p.line, 0.28)))
                        .child(icon("arrow-up", p.muted, 16.))
                })
                .child(tracked(&self.frame, "send".into(), false));
            if let Some(stop_btn) = stop_control {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(stop_btn)
                    .child(send_btn)
                    .into_any_element()
            } else {
                send_btn.into_any_element()
            }
        };
        let compact = column < 520.;
        let stacked = compact || controller.pending_question.is_some() || (with_children && column < 600.);
        let settings = state
            .thread_options_available()
            .then(|| self.settings(state, column, p, cx));
        let buttons = self.composer_action_buttons(controller, p, cx);
        let mut toolbar = div().w_full().pl(px(12.)).pr(px(8.)).pb(px(8.)).flex();
        toolbar = if review && let Some(q) = &controller.pending_question {
            toolbar
                .pr(px(12.))
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .when(
                            !q.active_question.multi_select
                                && !q.active_question.options.is_empty()
                                && q.question_count == 1
                                && !q.collapsed,
                            |note| {
                                note.child(if q.custom_answer.trim().is_empty() {
                                    "Options submit immediately"
                                } else {
                                    "Enter to submit"
                                })
                            },
                        ),
                )
                .child(send)
        } else if review {
            toolbar
                .items_center()
                .justify_between()
                .child(buttons.unwrap_or_else(div))
                .child(send)
        } else if stacked {
            toolbar
                .flex_col()
                .gap(px(6.))
                .child(div().flex().children(settings))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(buttons.unwrap_or_else(div))
                        .child(send),
                )
        } else {
            toolbar
                .items_center()
                .gap(px(4.))
                .children(settings)
                .when_some(buttons, |row, btns| row.child(btns.mr(px(8.))))
                .child(send)
        };
        let ask = controller
            .pending_ask
            .as_ref()
            .filter(|_| docked_ask_visible(self.picker_open, controller.share_menu.is_some()));
        let question = ask.and_then(|ask| match &ask.kind {
            agent::PendingAskKind::Question(pq) => Some(pq),
            _ => None,
        });
        let area = div()
            .when(self.picker_open, |d| d.flex().flex_col().min_h_0())
            .when(!self.picker_open, gpui::Styled::flex_none)
            .w_full()
            .pt(px(4.))
            .pb(px(12.));
        area.child(
            div()
                .min_h_0()
                .w(px(column - 2. * style::GUTTER))
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(!self.reachable, |d| d.opacity(0.6))
                // Suppress the slash menu while the picker or share menu owns keyboard input.
                .when_some(
                    shown_list(
                        self.picker_open || controller.share_menu.is_some(),
                        controller.menu.as_ref(),
                    ),
                    |d, menu| d.child(self.list_panel(controller, menu, p, cx)),
                )
                .when(self.picker_open, |d| {
                    d.child(self.picker_panel(controller, column, p, window, cx))
                })
                .when(
                    controller.share_menu == Some(ShareMenuKind::Clipboard) && !self.picker_open,
                    |d| d.child(self.share_menu_panel(controller, p, cx)),
                )
                .when(
                    controller.share_menu == Some(ShareMenuKind::Visual) && !self.picker_open,
                    |d| d.child(self.visual_share_menu_panel(controller, false, p, cx)),
                )
                .when(
                    controller.share_menu == Some(ShareMenuKind::Use) && !self.picker_open,
                    |d| d.child(self.visual_share_menu_panel(controller, true, p, cx)),
                )
                .when_some(self.waits_strip(controller, p, cx), gpui::ParentElement::child)
                .child(
                    div()
                        .w_full()
                        .when(self.picker_open, gpui::Styled::flex_none)
                        .flex()
                        .flex_col()
                        .gap(px(if question.is_some() { 0. } else { 8. }))
                        .when(question.is_some(), |d| {
                            let alert =
                                state.error().is_some() || state.missing_model().is_some() || !state.connected();
                            let reserved = if alert { 210. } else { 152. };
                            d.max_h((window.viewport_size().height - px(reserved)).max(px(270.)))
                        })
                        .when_some(ask, |d, ask| d.child(self.pending_ask_panel(controller, ask, p, cx)))
                        .child(
                            div()
                                .w_full()
                                .flex_none()
                                .rounded_b(px(style::RADIUS_L))
                                .when(question.is_none(), |d| d.rounded_t(px(style::RADIUS_L)))
                                .bg(rgb(if state.instance_unusable().is_some() {
                                    style::mix(field_fill(p), p.canvas, 0.6)
                                } else {
                                    field_fill(p)
                                }))
                                .border_1()
                                .when(state.instance_unusable().is_some(), gpui::Styled::border_dashed)
                                .border_color(rgb(
                                    if focused
                                        && self.reachable
                                        && !state.waiting()
                                        && !self.picker_open
                                        && controller.share_menu.is_none()
                                    {
                                        if state.task_parent().is_some() && !controller.draft.is_empty() {
                                            evidence::link_ink(p)
                                        } else {
                                            style::mix(p.canvas, p.line, 0.52)
                                        }
                                    } else {
                                        style::mix(p.canvas, p.line, 0.2)
                                    },
                                ))
                                .when(question.is_some(), |d| {
                                    d.bg(rgb(style::block_fill(p))).border_color(transparent_black())
                                })
                                .flex()
                                .flex_col()
                                .when_some(self.active_shares_strip(controller, p, cx), |box_div, strip| {
                                    box_div.child(strip)
                                })
                                .when(question.is_none(), |b| {
                                    b.when_some(
                                        self.staged_quotes_strip(
                                            controller,
                                            column - 2. * style::GUTTER - 2.,
                                            p,
                                            window,
                                            cx,
                                        ),
                                        gpui::ParentElement::child,
                                    )
                                    .when_some(self.staged_attachments_strip(controller, p, cx), |box_div, strip| {
                                        box_div.child(strip)
                                    })
                                })
                                .when(ask.is_none() && controller.recheck, |b| {
                                    let Some(child) = state.thread() else {
                                        return b;
                                    };
                                    b.child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px(px(12.))
                                            .pt(px(5.))
                                            .mb(px(-6.))
                                            .child(
                                                div()
                                                    .text_size(px(style::SMALL))
                                                    .text_color(rgb(evidence::link_ink(p)))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .min_w_0()
                                                    .text_ellipsis()
                                                    .child(state.shown_model().map_or_else(
                                                        || "Recheck draft".into(),
                                                        |model| {
                                                            format!(
                                                                "Recheck draft · {}",
                                                                super::picker::short_model_name(
                                                                    &state.model_label(&model)
                                                                )
                                                            )
                                                        },
                                                    )),
                                            )
                                            .when(controller.unedited_recheck && !state.sending(), |row| {
                                                row.child(
                                                    self.evidence_action(
                                                        ThreadAction::ClearRecheck(child.into()),
                                                        "Clear".into(),
                                                        true,
                                                        p,
                                                        cx,
                                                    )
                                                    .aria_label("Clear the prepared recheck draft"),
                                                )
                                            }),
                                    )
                                })
                                .child(if let Some(q) = question {
                                    Self::answer_field(self.input.clone(), q, focused && self.reachable, p, cx)
                                } else {
                                    div()
                                        .w_full()
                                        .px(px(12.))
                                        .pt(px(10.))
                                        .pb(px(6.))
                                        .min_h(px(40.))
                                        .child(self.input.clone())
                                })
                                .when(
                                    state.task_parent().is_some()
                                        && ask.is_none()
                                        && (!controller.draft.trim().is_empty()
                                            || !controller.staged_quotes.is_empty()),
                                    |b| {
                                        b.child(
                                            div()
                                                .id("review-send-effect")
                                                .role(Role::Label)
                                                .aria_label("Messages sent to a Model can’t be recalled.")
                                                .px(px(12.))
                                                .pb(px(4.))
                                                .text_size(px(style::SMALL))
                                                .line_height(px(17.))
                                                .text_color(rgb(p.muted))
                                                .child("Messages sent to a Model can’t be recalled."),
                                        )
                                    },
                                )
                                .child(toolbar),
                        ),
                ),
        )
    }

    fn composer_action_buttons(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let show_attach =
            state.configured() && !state.no_harness() && state.connected() && state.instance_unusable().is_none();
        let shares = self.share_trigger_buttons(controller, p, cx);
        if !show_attach && shares.is_none() {
            return None;
        }
        let mut row = div().flex_none().flex().items_center().gap(px(2.));
        if show_attach {
            let enabled = !self.is_file_picker_open();
            let hover_bg = if p.is_dark() {
                style::mix(field_fill(p), p.text, 0.08)
            } else {
                p.surface
            };
            for (reference, id, tip, control) in [
                (false, "composer-attach-files", "Attach files", "attach-files"),
                (
                    true,
                    "composer-reference-files",
                    "Insert file paths only",
                    "reference-files",
                ),
            ] {
                if !reference && !state.thread_options_available() {
                    continue;
                }
                row = row.child(
                    div()
                        .id(id)
                        .relative()
                        .flex_none()
                        .size(px(24.))
                        .rounded(px(style::RADIUS_S))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(enabled, |b| {
                            b.cursor_pointer()
                                .hover(move |s| s.bg(rgb(hover_bg)))
                                .on_click(cx.listener(move |this, _, w, cx| this.open_file_picker(reference, w, cx)))
                        })
                        .when(!enabled, |b| b.opacity(0.45))
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
                        .when(reference, |b| b.text_color(rgb(p.muted)).text_size(px(15.)).child("@"))
                        .when(!reference, |b| b.child(icon("paperclip", p.muted, 15.)))
                        .child(tracked(&self.frame, control.into(), false)),
                );
            }
        }
        if let Some(shares) = shares {
            row = row.child(shares);
        }
        Some(row)
    }

    fn staged_attachments_strip(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let total = controller.staged_images.len() + controller.staged_documents.len();
        if total == 0 && controller.attachment_notice.is_none() {
            return None;
        }
        let hover_bg = style::hover_fill(p);
        let mut container = div()
            .w_full()
            .px(px(10.))
            .pt(px(8.))
            .pb(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.));

        if total > 0 {
            let mut row = div().w_full().flex().flex_wrap().items_center().gap(px(6.));
            let all_images = controller.staged_images.clone();
            for (idx, img) in controller.staged_images.iter().enumerate() {
                let img_id = img.id;
                let imgs_for_lb = all_images.clone();
                let label = img
                    .label
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("image.png")
                    .to_string();
                row = row.child(
                    div()
                        .id(SharedString::from(format!("staged-att-img-{img_id}")))
                        .h(px(26.))
                        .pl(px(8.))
                        .pr(px(4.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(p.surface))
                        .border_1()
                        .border_color(transparent_black())
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .cursor_pointer()
                        .hover(move |s| s.border_color(rgb(p.line)).bg(rgb(hover_bg)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.open_lightbox_staged_list(&imgs_for_lb, idx, w, cx);
                        }))
                        .child(div().flex_none().child(icon("image", p.muted, 13.)))
                        .child(
                            div()
                                .max_w(px(176.))
                                .text_ellipsis()
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.text))
                                .child(label),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("staged-att-img-rm-{img_id}")))
                                .size(px(18.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(rgb(p.canvas)))
                                .child(icon("close", p.muted, 11.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_intent(AgentIntent::RemoveStagedImage(img_id), w, cx);
                                })),
                        ),
                );
            }

            for doc in &controller.staged_documents {
                let doc_id = doc.id;
                let doc_path = doc.path.clone();
                let size_label = doc.size.map(crate::composer_attachments::format_byte_size);
                row = row.child(
                    div()
                        .id(SharedString::from(format!("staged-att-doc-{doc_id}")))
                        .h(px(26.))
                        .pl(px(8.))
                        .pr(px(4.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(p.surface))
                        .border_1()
                        .border_color(transparent_black())
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .cursor_pointer()
                        .hover(move |s| s.border_color(rgb(p.line)).bg(rgb(hover_bg)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.dispatch_intent(AgentIntent::OpenDocument(doc_path.clone()), w, cx);
                        }))
                        .child(div().flex_none().child(icon("file", p.muted, 13.)))
                        .child(
                            div()
                                .max_w(px(176.))
                                .text_ellipsis()
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.text))
                                .child(doc.name.clone()),
                        )
                        .when_some(size_label, |el, sz| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_size(px(style::META))
                                    .text_color(rgb(p.muted))
                                    .child(sz),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("staged-att-doc-rm-{doc_id}")))
                                .size(px(18.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(rgb(p.canvas)))
                                .child(icon("close", p.muted, 11.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_intent(AgentIntent::RemoveStagedDocument(doc_id), w, cx);
                                })),
                        ),
                );
            }

            if total > 1 {
                row = row.child(
                    div()
                        .id("composer-clear-attachments")
                        .h(px(24.))
                        .px(px(7.))
                        .rounded(px(style::RADIUS_S))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(style::META))
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.bg(rgb(hover_bg)).text_color(rgb(p.text)))
                        .child("Clear")
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::ClearAttachments, w, cx);
                        })),
                );
            }
            container = container.child(row);
        }

        if let Some(notice) = controller.attachment_notice.clone() {
            container = container.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().flex_none().child(icon("alert", p.warning(), 12.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .text_size(px(style::META))
                                    .text_color(rgb(p.muted))
                                    .child(notice),
                            ),
                    )
                    .child(
                        div()
                            .id("composer-dismiss-att-notice")
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(hover_bg)))
                            .child(icon("close", p.muted, 10.))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.dispatch_intent(AgentIntent::DismissAttachmentNotice, w, cx);
                            })),
                    ),
            );
        }

        Some(container)
    }

    pub(super) fn column_handle(
        &self,
        edge: columns::Divider,
        parent_width: f32,
        state: &agent::AgentState,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use columns::{Column, Grab, STEP};
        use crowbar_protocol::lever::TaskKind;
        let (id, label, value) = match edge.column {
            Column::Threads => ("resize-threads", "Thread list width", edge.width),
            Column::Review => (
                "resize-review",
                match state.task_parent().map(|parent| &parent.kind) {
                    Some(TaskKind::Review) => "Parent width beside review",
                    Some(TaskKind::Research) => "Parent width beside research",
                    _ => "Parent width beside task",
                },
                parent_width,
            ),
        };
        let grabbed = matches!(self.resize_grab, Some(Grab::Column { divider,.. }) if divider.column == edge.column);
        div()
            .id(id)
            .group(id)
            .role(Role::Splitter)
            .aria_label(label)
            .aria_orientation(Orientation::Vertical)
            .aria_numeric_value(f64::from(value))
            .aria_min_numeric_value(f64::from(edge.min))
            .aria_max_numeric_value(f64::from(edge.max))
            .aria_numeric_value_step(f64::from(STEP))
            .aria_description("Left and Right move the divider. Enter resets the width.")
            .tab_index(0)
            .absolute()
            .top_0()
            .left(px(edge.x - 5.))
            .h_full()
            .w(px(10.))
            .occlude()
            .cursor_col_resize()
            .flex()
            .justify_center()
            .focus_visible(move |s| {
                s.bg(rgb(p.focus))
                    .border_l_4()
                    .border_r_4()
                    .border_color(rgb(style::mix(p.canvas, p.focus, 0.10)))
            })
            .child(
                div()
                    .h_full()
                    .w(px(2.))
                    .when(grabbed, |line| line.bg(rgb(p.focus)))
                    .group_hover(id, move |line| line.bg(rgb(p.focus))),
            )
            .child(tracked(&self.frame, id.into(), false))
            .when(!grabbed, |handle| {
                handle.tooltip(move |_, cx| {
                    cx.new(|_| style::Tip::new(format!("{label} · Drag to resize · Double-click to reset"), p))
                        .into()
                })
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    if event.click_count >= 2 {
                        this.resize_grab = None;
                        this.keep_column(edge.column, None, cx);
                    } else {
                        this.resize_grab = Some(Grab::Column {
                            start: event.position.x,
                            divider: edge,
                            width: edge.width,
                        });
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                cx.stop_propagation();
                this.keep_column(edge.column, None, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let mods = &event.keystroke.modifiers;
                if mods.control || mods.platform || mods.alt {
                    return;
                }
                let step = if mods.shift { 1. } else { STEP };
                let right = match event.keystroke.key.as_str() {
                    "left" => -step,
                    "right" => step,
                    "home" => -edge.max,
                    "end" => edge.max,
                    _ => return,
                };
                cx.stop_propagation();
                let width = edge.moved(right);
                if (width - edge.width).abs() >= 0.5 {
                    this.keep_column(edge.column, Some(width), cx);
                }
            }))
    }

    pub(super) fn resize_handle(&self, recessed: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let grabbed = matches!(self.resize_grab, Some(columns::Grab::Drawer { .. }));
        div()
            .id("agent-resize")
            .group("agent-resize")
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(px(8.))
            .cursor_col_resize()
            .flex()
            .items_center()
            .when(!recessed || grabbed, |handle| {
                handle.child(
                    div()
                        .w(px(3.))
                        .h(px(40.))
                        .rounded_full()
                        .bg(rgb(if grabbed {
                            p.accent
                        } else {
                            style::mix(p.canvas, p.line, 0.62)
                        }))
                        .group_hover("agent-resize", move |s| s.bg(rgb(p.accent))),
                )
            })
            .child(tracked(&self.frame, "resize".into(), false))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        this.resize_grab = None;
                        this.set_width(drawer_place::agent_surface_width(this.display_width), w, cx);
                        this.keep_width(cx);
                    } else {
                        this.resize_grab = Some(columns::Grab::Drawer {
                            start: event.position.x,
                            width: w.viewport_size().width.into(),
                        });
                    }
                    cx.notify();
                }),
            )
    }
}
