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
            .border_color(rgb(if focused { p.focus } else { style::hairline(p) }))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(div().flex_none().child(icon("search", p.muted, 14.)))
            .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
            .child(tracked(&self.frame, "filter".into(), false))
    }

    /// The control that starts a thread: in the header, and at the head of
    /// the list where it is beside a thread.
    fn new_thread_button(&self, enabled: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        style::icon_button("new-agent-thread", "new-thread", "New thread (Ctrl+N)", enabled, p)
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
            Some("Not reachable")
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
            .when(name == "Threads" && waiting > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::mix(p.canvas, p.warning(), 0.16)))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.warning()))
                        .child(format!("{waiting} waiting")),
                )
            })
            .when_some(trouble, |d, trouble| {
                d.child(
                    div()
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

    /// The bar over the drawer's main part: where the person is, and the
    /// controls of the surface itself.
    pub(super) fn header(
        &self,
        controller: &AgentRenderSnapshot,
        meta: HeaderContext,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let HeaderContext {
            layout,
            view,
            mark,
            palette: p,
        } = meta;
        let state = &controller.state;
        let free = state.connected() && !state.loading() && !state.sending();
        let split = layout == Layout::Split;
        let titled = matches!(view, View::Thread | View::Form);
        // Beside the list, the title starts at the thread column's edge.
        let main_width = f32::from(window.viewport_size().width) - style::SIDEBAR_WIDTH;
        let title_inset = ((main_width - style::COLUMN_MAX) / 2.).max(0.) + style::GUTTER;
        let mut bar = div()
            .flex_none()
            .h(px(AGENT_HEADER_HEIGHT))
            .pl(px(if split {
                title_inset
            } else if titled {
                8.
            } else {
                style::GUTTER
            }))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(rgb(style::hairline(p)));
        if titled {
            if !split {
                let fill = style::hover_fill(p);
                bar = bar.child(
                    div()
                        .id("agent-thread-list")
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
                        .child(if view == View::Form { "Back" } else { "Threads" })
                        .child(tracked(
                            &self.frame,
                            if view == View::Form {
                                "back".into()
                            } else {
                                "threads".into()
                            },
                            false,
                        ))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let back = if view != View::Form {
                                ThreadAction::List
                            } else if this.model.read(cx).agent.confirm_delete() {
                                ThreadAction::CancelDelete
                            } else {
                                ThreadAction::CancelMakeProject
                            };
                            this.action(back, w, cx);
                        })),
                );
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_ellipsis()
                            .child(title),
                    )
                    .when_some(folder, |d, folder| {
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
        if bar_offers_new_thread(view, layout) {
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
                    .child(tracked(&self.frame, "agent-workspace".into(), false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        log::info!("SHELL agent workspace show thread={thread}");
                        this.model.read(cx).compositor.show_agent_workspace(thread.clone());
                    })),
            );
        }
        if view == View::Thread && state.thread().is_some() {
            bar = bar.child(self.root_allowance_control(state, p, cx));
        }
        if view == View::Thread && state.thread().is_some() {
            let can_project = state.connected() && !state.mode_locked();
            bar = bar.child(
                style::icon_button(
                    "agent-make-project",
                    "folder-plus",
                    "Make this a project",
                    can_project,
                    p,
                )
                .child(tracked(&self.frame, "make-project".into(), false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if can_project {
                        this.action(ThreadAction::AskMakeProject, w, cx);
                    }
                })),
            );
        }
        let popped = self.popped;
        // Separate machine-wide YOLO/surface controls from thread-scoped controls.
        bar = bar
            .child(
                div()
                    .flex_none()
                    .mx(px(4.))
                    .w(px(1.))
                    .h(px(16.))
                    .bg(rgb(style::hairline(p))),
            )
            .child(self.yolo_switch(state, p, cx));
        bar.child(
            style::icon_button(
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
            .child(tracked(
                &self.frame,
                if popped { "dock".into() } else { "pop-out".into() },
                false,
            ))
            .on_click(cx.listener(move |this, _, w, cx| this.move_to(!popped, w, cx))),
        )
        .child(
            style::icon_button("close-agent-surface", "close", "Put away (Super+Space)", true, p)
                .child(tracked(&self.frame, "close".into(), false))
                .on_click(cx.listener(|this, _, w, cx| this.put_away(w, cx))),
        )
    }

    /// YOLO mode's switch, in the header of every view (ADR 0054). Off, a
    /// press asks Fulcrum for its ask; on, a press turns it off at once.
    pub(super) fn yolo_switch(&self, state: &agent::AgentState, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = state.yolo_mode();
        let amber = yolo_amber(p);
        let fill = style::hover_fill(p);
        let (track, thumb) = if on {
            (amber, p.canvas)
        } else {
            (style::mix(p.canvas, p.muted, 0.35), p.canvas)
        };
        div()
            .id("agent-yolo-switch")
            .relative()
            .flex_none()
            .h(px(style::CONTROL))
            .px(px(6.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(fill)))
            .child(
                div()
                    .text_size(px(style::META))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if on { amber } else { p.muted }))
                    .child("YOLO"),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(28.))
                    .h(px(16.))
                    .px(px(2.))
                    .rounded_full()
                    .bg(rgb(track))
                    .flex()
                    .items_center()
                    .when(on, gpui::Styled::justify_end)
                    .child(div().size(px(12.)).rounded_full().bg(rgb(thumb))),
            )
            .child(tracked(&self.frame, "yolo".into(), false))
            .tooltip(move |_, cx| {
                cx.new(|_| style::Tip {
                    label: if on {
                        "YOLO mode is on. Click to turn it off.".into()
                    } else {
                        "YOLO mode: nothing asks. Turning it on asks for your yes.".into()
                    },
                    palette: p,
                })
                .into()
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                this.dispatch_intent(AgentIntent::SwitchYoloMode(!on), w, cx);
            }))
    }

    /// While YOLO mode is on: an amber strip under the header, in every view,
    /// that says so and turns it off.
    pub(super) fn yolo_strip(&self, state: &agent::AgentState, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !state.yolo_mode() {
            return None;
        }
        let amber = yolo_amber(p);
        let ground = style::mix(p.canvas, amber, 0.14);
        let hover = style::mix(p.canvas, amber, 0.28);
        Some(
            div()
                .flex_none()
                .px(px(style::GUTTER))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .bg(rgb(ground))
                .border_b_1()
                .border_color(rgb(amber))
                .child(icon("alert", amber, 14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.text))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("YOLO mode is on: nothing asks, on the whole machine."),
                        ),
                )
                .child(
                    div()
                        .id("agent-yolo-off")
                        .relative()
                        .flex_none()
                        .h(px(24.))
                        .px(px(10.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(rgb(amber))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(hover)))
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .child("Turn off")
                        .child(tracked(&self.frame, "yolo-off".into(), false))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::SwitchYoloMode(false), w, cx);
                        })),
                ),
        )
    }

    /// The thread's root allowance, in its header (ADR 0054). Off, a shield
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
            .w(px(style::SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(fill))
            .border_r_1()
            .border_color(rgb(style::hairline(p)))
            .child(
                div()
                    .flex_none()
                    .h(px(AGENT_HEADER_HEIGHT))
                    .pl(px(style::GUTTER))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .border_b_1()
                    .border_color(rgb(style::hairline(p)))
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
            .border_t_1()
            .border_color(rgb(style::hairline(p)))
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
        let rule = style::hairline(p);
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
            .gap(px(4.))
            .border_b_1()
            .border_color(rgb(rule));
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
                                .border_t_1()
                                .border_color(rgb(rule))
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
                                        .border_1()
                                        .border_color(rgb(p.accent))
                                        .flex()
                                        .items_center()
                                        .text_size(px(style::UI))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.on_accent))
                                        .focus(move |s| s.border_color(rgb(p.text)))
                                        .when(can_use, |b| b.cursor_pointer().hover(|s| s.opacity(0.9)))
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
                .border_t_1()
                .border_color(rgb(rule))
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
    /// what each waits on, how it stands, and End (ADR 0052, ADR 0058).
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
        let heading = match waits.len() {
            n if n > 3 => format!("Waiting for · {n}"),
            _ => "Waiting for".to_string(),
        };
        let rows = waits.into_iter().map(|wait| {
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
                .py(px(6.))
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
                                .text_color(rgb(p.text))
                                .text_ellipsis()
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
        });
        Some(
            div()
                .w_full()
                .rounded(px(style::RADIUS_L))
                .bg(rgb(field_fill(p)))
                .border_1()
                .border_color(rgb(p.line))
                .py(px(4.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(12.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.muted))
                        .child(heading),
                )
                .child(
                    div()
                        .id("agent-waits-rows")
                        .w_full()
                        .max_h(px(WAITS_STRIP_MAX))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                ),
        )
    }

    /// The message box, with the list above it and what the thread runs on
    /// under what is typed.
    pub(super) fn composer_area(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        focused: bool,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let show_stop = state.can_stop();
        // Enter takes a row of an open list, so the send control is quiet then.
        let can_send = state.can_send()
            && (!controller.draft.trim().is_empty() || !controller.staged_quotes.is_empty())
            && controller.menu.is_none();
        let stop_control = show_stop.then(|| {
            div()
                .id("stop-agent-turn")
                .relative()
                .flex_none()
                .size(px(style::CONTROL))
                .rounded_full()
                .bg(rgb(p.elevated()))
                .border_1()
                .border_color(rgb(p.line))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.border_color(rgb(p.text)))
                .child(div().size(px(10.)).rounded(px(2.)).bg(rgb(p.text)))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Stop", p)).into())
                .child(tracked(&self.frame, "stop".into(), false))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.dispatch_intent(AgentIntent::StopTurn, w, cx);
                    w.focus(&this.input.focus_handle(cx), cx);
                }))
        });
        let send = if let Some(ref pq) = controller.pending_question {
            let compact = column < 520.;
            let primary_label = if pq.sending {
                "Submitting…"
            } else if !pq.is_last_question {
                if compact { "Next" } else { "Next question" }
            } else if compact {
                "Submit"
            } else if pq.question_count > 1 {
                "Submit answers"
            } else {
                "Submit answer"
            };
            let ready = self.reachable
                && !pq.sending
                && if pq.is_last_question {
                    pq.is_complete
                } else {
                    pq.can_advance
                };
            let req_prev = pq.request_id.clone();
            let req_next = pq.request_id.clone();
            let mut actions = div().flex_none().flex().items_center().gap(px(6.));
            if pq.question_index > 0 {
                actions = actions.child(
                    div()
                        .id("pending-question-previous")
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(rgb(p.line))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .when(!pq.sending && self.reachable, gpui::Styled::cursor_pointer)
                        .when(pq.sending || !self.reachable, |b| b.opacity(0.45))
                        .child("Previous")
                        .when(!pq.sending && self.reachable, |b| {
                            b.on_click(cx.listener(move |this, _, w, cx| {
                                this.question_advance_task = None;
                                this.dispatch_intent(
                                    AgentIntent::QuestionPrevious {
                                        request: req_prev.clone(),
                                    },
                                    w,
                                    cx,
                                );
                                w.focus(&this.input.focus_handle(cx), cx);
                            }))
                        }),
                );
            }
            actions = actions.child(
                div()
                    .id("pending-question-advance")
                    .h(px(28.))
                    .px(px(12.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(ready, |b| {
                        b.cursor_pointer().bg(rgb(p.accent)).text_color(rgb(p.on_accent))
                    })
                    .when(!ready, |b| {
                        b.opacity(0.45)
                            .bg(rgb(style::mix(field_fill(p), p.line, 0.5)))
                            .text_color(rgb(p.muted))
                    })
                    .child(primary_label)
                    .when(ready, |b| {
                        b.on_click(cx.listener(move |this, _, w, cx| {
                            this.question_advance_task = None;
                            this.dispatch_intent(
                                AgentIntent::QuestionAdvance {
                                    request: req_next.clone(),
                                },
                                w,
                                cx,
                            );
                            w.focus(&this.input.focus_handle(cx), cx);
                        }))
                    }),
            );
            if let Some(stop_btn) = stop_control {
                actions = actions.child(stop_btn);
            }
            actions.into_any_element()
        } else if !can_send && let Some(stop_btn) = stop_control {
            stop_btn.into_any_element()
        } else {
            let quote_count = controller.staged_quotes.len();
            let sends_quotes = matches!(agent::slash::typed(controller.draft.trim()), agent::slash::Typed::Words);
            let show_quote_pill = can_send && quote_count > 0 && sends_quotes;
            let send_btn = div()
                .id("send-agent-message")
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
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .when(show_quote_pill, |btn| {
                            btn.text_size(px(style::SMALL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.on_accent))
                                .child(format!("Send {quote_count}"))
                        })
                        .child(icon("arrow-up", p.on_accent, if show_quote_pill { 14. } else { 16. }))
                })
                .when(!can_send, |btn| {
                    btn.bg(rgb(style::mix(field_fill(p), p.line, 0.5)))
                        .child(div().opacity(0.45).child(icon("arrow-up", p.muted, 16.)))
                })
                .child(tracked(&self.frame, "send".into(), false))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.dispatch_intent(AgentIntent::Enter, w, cx);
                    w.focus(&this.input.focus_handle(cx), cx);
                }));
            if let Some(stop_btn) = stop_control {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(send_btn)
                    .child(stop_btn)
                    .into_any_element()
            } else {
                send_btn.into_any_element()
            }
        };
        div().flex_none().w_full().pt(px(4.)).pb(px(12.)).child(
            div()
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
                .when_some(
                    controller
                        .pending_ask
                        .as_ref()
                        .filter(|_| docked_ask_visible(self.picker_open, controller.share_menu.is_some())),
                    |d, ask| d.child(self.pending_ask_panel(controller, ask, p, cx)),
                )
                .child(
                    div()
                        .w_full()
                        .rounded(px(style::RADIUS_L))
                        .bg(rgb(field_fill(p)))
                        .border_1()
                        .border_color(rgb(
                            if focused
                                && self.reachable
                                && !state.waiting()
                                && !self.picker_open
                                && controller.share_menu.is_none()
                            {
                                style::mix(p.line, p.text, if p.is_dark() { 0.24 } else { 0.22 })
                            } else {
                                p.line
                            },
                        ))
                        .flex()
                        .flex_col()
                        .when_some(self.active_shares_strip(controller, p, cx), |box_div, strip| {
                            box_div.child(strip)
                        })
                        .when_some(self.staged_quotes_strip(controller, p, cx), |box_div, strip| {
                            box_div.child(strip)
                        })
                        .child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .pt(px(10.))
                                .pb(px(6.))
                                .min_h(px(40.))
                                .child(self.input.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .pl(px(12.))
                                .pr(px(8.))
                                .pb(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(self.settings(state, column < 520., p, cx))
                                .when_some(self.share_trigger_buttons(controller, p, cx), |row, btns| {
                                    row.child(btns).child(
                                        div()
                                            .flex_none()
                                            .w(px(1.))
                                            .h(px(14.))
                                            .mx(px(2.))
                                            .bg(rgb(style::hairline(p))),
                                    )
                                })
                                .child(send),
                        ),
                ),
        )
    }

    /// Moves the highlighted row in the open Share popover up or down, and
    /// scrolls the visual target list so the highlighted row stays in view.
    pub(super) fn resize_handle(&self, recessed: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let grabbed = self.resize_grab.is_some();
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
                        .bg(rgb(if grabbed { p.accent } else { p.line }))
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
                        this.resize_grab = Some((event.position.x, w.viewport_size().width.into()));
                    }
                    cx.notify();
                }),
            )
    }
}
