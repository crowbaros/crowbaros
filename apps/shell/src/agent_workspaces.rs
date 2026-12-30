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
    compositor::{AGENT_WORKSPACE, ActiveWindowUse, Request, Snapshot},
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    ui::{Close, bar_strip, layer},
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

/// Whether a thread window's menu entry offers Minimize or Restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum VisibilityAction {
    Minimize,
    Restore,
}

impl VisibilityAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            VisibilityAction::Minimize => "Minimize",
            VisibilityAction::Restore => "Restore",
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
    pub(crate) minimized: bool,
    pub(crate) action: WindowAction,
}

impl MenuEntry {
    fn commands(&self) -> [WindowCommand; 3] {
        [
            WindowCommand::Visibility(self.visibility_action()),
            WindowCommand::Move(self.action),
            WindowCommand::Close,
        ]
    }

    pub(crate) fn visibility_action(&self) -> VisibilityAction {
        if self.minimized {
            VisibilityAction::Restore
        } else {
            VisibilityAction::Minimize
        }
    }
}

/// Secondary line for a thread window row naming its workspace and/or
/// minimized state when applicable.
pub(crate) fn entry_subtitle(entry: &MenuEntry) -> Option<String> {
    match (entry.on, entry.minimized) {
        (Some(on), true) => Some(format!("Workspace {on} · Minimized")),
        (Some(on), false) => Some(format!("Workspace {on}")),
        (None, true) => Some("Minimized".into()),
        (None, false) => None,
    }
}

/// A thread's windows, wherever they are.
pub(crate) fn menu_entries(snapshot: &Snapshot, thread: &str) -> Vec<MenuEntry> {
    window_entries(snapshot, thread, str::to_owned)
}

pub(crate) fn window_entries(snapshot: &Snapshot, thread: &str, name: impl Fn(&str) -> String) -> Vec<MenuEntry> {
    snapshot
        .clients
        .iter()
        .filter(|client| client.thread.as_deref() == Some(thread))
        .map(|client| {
            let title = client.title.trim();
            let app = name(crate::catalog::unlisted_name(&client.class));
            let label = match (app.as_str(), title) {
                (_, "") => app,
                ("", title) => title.to_string(),
                (app, title) => format!("{app} — {title}"),
            };
            let on = (client.workspace.id != AGENT_WORKSPACE).then_some(client.workspace.id);
            MenuEntry {
                window: client.address.clone(),
                label,
                on,
                minimized: client.minimized,
                action: if on.is_some() {
                    WindowAction::SendBack
                } else {
                    WindowAction::BringHere
                },
            }
        })
        .collect()
}

/// What a row's Minimize or Restore control asks of the compositor.
pub(crate) fn visibility_requests_for(entry: &MenuEntry) -> Vec<Request> {
    match entry.visibility_action() {
        VisibilityAction::Minimize => vec![Request::Minimize {
            window: entry.window.clone(),
        }],
        VisibilityAction::Restore => vec![Request::Focus {
            window: entry.window.clone(),
        }],
    }
}

/// What a menu entry asks, in order. Bringing a window here moves it to the
/// person's workspace, and, while the person is looking at an Agent's
/// workspace, shows their own workspace so they see it arrive.
pub(crate) fn requests_for(entry: &MenuEntry, snapshot: &Snapshot) -> Vec<Request> {
    match entry.action {
        WindowAction::BringHere => bring_here(entry.window.clone(), snapshot),
        WindowAction::SendBack => vec![Request::Return {
            window: entry.window.clone(),
        }],
    }
}

pub(crate) fn bring_here(window: String, snapshot: &Snapshot) -> Vec<Request> {
    let Some(client) = snapshot.clients.iter().find(|client| client.address == window) else {
        return Vec::new();
    };
    if client.workspace.id == AGENT_WORKSPACE
        && let Some(thread) = client.thread.as_deref()
    {
        return vec![Request::arrange(
            crowbar_protocol::lever::WorkspaceAction::BringHere,
            thread,
            Some(window),
            snapshot,
        )];
    }
    let mut requests = vec![Request::Move {
        window,
        workspace: snapshot.workspace,
    }];
    if snapshot.visiting.is_some() {
        requests.push(Request::FocusWorkspace(snapshot.workspace));
    }
    requests
}

