// SPDX-License-Identifier: MIT
//! The Agent's workspaces in the bar: a chip for each thread that has a
//! window, the menu of its windows, and what each of the menu's entries asks
//! of the compositor.
//!
//! A window a thread's program opens is that thread's. It opens in the
//! thread's Agent's workspace, which the compositor shows in place of the
//! person's workspace when the person goes there. The person can bring one
//! of the thread's windows to their own workspace, where it stays the
//! thread's, and send it back.

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    agent::types::ThreadSummary,
    compositor::{AGENT_WORKSPACE, ActiveWindowUse, Adapter, Snapshot},
    ui::{ActivePopover, BAR_HEIGHT, Close, Model, clear_active_popover_if, close_active_popover, layer},
};

/// One thread's chip in the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AgentChip {
    pub(crate) thread: String,
    /// The thread's title, or its ID where the shell has no title for it.
    pub(crate) title: String,
    /// The person is looking at this thread's Agent's workspace.
    pub(crate) visiting: bool,
    /// The Agent's pointer is at work in one of this thread's windows.
    pub(crate) using: bool,
}

/// A chip for each thread that has a window anywhere, and for the thread
/// whose Agent's workspace the person is looking at even if it has none, in
/// the order of the threads' IDs so a chip stays where it is.
pub(crate) fn agent_chips(
    snapshot: &Snapshot,
    threads: &[ThreadSummary],
    active_uses: &[ActiveWindowUse],
) -> Vec<AgentChip> {
    let mut ids: Vec<&str> = snapshot
        .clients
        .iter()
        .filter_map(|client| client.thread.as_deref())
        .chain(snapshot.visiting.as_deref())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .map(|thread| AgentChip {
            thread: thread.to_string(),
            title: threads
                .iter()
                .find(|summary| summary.thread == thread)
                .map(|summary| summary.title.trim())
                .filter(|title| !title.is_empty())
                .unwrap_or(thread)
                .to_string(),
            visiting: snapshot.visiting.as_deref() == Some(thread),
            using: active_uses.iter().any(|used| used.thread == thread),
        })
        .collect()
}

/// Whether the numbered chip for `id` shows as the workspace in view: it is
/// the person's workspace and they are not looking at an Agent's workspace.
pub(crate) fn numbered_chip_selected(snapshot: &Snapshot, id: i32) -> bool {
    snapshot.workspace == id && snapshot.visiting.is_none()
}

/// Whether a thread has a window anywhere, so the person can go to its
/// Agent's workspace.
pub(crate) fn thread_has_windows(snapshot: &Snapshot, thread: &str) -> bool {
    snapshot
        .clients
        .iter()
        .any(|client| client.thread.as_deref() == Some(thread))
}

/// What an entry of a chip's menu does with its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowAction {
    /// Brings a window from the Agent's workspace to the person's.
    BringHere,
    /// Sends a window on one of the person's workspaces back to the thread's
    /// Agent's workspace.
    SendBack,
}

impl WindowAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            WindowAction::BringHere => "Bring here",
            WindowAction::SendBack => "Send back",
        }
    }
}

/// One of a thread's windows, as its chip's menu lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MenuEntry {
    pub(crate) window: String,
    pub(crate) label: String,
    /// The person's workspace it is on, or none while it is in the Agent's
    /// workspace.
    pub(crate) on: Option<i32>,
    pub(crate) action: WindowAction,
}

/// A thread's windows, wherever they are.
pub(crate) fn menu_entries(snapshot: &Snapshot, thread: &str) -> Vec<MenuEntry> {
    snapshot
        .clients
        .iter()
        .filter(|client| client.thread.as_deref() == Some(thread))
        .map(|client| {
            let title = client.title.trim();
            let label = match (client.class.trim(), title) {
                (app, "") => app.to_string(),
                ("", title) => title.to_string(),
                (app, title) => format!("{app} — {title}"),
            };
            let on = (client.workspace.id != AGENT_WORKSPACE).then_some(client.workspace.id);
            MenuEntry {
                window: client.address.clone(),
                label,
                on,
                action: if on.is_some() {
                    WindowAction::SendBack
                } else {
                    WindowAction::BringHere
                },
            }
        })
        .collect()
}

