// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::controller::{GoalAction, NoteAction};
use crate::agent::{AgentEffect, types::AgentCommand};
use crowbar_protocol::lever::HistoryQuery;

pub(super) mod search;

impl AgentSurface {
    pub(super) fn project_options(
        &self,
        project: &crowbar_protocol::lever::ProjectSummary,
        controls: &mut Controls,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = &project.id;
        let options = format!("project-options:{id}");
        let show = {
            let source = options.clone();
            let id = id.clone();
            move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                this.open_row_menu(
                    id.clone(),
                    RowKind::Project { source: source.clone() },
                    this.row_corner(&source),
                    w,
                    cx,
                );
            }
        };
        style::icon_button(
            SharedString::from(options.clone()),
            "more",
            format!("Project menu for {}", project.name),
            true,
            p,
        )
        .track_focus(&controls.push(&options, Some(id), true, cx))
        .aria_description(project.primary.clone())
        .aria_keyshortcuts("Shift+F10")
        .aria_expanded(
            self.navigation()
                .thread_menu
                .as_ref()
                .is_some_and(|m| matches!(m.kind, RowKind::Project { .. }) && m.id == *id),
        )
        .child(tracked(&self.frame, options, self.navigation().in_thread_area))
        .map(|button| activate_button(button, show, cx))
    }

    fn take_project_item(
        &mut self,
        item: MenuItem,
        id: String,
        source: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_row_menu(w, cx);
        let agent = &self.model.read(cx).agent;
        let Some(project) = agent.project().get(&id) else {
            return;
        };
        let change = UpdateProject {
            project: id.clone(),
            ..Default::default()
        };
        let action = match item {
            MenuItem::FocusProject => ThreadAction::FocusProject((agent.focused_project() != Some(&id)).then_some(id)),
            MenuItem::PinProject => ThreadAction::UpdateProject(Box::new(UpdateProject {
                pinned: Some(!project.pinned),
                ..change
            })),
            MenuItem::RenameProject => {
                self.start_project_rename(id, source, w, cx);
                return;
            }
            MenuItem::ProjectSettings => {
                self.action(ThreadAction::project_settings(&id), w, cx);
                self.navigation_mut().settings_return = Some(source);
                return;
            }
            MenuItem::ProjectActions => {
                self.open_project_actions(id, w, cx);
                return;
            }
            MenuItem::SetIcon(icon) => ThreadAction::UpdateProject(Box::new(UpdateProject {
                icon: Some(icon.clone()),
                ..change
            })),
            MenuItem::MoveUp | MenuItem::MoveDown => ThreadAction::MoveProject {
                project: id,
                up: item == MenuItem::MoveUp,
            },
            MenuItem::RecentUse => ThreadAction::RecentProjects,
            MenuItem::ArchiveProject => ThreadAction::PreviewProjectArchive(id),
            MenuItem::ConfirmRemoval => ThreadAction::RemoveProject(id),
            MenuItem::ProjectNotes => ThreadAction::Note(NoteAction::Open(id)),
            _ => return,
        };
        self.action(action, w, cx);
    }

    pub(super) fn start_project_rename(&mut self, id: String, source: String, w: &mut Window, cx: &mut Context<Self>) {
        let agent = &self.model.read(cx).agent;
        if agent.state().connected()
            && let Some(project) = agent.project().get(&id)
        {
            self.begin_rename(Rename::Project { id, source }, project.name.clone(), w, cx);
        }
    }

    fn invalid_project_name(&self, cx: &App) -> bool {
        matches!(self.renaming, Some(Rename::Project { .. }))
            && !UpdateProject::valid_name(self.rename_input.read(cx).text().trim())
    }

    pub(super) fn project_name_field(&self, p: Palette, cx: &App) -> Div {
        let invalid = self.invalid_project_name(cx);
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(4.))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(p.grow(style::CONTROL))
                    .px(px(6.))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(if invalid { p.danger() } else { p.focus }))
                    .flex()
                    .items_center()
                    .child(div().min_w_0().flex_1().child(self.rename_input.clone()))
                    .child(tracked(
                        &self.frame,
                        "project-rename".into(),
                        self.navigation().in_thread_area,
                    )),
            )
            .when(invalid, |field| {
                let message = "Enter a name on one line, up to 128 bytes.";
                field.child(
                    div()
                        .id("project-name-error")
                        .role(Role::Status)
                        .aria_label(message)
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.danger()))
                        .child(message),
                )
            })
    }

    /// Where a thread's row is, for a menu the keys asked for.
    pub(super) fn row_corner(&self, thread: &str) -> Point<Pixels> {
        let id = format!("thread:{thread}");
        self.frame
            .borrow()
            .controls
            .iter()
            .find(|(control, _, _)| control == &id || control == thread)
            .map_or_default(|(_, bounds, _)| {
                point(bounds.origin.x + px(24.), bounds.origin.y + bounds.size.height - px(6.))
            })
    }

    /// Brings up the menu of `thread`'s row at `at`.
    pub(crate) fn open_thread_menu(
        &mut self,
        thread: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_row_menu(thread, RowKind::Thread, at, window, cx);
    }

    /// Brings up the menu of an unsent draft row at `at`.
    pub(crate) fn open_draft_menu(
        &mut self,
        draft_id: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_row_menu(draft_id, RowKind::Draft, at, window, cx);
    }

    pub(super) fn open_row_menu(
        &mut self,
        id: String,
        kind: RowKind,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_rename(true, window, cx);
        if self.picker_open {
            self.close_picker(false, window, cx);
        }
        self.dispatch_intent(AgentIntent::MenuOpened, window, cx);
        let within: f32 = window.viewport_size().width.into();
        let measure = MenuMeasure::new(self.palette(cx));
        let (menu_left, _) = place_menu((at.x.into(), 0.), (measure.width, 0.), (within, f32::MAX));
        let reply = (kind == RowKind::Thread)
            .then(|| {
                let state = self.model.read(cx).agent.state();
                state
                    .threads()
                    .iter()
                    .find(|t| t.thread == id)
                    .and_then(|t| t.last_reply)
            })
            .flatten();
        self.navigation_mut().thread_menu = Some(ThreadMenu {
            id,
            reply,
            removing_project: false,
            message: None,
            query: None,
            from_row: false,
            at,
            row: matches!(kind, RowKind::Project { .. }).then_some(0),
            copy_open: false,
            copy_beside: kind != RowKind::Draft && copy_menu_beside(menu_left, within, measure).is_some(),
            kind,
            copy_row: None,
        });
        // The surface takes the keys, so the menu's reach it.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(in crate::drawer) fn open_message_menu(
        &mut self,
        thread: String,
        point: ForkPoint,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_thread_menu(thread, at, window, cx);
        if let Some(menu) = &mut self.navigation_mut().thread_menu {
            menu.message = Some(point);
            menu.row = Some(0);
        }
    }

    pub(in crate::drawer) fn open_link_menu(
        &mut self,
        id: String,
        link: Link,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let back = window.focused(cx);
        self.open_row_menu(id, RowKind::Link { link, back }, at, window, cx);
        if let Some(menu) = &mut self.navigation_mut().thread_menu {
            menu.row = Some(0);
        }
    }

    pub(super) fn send_search(&mut self, command: AgentCommand, cx: &mut Context<Self>) {
        self.apply_effects(vec![AgentEffect::SendLeverCommand(command)], None, cx);
    }

    pub(super) fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        self.send_search(
            AgentCommand::SearchHistory(HistoryQuery {
                request: search::next_request(),
                text: String::new(),
                project: None,
                cursor: None,
            }),
            cx,
        );
    }

    pub(super) fn end_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = self.navigation_mut().search.take() {
            self.navigation_mut().search = search.suspended.map(|visit| *visit);
            if search.pending.is_some() {
                self.cancel_scan(cx);
            }
        }
    }

    pub(in crate::drawer) fn thread_menu_open(&self) -> bool {
        self.navigation().thread_menu.is_some()
    }

    pub(crate) fn close_thread_menu(&mut self, cx: &mut Context<Self>) {
        if self.navigation().search_open() {
            self.end_search(cx);
        }
        if self.navigation_mut().thread_menu.take().is_some() {
            cx.notify();
        }
    }

    fn dismiss_row_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.navigation_mut().thread_menu.take() {
            match &menu.kind {
                RowKind::Link { back: Some(back), .. } => window.focus(back, cx),
                _ => self.restore_row(&menu.source(), window, cx),
            }
            cx.notify();
        }
    }

    pub(super) fn restore_row(&self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.navigation().rows.iter().find(|row| row.id == source) {
            self.navigation().focus_row(&self.frame, row, window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn menu_entries(&self, cx: &App) -> Option<(Vec<Vec<MenuEntry>>, Vec<MenuEntry>)> {
        let menu = self.navigation().thread_menu.as_ref()?;
        let agent = &self.model.read(cx).agent;
        let state = agent.state();
        let connected = state.connected();
        match menu.kind {
            RowKind::Project { .. } if menu.removing_project => {
                agent.project().get(&menu.id)?;
                Some((rows::removal_menu(connected && !agent.project().saving), Vec::new()))
            }
            RowKind::Project { .. } => Some((
                rows::project_menu(
                    &agent.project().saved,
                    &menu.id,
                    agent.focused_project() == Some(&menu.id),
                    agent.manual_order(),
                    connected,
                    state.may_leave() && !agent.project().saving,
                )?,
                rows::icon_menu(connected),
            )),
            RowKind::Draft => Some((rows::draft_menu(), Vec::new())),
            RowKind::Link { ref link, .. } => Some((rows::link_menu(link), Vec::new())),
            RowKind::Thread => {
                let thread = state.threads().iter().find(|thread| thread.thread == menu.id)?;
                Some((
                    menu.groups(thread, agent, connected && !agent.forking()),
                    rows::copy_menu(thread, connected),
                ))
            }
        }
    }

    fn submenu_trigger(&self, cx: &App) -> Option<usize> {
        let (groups, _) = self.menu_entries(cx)?;
        groups
            .iter()
            .flatten()
            .position(|entry| matches!(entry.item, MenuItem::Copy | MenuItem::ProjectIcon))
    }

    /// Carries out an item of the open menu.
    pub(crate) fn take_menu_item(&mut self, item: MenuItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.navigation().thread_menu.clone() else {
            return;
        };
        if menu.query.is_some() && !self.navigation().command_available(item, &self.model.read(cx).agent) {
            return;
        }
        let thread = menu.id.clone();
        let copy = |what| ThreadAction::Copy {
            thread: thread.clone(),
            what,
        };
        let action = match item {
            MenuItem::RemoveProject => {
                if let Some(menu) = self.navigation_mut().thread_menu.as_mut() {
                    menu.removing_project = true;
                    menu.row = Some(0);
                    menu.copy_open = false;
                }
                cx.notify();
                return;
            }
            MenuItem::CancelRemoval => {
                self.dismiss_row_menu(window, cx);
                return;
            }
            MenuItem::ConfirmRemoval if !menu.removing_project => return,
            MenuItem::ConfirmRemoval
            | MenuItem::ArchiveProject
            | MenuItem::FocusProject
            | MenuItem::ProjectActions
            | MenuItem::ProjectSettings
            | MenuItem::ProjectNotes
            | MenuItem::PinProject
            | MenuItem::RenameProject
            | MenuItem::SetIcon(_)
            | MenuItem::MoveUp
            | MenuItem::MoveDown
            | MenuItem::RecentUse => {
                let RowKind::Project { source } = menu.kind else { return };
                self.take_project_item(item, thread, source, window, cx);
                return;
            }
            MenuItem::Copy | MenuItem::ProjectIcon => {
                let trigger = self.submenu_trigger(cx);
                if let Some(menu) = self.navigation_mut().thread_menu.as_mut() {
                    menu.copy_open = copy_open_after_press(menu.copy_beside, menu.copy_open);
                    menu.copy_row = None;
                    menu.row = trigger;
                }
                cx.notify();
                return;
            }
            MenuItem::Rename => {
                self.navigation_mut().thread_menu = None;
                self.start_rename(thread, window, cx);
                return;
            }
            MenuItem::Fork | MenuItem::Branch => {
                let point = menu.message.or_else(|| {
                    menu.reply.map(|turn| ForkPoint {
                        turn,
                        message: ForkMessage::Reply,
                    })
                });
                let Some(point) = point else { return };
                ThreadAction::Fork { thread, point }
            }
            MenuItem::EditMessage => {
                let Some(point) = menu.message else { return };
                ThreadAction::EditMessage { thread, point }
            }
            MenuItem::CopyMessage => {
                let Some(point) = menu.message else { return };
                ThreadAction::CopyMessage { thread, point }
            }
            MenuItem::CopyMessageLink => {
                let Some(point) = menu.message else { return };
                if let Some(url) = crowbar_protocol::lever::message_link(&thread, point) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                }
                self.navigation_mut().thread_menu = None;
                self.focus_composer(window, cx);
                cx.notify();
                return;
            }
            MenuItem::RecordGoal => {
                let Some(ForkPoint {
                    turn,
                    message: ForkMessage::Message,
                }) = menu.message
                else {
                    return;
                };
                ThreadAction::Goal(GoalAction::Record { thread, turn })
            }
            MenuItem::KeepNote => {
                let Some(point) = menu.message else { return };
                ThreadAction::Note(NoteAction::KeepMessage { thread, point })
            }
            MenuItem::OpenLink | MenuItem::ShowInFiles | MenuItem::CopyLink => {
                let RowKind::Link { link, .. } = menu.kind else { return };
                self.dismiss_row_menu(window, cx);
                match (item, link) {
                    (MenuItem::CopyLink, Link::File { path, .. }) => self.copy_code(thread, path, cx),
                    (MenuItem::CopyLink, Link::Web { url, .. } | Link::Copy { url, .. }) => {
                        self.copy_code(thread, url, cx);
                    }
                    (MenuItem::ShowInFiles, Link::File { path, .. }) => self.open_file_link(path, true, cx),
                    (MenuItem::OpenLink, link) => self.follow_link(thread, link, window, cx),
                    _ => {}
                }
                return;
            }
            MenuItem::New => self.model.read(cx).agent.new_thread_action(),
            MenuItem::RegenerateTitle => ThreadAction::RegenerateTitle(thread.clone()),
            MenuItem::MarkUnread => ThreadAction::MarkUnread(thread.clone()),
            MenuItem::Finish => {
                let Some(row) = self
                    .model
                    .read(cx)
                    .agent
                    .state()
                    .threads()
                    .iter()
                    .find(|row| row.thread == thread)
                else {
                    return;
                };
                ThreadAction::FinishThread {
                    thread: thread.clone(),
                    finished: !row.finished,
                }
            }
            MenuItem::CopyPath => copy(CopyWhat::Path),
            MenuItem::CopyThread => copy(CopyWhat::Thread),
            MenuItem::CopyId => copy(CopyWhat::Id),
            MenuItem::Archive => ThreadAction::ArchiveThread(thread.clone()),
            MenuItem::Delete => ThreadAction::AskDeleteThread(thread.clone()),
            MenuItem::DiscardDraft => ThreadAction::DiscardDraft(thread.clone()),
        };
        log::info!("SHELL agent-thread-menu item={}", item.id());
        if menu.query.is_some() {
            self.end_search(cx);
        }
        self.navigation_mut().thread_menu = None;
        if menu.from_row {
            self.restore_row(&menu.source(), window, cx);
        } else if menu.query.is_some() && !self.model.read(cx).agent.state().list_view() {
            self.focus_composer(window, cx);
        }
        self.action(action, window, cx);
        cx.notify();
    }

    /// A key while the menu is up. Says whether the menu took it.
    pub(super) fn row_menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.navigation_mut().thread_menu.as_mut() else {
            return false;
        };
        if key == "escape" && menu.message.is_some() {
            self.close_thread_menu(cx);
            self.focus_composer(window, cx);
            return true;
        }
        let Some((groups, copies)) = self.menu_entries(cx) else {
            self.dismiss_row_menu(window, cx);
            return false;
        };
        let entries: Vec<_> = groups.into_iter().flatten().collect();
        let Some(menu) = self.navigation_mut().thread_menu.as_mut() else {
            return false;
        };
        let on_copy = menu
            .row
            .and_then(|row| entries.get(row))
            .is_some_and(|entry| entry.enabled && matches!(entry.item, MenuItem::Copy | MenuItem::ProjectIcon));
        match key {
            "escape" | "left" if menu.copy_open => {
                menu.copy_open = false;
                menu.copy_row = None;
            }
            "escape" => self.dismiss_row_menu(window, cx),
            "up" | "down" if menu.copy_open => menu.copy_row = step_row(&copies, menu.copy_row, key == "down"),
            "up" | "down" => menu.row = step_row(&entries, menu.row, key == "down"),
            "right" if on_copy => {
                menu.copy_open = true;
                menu.copy_row = step_row(&copies, None, true);
            }
            "enter" | "space" => {
                let item = if menu.copy_open {
                    menu.copy_row.and_then(|row| copies.get(row))
                } else {
                    menu.row.and_then(|row| entries.get(row))
                };
                if let Some(entry) = item.filter(|entry| entry.enabled) {
                    let item = entry.item;
                    self.take_menu_item(item, window, cx);
                    if matches!(item, MenuItem::Copy | MenuItem::ProjectIcon)
                        && let Some(menu) = self.navigation_mut().thread_menu.as_mut()
                    {
                        menu.copy_row = step_row(&copies, None, true);
                    }
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn menu_item(
        &self,
        entry: &MenuEntry,
        on: bool,
        opens: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let item = entry.item;
        let label = self
            .navigation()
            .thread_menu
            .as_ref()
            .filter(|_| item == MenuItem::Fork)
            .and_then(|menu| {
                let state = self.model.read(cx).agent.state();
                let row = state.threads().iter().find(|t| t.thread == menu.id)?;
                Some(rows::fork_label(row, menu.reply))
            })
            .unwrap_or_else(|| entry.label.to_owned());
        let enabled = entry.enabled;
        let chosen = matches!(item, MenuItem::SetIcon(icon)
            if self.navigation().thread_menu.as_ref()
                .and_then(|menu| self.model.read(cx).agent.project().get(&menu.id))
                .is_some_and(|p| crate::catalog::project_icon(&p.icon) == crate::catalog::project_icon(icon)));
        let ink = match (enabled, entry.danger) {
            (false, _) => style::mix(p.muted, p.elevated(), 0.45),
            (true, true) => p.danger(),
            (true, false) => p.text,
        };
        let fill = style::mix(p.elevated(), p.text, if p.is_dark() { 0.10 } else { 0.07 });
        div()
            .id(SharedString::from(format!("thread-menu-{}", item.id())))
            .role(Role::MenuItem)
            .aria_label(label.clone())
            .aria_disabled(!enabled)
            .when(on, StatefulInteractiveElement::aria_active_descendant)
            .relative()
            .w_full()
            .h(p.grow(MENU_ITEM))
            .px(px(10.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(p.interface.px(style::UI))
            .text_color(rgb(ink))
            .border_1()
            .border_color(transparent_black())
            .when(on && enabled, |d| {
                d.bg(rgb(fill)).border_dashed().border_color(rgb(p.focus))
            })
            .when_some(
                match item {
                    MenuItem::SetIcon(icon) => Some(icon),
                    _ => None,
                },
                |d, icon| d.child(p.icon(crate::catalog::project_icon(icon), ink, 16.).flex_none()),
            )
            .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(rgb(fill))))
            .child(div().flex_1().min_w_0().text_ellipsis().child(label))
            .when(chosen, |d| {
                d.aria_description("Current icon").child(icon("check", ink, 13.))
            })
            .when(opens, |d| d.child(icon("chevron-right", p.muted, 14.)))
            .child(tracked(&self.frame, format!("thread-menu:{}", item.id()), false))
            // Stop propagation so mousedown on a menu item does not trigger the backdrop close handler.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(opens && enabled, |d| {
                d.on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    let trigger = this.submenu_trigger(cx);
                    if *hovered
                        && let Some(menu) = this.navigation_mut().thread_menu.as_mut()
                        && menu.copy_beside
                        && !menu.copy_open
                    {
                        menu.copy_open = true;
                        menu.copy_row = None;
                        menu.row = trigger;
                        cx.notify();
                    }
                }))
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.take_menu_item(item, w, cx);
                }
            }))
    }

    pub(super) fn menu_panel(&self, id: &'static str, label: &'static str, width: f32, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Menu)
            .aria_label(label)
            .absolute()
            .w(px(width))
            .p(px(MENU_PAD))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
    }

    /// The open menu, over everything else the surface draws. A press
    /// anywhere off it puts it away.
    pub(super) fn row_menu_layer(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let menu = self.navigation().thread_menu.as_ref()?;
        let project = matches!(menu.kind, RowKind::Project { .. });
        let name = match menu.kind {
            RowKind::Project { .. } => "Project",
            RowKind::Link { .. } => "Link",
            RowKind::Thread | RowKind::Draft => "Thread",
        };
        if menu.kind == RowKind::Draft && !controller.unsent_threads.iter().any(|d| d.id == menu.id) {
            return None;
        }
        let (groups, copies) = self.menu_entries(cx)?;
        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let measure = MenuMeasure::new(p);
        let header = if menu.removing_project { measure.item * 3. } else { 0. };
        let (left, top) = place_menu(
            (menu.at.x.into(), menu.at.y.into()),
            (measure.width, menu_height(&groups, measure) + header),
            within,
        );

        let mut panel = self
            .menu_panel("thread-menu", name, measure.width, p)
            .left(px(left))
            .top(px(top));
        if menu.removing_project {
            let project = controller.project.get(&menu.id)?;
            for (id, text, ink) in [
                (
                    "remove-title",
                    format!("Remove {}?", rows::project_name(project, &controller.project.saved)),
                    p.text,
                ),
                ("remove-path", project.primary.clone(), p.muted),
                ("remove-detail", "Files and threads stay.".into(), p.muted),
            ] {
                panel = panel.child(
                    div()
                        .h(px(measure.item))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .text_size(p.interface.px(style::UI))
                        .text_color(rgb(ink))
                        .child(
                            div()
                                .id(id)
                                .min_w_0()
                                .role(Role::Label)
                                .aria_label(text.clone())
                                .text_ellipsis()
                                .child(style::clipped_text(text.clone().into(), text.into(), p)),
                        ),
                );
            }
        }
        let mut index = 0;
        let mut copy_row_top = top;
        for (group_ix, group) in groups.iter().enumerate() {
            if group_ix > 0 {
                panel = panel.child(div().flex_none().h(px(MENU_GROUP_GAP)));
            }
            for entry in group {
                let opens = matches!(entry.item, MenuItem::Copy | MenuItem::ProjectIcon);
                if opens {
                    copy_row_top = top + MENU_PAD + index as f32 * measure.item + group_ix as f32 * MENU_GROUP_GAP;
                }
                let on = menu.row == Some(index) || (opens && menu.copy_open);
                panel = panel.child(self.menu_item(entry, on, opens, p, cx));
                index += 1;
            }
        }

        let copy_panel = menu.copy_open.then(|| {
            let (x, y) = place_copy_menu((left, top), copy_row_top, copies.len(), within, measure);
            let mut copy_panel = self
                .menu_panel(
                    "thread-copy-menu",
                    if project { "Project icon" } else { "Copy" },
                    measure.copy_width,
                    p,
                )
                .left(px(x))
                .top(px(y));
            for (ix, entry) in copies.iter().enumerate() {
                copy_panel = copy_panel.child(self.menu_item(entry, menu.copy_row == Some(ix), false, p, cx));
            }
            copy_panel
        });

        Some(
            deferred(
                div()
                    .id("thread-menu-layer")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.dismiss_row_menu(w, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, w, cx| this.dismiss_row_menu(w, cx)),
                    )
                    .child(takes_presses(&self.frame))
                    .child(panel)
                    .children(copy_panel),
            )
            .with_priority(2),
        )
    }

    pub(in crate::drawer) fn rename_composing(&self, cx: &App) -> bool {
        self.rename_input.read(cx).is_composing()
    }

    pub(in crate::drawer) fn rename_overlay(&self, window: &Window, cx: &App) -> Option<Deferred> {
        self.renaming.as_ref()?;
        crowbar_ui::TextInput::editing_overlay(&self.rename_input, window, cx)
    }

    /// Turns `thread`'s title into a field, with all of it selected.
    pub(crate) fn start_rename(&mut self, thread: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = self
            .model
            .read(cx)
            .agent
            .state()
            .threads()
            .iter()
            .find(|t| t.thread == thread)
            .map(|t| t.title.clone());
        let Some(title) = title else {
            return;
        };
        // Refuse opening rename while Lever is disconnected so edits are not silently dropped.
        if !self.model.read(cx).agent.state().connected() {
            return;
        }
        self.begin_rename(Rename::Thread(thread), title, window, cx);
    }

    fn begin_rename(&mut self, target: Rename, title: String, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_rename(true, window, cx);
        let all = 0..title.len();
        self.rename_was.clone_from(&title);
        self.rename_input.update(cx, |input, cx| {
            input.set_placeholder(
                match target {
                    Rename::Project { .. } => "Project name",
                    Rename::Thread(_) => "Thread title",
                },
                cx,
            );
            input.set_text_selected(title, all, cx);
            input.begin_writing(cx);
        });
        self.renaming = Some(target);
        let field = self.rename_input.focus_handle(cx);
        if self.rename_blur.is_none() {
            self.rename_blur = Some(cx.on_blur(&field, window, |this, window, cx| {
                if !this.rename_input.focus_handle(cx).is_focused(window) {
                    this.finish_rename(true, window, cx);
                }
            }));
        }
        window.focus(&field, cx);
        cx.notify();
    }

    /// Ends the naming of a thread: with the title typed, or as it was.
    pub(crate) fn finish_rename(&mut self, take: bool, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.rename_input.focus_handle(cx).is_focused(window);
        if focused && take && self.invalid_project_name(cx) {
            return;
        }
        let Some(target) = self.renaming.take() else {
            return;
        };
        let title = self.rename_input.update(cx, |input, cx| {
            input.end_writing(cx);
            input.take_text(cx)
        });
        let (source, action) = match target {
            Rename::Thread(thread) => {
                let source = format!("thread:{thread}");
                let action =
                    title_was_typed(&self.rename_was, &title).then_some(ThreadAction::Rename { thread, title });
                (source, action)
            }
            Rename::Project { id, source } => {
                let name = title.trim();
                let action = (name != self.rename_was && UpdateProject::valid_name(name)).then(|| {
                    ThreadAction::UpdateProject(Box::new(UpdateProject {
                        project: id,
                        name: Some(name.into()),
                        ..Default::default()
                    }))
                });
                (source, action)
            }
        };
        if focused {
            self.restore_row(&source, window, cx);
        }
        if take && let Some(action) = action {
            self.dispatch_intent(AgentIntent::Action(action), window, cx);
        }
        cx.notify();
    }
}