/// The thread's title, shown while the pointer rests on its chip.
pub(crate) struct ChipTip {
    pub(crate) label: SharedString,
    pub(crate) palette: crate::theme::Palette,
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
                .text_size(p.interface.px(11.5))
                .text_color(rgb(p.text))
                .child(self.label.clone()),
        )
    }
}

/// The menu of one thread's windows, opened from its chip.
pub(crate) struct WindowMenu {
    model: Entity<Model>,
    focus: FocusHandle,
    controls: crowbar_ui::FocusPool<Control>,
    scroll: ScrollHandle,
    thread: String,
    /// The windows the menu asks whether to close, each with whether it is on
    /// one of the person's workspaces.
    closing: Option<Vec<(String, bool)>>,
    /// Where the chip's left edge is, from the bar's left.
    left: f32,
}

impl Popover for WindowMenu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WindowCommand {
    Visibility(VisibilityAction),
    Move(WindowAction),
    Close,
}

/// A button of the menu.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Control {
    Window(String, WindowCommand),
    CloseAll,
    KeepAll,
    ConfirmCloseAll,
}

impl WindowCommand {
    fn label(self) -> &'static str {
        match self {
            Self::Visibility(action) => action.label(),
            Self::Move(action) => action.label(),
            Self::Close => "Close",
        }
    }
}

/// What a question to close every window covers.
fn asked_to_close(entries: &[MenuEntry]) -> Vec<(String, bool)> {
    entries
        .iter()
        .map(|entry| (entry.window.clone(), entry.on.is_some()))
        .collect()
}

impl WindowMenu {
    fn activate(&mut self, control: &Control, w: &mut Window, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let entries = menu_entries(&m.snapshot, &self.thread);
        log::info!("SHELL agent window {control:?}");
        match control {
            Control::CloseAll => {
                self.closing = Some(asked_to_close(&entries));
                return self.focus_control(Control::KeepAll, w, cx);
            }
            Control::KeepAll => return self.keep_all(w, cx),
            Control::ConfirmCloseAll => match self.closing.take() {
                Some(windows) if windows == asked_to_close(&entries) => {
                    m.compositor
                        .close_windows(windows.into_iter().map(|(window, _)| window).collect());
                }
                _ => return cx.notify(),
            },
            Control::Window(id, command) => {
                let Some(entry) = entries.iter().find(|entry| entry.window == *id) else {
                    return;
                };
                match command {
                    WindowCommand::Close => m.compositor.close_windows(vec![id.clone()]),
                    WindowCommand::Visibility(action) if entry.visibility_action() == *action => {
                        m.compositor.agent_workspace_requests(visibility_requests_for(entry));
                    }
                    WindowCommand::Move(action) if entry.action == *action => {
                        m.compositor.agent_workspace_requests(requests_for(entry, &m.snapshot));
                    }
                    _ => return,
                }
            }
        }
        self.close(w, cx);
    }

    fn focus_control(&mut self, control: Control, w: &mut Window, cx: &mut Context<Self>) {
        let handle = self.controls.handle(control, cx);
        w.focus(&handle, cx);
        cx.notify();
    }

    /// Takes back the question whether to close every window.
    fn keep_all(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.closing = None;
        self.focus_control(Control::CloseAll, w, cx);
    }