/// A request to the compositor for an Agent's workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Show { thread: String },
    Move { window: String, workspace: i32 },
    Return { window: String },
    FocusWorkspace(i32),
}

impl Request {
    pub(crate) fn send(&self, adapter: &dyn Adapter) -> anyhow::Result<()> {
        match self {
            Request::Show { thread } => adapter.show_agent_workspace(thread),
            Request::Move { window, workspace } => adapter.move_window(window, *workspace),
            Request::Return { window } => adapter.return_window(window),
            Request::FocusWorkspace(id) => adapter.focus_workspace(*id),
        }
    }
}

/// What a menu entry asks, in order. Bringing a window here moves it to the
/// person's workspace, and, while the person is looking at an Agent's
/// workspace, shows their own workspace so they see it arrive.
pub(crate) fn requests_for(entry: &MenuEntry, snapshot: &Snapshot) -> Vec<Request> {
    match entry.action {
        WindowAction::BringHere => {
            let mut requests = vec![Request::Move {
                window: entry.window.clone(),
                workspace: snapshot.workspace,
            }];
            if snapshot.visiting.is_some() {
                requests.push(Request::FocusWorkspace(snapshot.workspace));
            }
            requests
        }
        WindowAction::SendBack => vec![Request::Return {
            window: entry.window.clone(),
        }],
    }
}

/// The thread's title, shown while the pointer rests on its chip.
pub(crate) struct ChipTip {
    pub(crate) label: SharedString,
    pub(crate) palette: crate::appearance::Palette,
}

impl Render for ChipTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div().pt(px(6.)).child(
            div()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(5.))
                .bg(rgb(p.elevated()))
                .border_1()
                .border_color(rgb(p.line))
                .font_family("Manrope")
                .text_size(px(11.5))
                .text_color(rgb(p.text))
                .child(self.label.clone()),
        )
    }
}

/// The menu of one thread's windows, opened from its chip.
pub(crate) struct WindowMenu {
    model: Entity<Model>,
    focus: FocusHandle,
    thread: String,
    /// Where the chip's left edge is, from the bar's left.
    left: f32,
}

impl WindowMenu {
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, |p| matches!(p, ActivePopover::WindowMenu(_)), cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl Render for WindowMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let snapshot = m.snapshot.clone();
        let entries = menu_entries(&snapshot, &self.thread);
        let title = agent_chips(&snapshot, &m.agent.state().threads, &m.agent.state().active_uses)
            .into_iter()
            .find(|chip| chip.thread == self.thread)
            .map_or_else(|| self.thread.clone(), |chip| chip.title);
        let compositor = m.compositor.clone();
        let mut panel = div()
            .id("agent-window-menu")
            .w(px(320.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_color(rgb(p.text))
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(6.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .text_ellipsis()
                    .child(title),
            );
        if entries.is_empty() {
            panel = panel.child(div().px(px(6.)).py(px(4.)).text_color(rgb(p.muted)).child("No windows"));
        }
        for (index, entry) in entries.into_iter().enumerate() {
            let requests = requests_for(&entry, &snapshot);
            let compositor = compositor.clone();
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(3.))
                    .child(div().flex_1().min_w_0().text_ellipsis().child(entry.label.clone()))
                    .when_some(entry.on, |d, on| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(rgb(p.muted))
                                .child(format!("on {on}")),
                        )
                    })
                    .child(
                        div()
                            .id(("agent-window-action", index))
                            .flex_none()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .bg(rgb(p.surface))
                            .border_1()
                            .border_color(rgb(p.line))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .text_size(px(11.))
                            .child(entry.action.label())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                log::info!("SHELL agent window {:?} window={}", entry.action, entry.window);
                                compositor.agent_workspace_requests(requests.clone());
                                this.close(w, cx);
                            })),
                    ),
            );
        }
        div()
            .id("agent-window-menu-backdrop")
            .key_context("AgentWindowMenu")
            .track_focus(&self.focus)
            .size_full()
            .pt(px(BAR_HEIGHT + 4.))
            .pl(px((self.left - 8.).max(8.)))
            .flex()
            .items_start()
            .font_family("Manrope")
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}

/// Opens the menu of `thread`'s windows under its chip, at `left` from the
/// bar's left, or closes the one that is open.
pub(crate) fn toggle_menu(model: Entity<Model>, thread: String, left: f32, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if matches!(open, Some(ActivePopover::WindowMenu(_))) {
        return;
    }
    let model2 = model.clone();
    let result = cx.open_window(
        layer(
            "agent-window-menu",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|_| WindowMenu {
                model: model2,
                focus,
                thread,
                left,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::WindowMenu(w)));
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the Agent's window menu: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AGENT_WORKSPACE, ActiveWindowUse, AgentChip, MenuEntry, Request, Snapshot, ThreadSummary, WindowAction,
        agent_chips, menu_entries, numbered_chip_selected, requests_for, thread_has_windows,
    };
    use crate::compositor::{Client, Workspace};

    fn window(id: &str, title: &str, workspace: i32, thread: Option<&str>) -> Client {
        Client {
            address: id.into(),
            class: "foot".into(),
            title: title.into(),
            workspace: Workspace { id: workspace },
            thread: thread.map(str::to_string),
            ..Default::default()
        }
    }

    fn summary(thread: &str, title: &str) -> ThreadSummary {
        ThreadSummary {
            archived: false,
            thread: thread.into(),
            title: title.into(),
            cwd: String::new(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            mode: None,
            waiting: false,
            subagents: 0,
            started: 1,
            updated: 1,
            turns: 0,
            state: "done".into(),
            working: false,
            unread: false,
            titling: false,
        }
    }

    fn snapshot(workspace: i32, visiting: Option<&str>, clients: Vec<Client>) -> Snapshot {
        Snapshot {
            workspace,
            clients,
            connected: true,
            visiting: visiting.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn a_chip_for_each_thread_with_a_window_in_the_order_of_their_ids() {
        let snap = snapshot(
            2,
            None,
            vec![
                window("0x3", "b", AGENT_WORKSPACE, Some("t-b")),
                window("0x1", "notes", 2, None),
                window("0x2", "a", AGENT_WORKSPACE, Some("t-a")),
                window("0x4", "b moved", 1, Some("t-b")),
            ],
        );
        let chips = agent_chips(&snap, &[summary("t-a", "Fix the build")], &[]);
        assert_eq!(
            chips,
            vec![
                AgentChip {
                    thread: "t-a".into(),
                    title: "Fix the build".into(),
                    visiting: false,
                    using: false,
                },
                AgentChip {
                    thread: "t-b".into(),
                    title: "t-b".into(),
                    visiting: false,
                    using: false,
                },
            ]
        );
        assert!(agent_chips(&snapshot(1, None, vec![window("0x1", "notes", 1, None)]), &[], &[]).is_empty());
    }

    #[test]
    fn the_visited_threads_chip_is_selected_and_the_numbered_one_is_not() {
        let snap = snapshot(2, Some("t-a"), vec![]);
        let chips = agent_chips(&snap, &[summary("t-a", "  ")], &[]);
        assert_eq!(chips.len(), 1, "the visited thread has a chip with no window");
        assert!(chips[0].visiting);
        assert_eq!(chips[0].title, "t-a", "a blank title falls back to the ID");
        assert!(!numbered_chip_selected(&snap, 2));
        assert!(numbered_chip_selected(&snapshot(2, None, vec![]), 2));
        assert!(!numbered_chip_selected(&snapshot(2, None, vec![]), 3));
    }

    #[test]
    fn a_chip_shows_the_agents_pointer_at_work_in_its_threads_window() {
        let snap = snapshot(
            1,
            None,
            vec![
                window("0x2", "a", AGENT_WORKSPACE, Some("t-a")),
                window("0x3", "b", AGENT_WORKSPACE, Some("t-b")),
            ],
        );
        let uses = [ActiveWindowUse {
            thread: "t-b".into(),
            window: "0x3".into(),
        }];
        let chips = agent_chips(&snap, &[], &uses);
        assert!(!chips[0].using);
        assert!(chips[1].using);
    }

    #[test]
    fn the_menu_lists_a_threads_windows_wherever_they_are() {
        let snap = snapshot(
            2,
            None,
            vec![
                window("0x2", "Bank sign-in", AGENT_WORKSPACE, Some("t-a")),
                window("0x3", "", 2, Some("t-a")),
                window("0x4", "other", AGENT_WORKSPACE, Some("t-b")),
                window("0x5", "notes", 2, None),
            ],
        );
        assert_eq!(
            menu_entries(&snap, "t-a"),
            vec![
                MenuEntry {
                    window: "0x2".into(),
                    label: "foot — Bank sign-in".into(),
                    on: None,
                    action: WindowAction::BringHere,
                },
                MenuEntry {
                    window: "0x3".into(),
                    label: "foot".into(),
                    on: Some(2),
                    action: WindowAction::SendBack,
                },
            ]
        );
    }

    #[test]
    fn bring_here_moves_the_window_to_the_persons_workspace_and_ends_a_visit() {
        let entry = MenuEntry {
            window: "0x2".into(),
            label: "foot".into(),
            on: None,
            action: WindowAction::BringHere,
        };
        assert_eq!(
            requests_for(&entry, &snapshot(3, None, vec![])),
            vec![Request::Move {
                window: "0x2".into(),
                workspace: 3
            }]
        );
        assert_eq!(
            requests_for(&entry, &snapshot(3, Some("t-a"), vec![])),
            vec![
                Request::Move {
                    window: "0x2".into(),
                    workspace: 3
                },
                Request::FocusWorkspace(3),
            ]
        );
    }

    #[test]
    fn send_back_returns_the_window_to_its_threads_agents_workspace() {
        let entry = MenuEntry {
            window: "0x3".into(),
            label: "foot".into(),
            on: Some(2),
            action: WindowAction::SendBack,
        };
        assert_eq!(
            requests_for(&entry, &snapshot(2, None, vec![])),
            vec![Request::Return { window: "0x3".into() }]
        );
    }

    #[test]
    fn a_thread_has_windows_only_while_one_is_its() {
        let snap = snapshot(
            1,
            None,
            vec![window("0x2", "a", 1, Some("t-a")), window("0x3", "n", 1, None)],
        );
        assert!(thread_has_windows(&snap, "t-a"));
        assert!(!thread_has_windows(&snap, "t-b"));
    }

    #[test]
    fn each_request_reaches_the_compositor_as_its_own_op() {
        use crate::compositor::test_support::scripted;
        let (compositor, peer) = scripted(vec![
            (
                r#"{"op":"show_agent_workspace","thread":"t-a"}"#,
                &[r#"{"reply":"ok"}"#],
            ),
            (
                r#"{"id":"0x2","op":"move_window","workspace":3}"#,
                &[r#"{"reply":"ok"}"#],
            ),
            (r#"{"id":3,"op":"focus_workspace"}"#, &[r#"{"reply":"ok"}"#]),
            (r#"{"id":"0x2","op":"return_window"}"#, &[r#"{"reply":"ok"}"#]),
        ]);
        for request in [
            Request::Show { thread: "t-a".into() },
            Request::Move {
                window: "0x2".into(),
                workspace: 3,
            },
            Request::FocusWorkspace(3),
            Request::Return { window: "0x2".into() },
        ] {
            request.send(&compositor).unwrap();
        }
        peer.join().unwrap();
    }
}