    fn close_all_question(&mut self, entries: &[MenuEntry], tight: bool, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.model.read(cx).palette();
        let count = entries.len();
        let question = format!("Close all {count} windows?");
        let note = match entries.iter().filter(|entry| entry.on.is_some()).count() {
            0 => "Commands in a terminal stop.".to_string(),
            1 => "One is on your workspaces. Commands in a terminal stop.".to_string(),
            yours => format!("{yours} are on your workspaces. Commands in a terminal stop."),
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(if tight { 3. } else { 6. }))
            .pt(px(4.))
            .child(
                div()
                    .id("close-all-question")
                    .role(Role::Alert)
                    .aria_label(format!("{question} {note}"))
                    .flex()
                    .flex_col()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(question))
                    .child(
                        div()
                            .text_size(p.interface.px(10.5))
                            .text_color(rgb(p.muted))
                            .child(note),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(4.))
                    .child(self.button(Control::KeepAll, "Cancel", "", tight, w, cx))
                    .child(
                        self.button(
                            Control::ConfirmCloseAll,
                            "Close all",
                            &format!("{count} windows"),
                            tight,
                            w,
                            cx,
                        )
                        .text_color(rgb(p.danger())),
                    ),
            )
    }

    fn button(
        &mut self,
        control: Control,
        label: &'static str,
        of: &str,
        tight: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.model.read(cx).palette();
        let keyboard = control.clone();
        let focus = self.controls.handle(control.clone(), cx);
        let focused = focus.is_focused(w);
        div()
            .id(format!("thread-window-{control:?}"))
            .track_focus(&focus)
            .role(Role::Button)
            .aria_label(format!("{label} {of}").trim_end().to_string())
            .flex_none()
            .px(px(if tight { 4. } else { 7. }))
            .py(px(3.))
            .whitespace_nowrap()
            .rounded(px(5.))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .text_size(p.interface.px(11.))
            .text_color(rgb(p.text))
            .when(focused, |d| {
                d.border_dashed().border_color(rgb(crowbar_ui::compact::signal(p.ui)))
            })
            .child(label)
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if !event.is_keyboard() && event.click_count() == 1 {
                    this.activate(&control, w, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                if crowbar_ui::is_activate_key(event) {
                    cx.stop_propagation();
                    this.activate(&keyboard, w, cx);
                }
            }))
    }
}

impl Render for WindowMenu {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = w.viewport_size();
        let width = (size.width - px(12.)).clamp(px(1.), px(420.));
        let left = px(self.left - 8.).clamp(px(6.), (size.width - width - px(6.)).max(px(6.)));
        let tight = width < px(280.);
        let m = self.model.read(cx);
        let p = m.palette();
        let narrow = width < p.interface.px(360.);
        let entries = menu_entries(&m.snapshot, &self.thread);
        let title = agent_chips(&m.snapshot, m.agent.state().threads(), m.agent.state().active_uses())
            .into_iter()
            .find(|chip| chip.thread == self.thread)
            .map_or_else(|| self.thread.clone(), |chip| chip.title);
        if self
            .closing
            .as_ref()
            .is_some_and(|closing| *closing != asked_to_close(&entries))
        {
            self.closing = None;
        }
        let asking = self.closing.is_some();
        let several = entries.len() > 1;
        self.controls.retain(|control| match control {
            Control::Window(id, command) => {
                !asking
                    && entries
                        .iter()
                        .any(|e| e.window == *id && e.commands().contains(command))
            }
            Control::CloseAll => several && !asking,
            Control::KeepAll | Control::ConfirmCloseAll => asking,
        });
        let is_focused = |control: &Control| self.controls.get(control).is_some_and(|handle| handle.is_focused(w));
        let focused = entries
            .iter()
            .position(|entry| {
                entry
                    .commands()
                    .into_iter()
                    .any(|command| is_focused(&Control::Window(entry.window.clone(), command)))
            })
            .or_else(|| is_focused(&Control::CloseAll).then_some(entries.len()));
        if let Some(index) = focused {
            self.scroll.scroll_to_item(index);
        } else if !self.focus.is_focused(w) && !is_focused(&Control::KeepAll) && !is_focused(&Control::ConfirmCloseAll)
        {
            w.focus(&self.focus, cx);
        }
        let question = asking.then(|| self.close_all_question(&entries, tight, w, cx));
        let close_all = (several && !asking).then(|| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .px(px(if tight { 3. } else { 6. }))
                .pt(px(2.))
                .child(self.button(
                    Control::CloseAll,
                    "Close all",
                    &format!("windows of {title}"),
                    tight,
                    w,
                    cx,
                ))
        });
        let panel = div()
            .id("agent-window-menu")
            .role(Role::Group)
            .aria_label(title.clone())
            .w(width)
            .max_h((size.height - px(bar_strip(p, size.width.into()) + 10.)).max(px(40.)))
            .p(px(if tight { 5. } else { 8. }))
            .flex()
            .flex_col()
            .gap(px(2.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(12.))
            .line_height(p.interface.line(15.))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .when(!(asking && tight), |panel| {
                panel.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .pb(px(3.))
                        .text_size(p.interface.px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .truncate()
                        .child(title),
                )
            });
        let mut list = div()
            .id("thread-window-list")
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, w, cx| {
                if this.scroll.max_offset().y > px(0.) {
                    w.focus(&this.focus, cx);
                    cx.notify();
                }
            }));
        if entries.is_empty() {
            list = list.child(div().px(px(6.)).py(px(4.)).text_color(rgb(p.muted)).child("No windows"));
        }
        for entry in entries {
            let subtitle = entry_subtitle(&entry);
            let buttons = (!asking).then(|| {
                entry.commands().map(|command| {
                    let control = Control::Window(entry.window.clone(), command);
                    self.button(control, command.label(), &entry.label, tight, w, cx)
                })
            });
            list = list.child(
                div()
                    .flex()
                    .flex_none()
                    .when(narrow, gpui::Styled::flex_col)
                    .when(!narrow, gpui::Styled::items_center)
                    .gap(px(if narrow { 3. } else { 8. }))
                    .px(px(if tight { 3. } else { 6. }))
                    .py(px(if tight { 2. } else { 4. }))
                    .child(
                        div()
                            .when(!narrow, gpui::Styled::flex_1)
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(rgb(if entry.minimized { p.muted } else { p.text }))
                                    .child(entry.label.clone()),
                            )
                            .when_some(subtitle, |d, sub| {
                                d.child(
                                    div()
                                        .text_size(p.interface.px(10.5))
                                        .text_color(rgb(p.muted))
                                        .truncate()
                                        .child(sub),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(if tight { 3. } else { 4. }))
                            .children(buttons.into_iter().flatten()),
                    ),
            );
        }
        div()
            .id("agent-window-menu-backdrop")
            .key_context("AgentWindowMenu")
            .track_focus(&self.focus)
            .size_full()
            .pt(px(bar_strip(p, size.width.into()) + 4.))
            .pl(left)
            .flex()
            .items_start()
            .font_family(crowbar_ui::FONT_UI)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, w, cx| {
                let key = &event.keystroke;
                let mods = key.modifiers;
                if key.key == "tab" && !mods.control && !mods.alt && !mods.platform && !mods.function {
                    if mods.shift {
                        w.focus_prev(cx);
                    } else {
                        w.focus_next(cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Close, w, cx| {
                if this.closing.is_some() {
                    this.keep_all(w, cx);
                } else {
                    this.close(w, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(
                panel
                    .when(!(asking && tight), |panel| panel.child(list.children(close_all)))
                    .children(question),
            )
    }
}

/// Opens the menu of `thread`'s windows under its chip, at `left` from the
/// bar's left, or closes the one that is open.
pub(crate) fn toggle_menu(model: Entity<Model>, thread: String, left: f32, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if open.is_some_and(ActivePopover::is::<WindowMenu>) {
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
                controls: crowbar_ui::FocusPool::new(),
                scroll: ScrollHandle::new(),
                thread,
                closing: None,
                left,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(w)));
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the Agent's window menu: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AGENT_WORKSPACE, ActiveWindowUse, AgentChip, MenuEntry, Request, Snapshot, ThreadSummary, VisibilityAction,
        WindowAction, agent_chips, entry_subtitle, menu_entries, numbered_chip_selected, requests_for,
        thread_has_windows, visibility_requests_for,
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
            conversation: false,
            result_on_hold: false,
            decisions: Vec::new(),
            finished: false,
            copy: None,
            side: None,
            order: None,
            last_reply: None,
            fork: None,
            project: None,
            project_choices: Vec::new(),
            parent: None,
            archived: false,
            moved_away: false,
            thread: thread.into(),
            title: title.into(),
            cwd: String::new(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            mode: None,
            waiting: false,
            pending: Vec::new(),
            queued: false,
            subagents: 0,
            started: 1,
            updated: 1,
            turns: 0,
            state: "done".into(),
            working: false,
            unread: false,
            titling: false,
            closing: None,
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
        let mut minimized = window("0x3", "", 2, Some("t-a"));
        minimized.minimized = true;
        let snap = snapshot(
            2,
            None,
            vec![
                window("0x2", "Bank sign-in", AGENT_WORKSPACE, Some("t-a")),
                minimized,
                window("0x4", "other", AGENT_WORKSPACE, Some("t-b")),
                window("0x5", "notes", 2, None),
            ],
        );
        let entries = menu_entries(&snap, "t-a");
        assert_eq!(
            entries,
            vec![
                MenuEntry {
                    window: "0x2".into(),
                    label: "foot — Bank sign-in".into(),
                    on: None,
                    minimized: false,
                    action: WindowAction::BringHere,
                },
                MenuEntry {
                    window: "0x3".into(),
                    label: "foot".into(),
                    on: Some(2),
                    minimized: true,
                    action: WindowAction::SendBack,
                },
            ]
        );
        assert_eq!(entries[0].visibility_action(), VisibilityAction::Minimize);
        assert_eq!(entries[0].visibility_action().label(), "Minimize");
        assert_eq!(entry_subtitle(&entries[0]), None);
        assert_eq!(
            visibility_requests_for(&entries[0]),
            vec![Request::Minimize { window: "0x2".into() }]
        );

        assert_eq!(entries[1].visibility_action(), VisibilityAction::Restore);
        assert_eq!(entries[1].visibility_action().label(), "Restore");
        assert_eq!(entry_subtitle(&entries[1]).as_deref(), Some("Workspace 2 · Minimized"));
        assert_eq!(
            visibility_requests_for(&entries[1]),
            vec![Request::Focus { window: "0x3".into() }]
        );

        let visible_on_ws = MenuEntry {
            minimized: false,
            ..entries[1].clone()
        };
        assert_eq!(entry_subtitle(&visible_on_ws).as_deref(), Some("Workspace 2"));
        let minimized_in_agent_ws = MenuEntry {
            minimized: true,
            ..entries[0].clone()
        };
        assert_eq!(entry_subtitle(&minimized_in_agent_ws).as_deref(), Some("Minimized"));
    }

    #[test]
    fn bring_here_moves_the_window_to_the_persons_workspace_and_ends_a_visit() {
        use crowbar_protocol::lever::{WorkspaceAction, WorkspaceExpectation};
        for visiting in [None, Some("t-a"), Some("t-b")] {
            let desktop = snapshot(3, visiting, vec![window("0x2", "foot", AGENT_WORKSPACE, Some("t-a"))]);
            let entry = &menu_entries(&desktop, "t-a")[0];
            assert_eq!(
                requests_for(entry, &desktop),
                vec![Request::Arrange {
                    action: WorkspaceAction::BringHere,
                    window: Some("0x2".into()),
                    expected: WorkspaceExpectation {
                        thread: "t-a".into(),
                        workspace: 3,
                        visiting: visiting.map(str::to_owned),
                    },
                }]
            );
            assert!(requests_for(entry, &snapshot(3, visiting, vec![])).is_empty());
        }
    }

    #[test]
    fn the_launcher_can_bring_a_personal_window_or_a_picker_over_a_childs_window() {
        for (title, workspace) in [("foot", 2), ("Picker", AGENT_WORKSPACE)] {
            for visiting in [None, Some("t-a")] {
                let desktop = snapshot(3, visiting, vec![window("0x2", title, workspace, None)]);
                let mut expected = vec![Request::Move {
                    window: "0x2".into(),
                    workspace: 3,
                }];
                if visiting.is_some() {
                    expected.push(Request::FocusWorkspace(3));
                }
                assert_eq!(
                    super::bring_here("0x2".into(), &desktop),
                    expected,
                    "{title}, {visiting:?}"
                );
            }
        }
    }

    #[test]
    fn send_back_returns_the_window_to_its_threads_agents_workspace() {
        let entry = MenuEntry {
            window: "0x3".into(),
            label: "foot".into(),
            on: Some(2),
            minimized: false,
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
            (r#"{"id":"0x2","op":"focus_window"}"#, &[r#"{"reply":"ok"}"#]),
            (r#"{"id":"0x2","op":"minimize_window"}"#, &[r#"{"reply":"ok"}"#]),
        ]);
        for request in [
            Request::Show { thread: "t-a".into() },
            Request::Move {
                window: "0x2".into(),
                workspace: 3,
            },
            Request::FocusWorkspace(3),
            Request::Return { window: "0x2".into() },
            Request::Focus { window: "0x2".into() },
            Request::Minimize { window: "0x2".into() },
        ] {
            request.send(&compositor).unwrap();
        }
        peer.join().unwrap();
    }
}
