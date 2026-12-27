// SPDX-License-Identifier: MIT

use super::Sheet;
use crate::{
    agent::ThreadAction,
    compositor::Kind,
    events::Event,
    launcher::{ActivePopover, Choice, Command, ItemKind, Launcher, Popover, Query, SearchLaunch},
    quick_settings,
    quick_status::Change,
};
use crowbar_actions::{power::PowerAct, software::links::SoftwareLink};
use crowbar_theme::typography::TextSize;
use gpui::{Context, Focusable, Window};

impl Command {
    fn surface(self) -> Option<Event> {
        match self {
            Self::Screenshot => Some(Event::Screenshot),
            Self::EditLastScreenshot => Some(Event::EditLastScreenshot),
            Self::Record(_) => Some(Event::RecordScreen),
            Self::Characters => Some(Event::Picker(Kind::Characters)),
            Self::Clipboard => Some(Event::Picker(Kind::History)),
            Self::QuickThemes => Some(Event::ThemeSwitcher),
            _ => None,
        }
    }
}

impl Launcher {
    pub(in crate::launcher) fn show_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_choose(cx) {
            return;
        }
        self.confirming = None;
        if let Some(ItemKind::Command(command)) = self.selected_item().map(|item| &item.kind)
            && let Some(reason) = self.command_unavailable(*command, cx)
        {
            self.error = Some(reason.into());
            cx.notify();
            return;
        }
        if let Some(item) = self.selected_item() {
            let model = self.model.read(cx);
            self.menu = Some(if matches!(item.kind, ItemKind::Command(Command::Scale)) {
                let Some(output) = crate::quick_settings::target_output(&model.quick_status, None, w, cx) else {
                    self.error = Some("Display unavailable.".into());
                    cx.notify();
                    return;
                };
                Sheet::scales(item, output)
            } else if matches!(item.kind, ItemKind::Command(Command::TextSize)) {
                Sheet::text_sizes(item, quick_settings::text_size(model))
            } else {
                Sheet::new(item, model, self)
            });
            self.navigated = true;
            self.results_revision += 1;
            w.focus(&self.menu_focus, cx);
            cx.notify();
        }
    }

    pub(in crate::launcher) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_choose(cx) {
            return;
        }
        if !self.listing()
            && let Some(result) = crowbar_calc::launcher_result(&self.query)
        {
            if let Ok(value) = result {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.to_string()));
                self.close(window, cx);
            }
            return;
        }
        let Some(item) = self.selected_item() else { return };
        let choice = || Choice::new(&item.id, Query::parse(&self.query).text);
        let m = self.model.read(cx);
        match &item.kind {
            ItemKind::Applications => self.enter_applications(window, cx),
            ItemKind::Themes => self.enter_themes(window, cx),
            ItemKind::Theme(_) | ItemKind::Tone(_) => self.apply_theme(window, cx),
            ItemKind::Command(command) => self.run_command(*command, choice(), window, cx),
            ItemKind::Setting(entry) => {
                let compositor = m.compositor.clone();
                let launcher_client = m.launcher_client.clone();
                let tx = m.tx.carrying();
                let entry = *entry;
                let choice = choice();
                self.busy = true;
                self.error = None;
                launcher_client.launch_settings_from_search(entry, compositor, tx, choice);
                cx.notify();
            }
            ItemKind::Ask { .. } => self.ask_agent(self.ask_sends, window, cx),
            ItemKind::ProjectAction(_) => self.show_menu(window, cx),
            ItemKind::Thread { id, .. } => self.open_thread(id.clone(), window, cx),
            ItemKind::Project { id, primary, .. } => {
                if !m.agent.project().get(id).is_some_and(|p| p.primary == *primary) {
                    self.error = Some("This project changed. Choose it again.".into());
                    cx.notify();
                    return;
                }
                if !m.agent.can_open_project_panel() || !m.agent.can_open_from_launcher() {
                    self.error = Some("Projects are unavailable. Check the Agent’s surface.".into());
                    cx.notify();
                    return;
                }
                self.open_agent_action(ThreadAction::ProjectConversation(id.clone()), window, cx);
            }
            ItemKind::Window { address, .. } => {
                let address = address.clone();
                let compositor = m.compositor.clone();
                self.close(window, cx);
                compositor.focus_window(address);
            }
            ItemKind::Workspace(id) => {
                let id = *id;
                let compositor = m.compositor.clone();
                self.model.update(cx, |m, _| m.launcher_history.record(choice()));
                self.close(window, cx);
                compositor.focus_workspace(id);
            }
            ItemKind::AgentWorkspace(thread) => {
                let thread = thread.clone();
                let compositor = m.compositor.clone();
                self.close(window, cx);
                compositor.show_agent_workspace(thread);
            }
            ItemKind::Offer(offer) => self.open_software(SoftwareLink::App(offer.name.clone()), cx),
            ItemKind::MoreApps => self.open_software(SoftwareLink::Discover, cx),
            ItemKind::DesktopAction { app, action } => self.launch_action(app.clone(), action.clone(), cx),
            ItemKind::App(app) => {
                if let Some(client) = m.recent_window(app) {
                    let address = client.address.clone();
                    let compositor = m.compositor.clone();
                    self.model.update(cx, |m, _| m.launcher_history.record(choice()));
                    self.close(window, cx);
                    compositor.focus_window(address);
                } else {
                    self.launch(SearchLaunch::App(app.path.clone()), cx);
                }
            }
        }
    }

    pub(super) fn open_thread(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_choose(cx) {
            return;
        }
        let agent = &self.model.read(cx).agent;
        if !agent.can_open_from_launcher() || !agent.state().connected() {
            self.error = Some("Threads are unavailable. Check the Agent’s surface.".into());
            cx.notify();
            return;
        }
        self.open_agent_action(ThreadAction::Open(id), window, cx);
    }

    pub(in crate::launcher) fn satisfied(&self, command: Command) -> Option<&'static str> {
        if !command.is_control() {
            return None;
        }
        let text = Query::parse(&self.query)
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        command.satisfied(&text)
    }

    pub(in crate::launcher) fn command_unavailable(&self, command: Command, cx: &gpui::App) -> Option<&'static str> {
        let requests = &self.model.read(cx).quick_requests;
        if command.is_control() && (requests.reading() || requests.pending().is_some()) {
            return Some(crate::launcher::CHECKING_DEVICES);
        }
        if self.satisfied(command).is_some() {
            return Some("Already set. No change needed.");
        }
        None
    }

    fn run_command(&mut self, command: Command, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        if let Command::Power(act @ (PowerAct::Restart | PowerAct::Off)) = command
            && self.confirming != Some(act)
        {
            log::info!(
                "SHELL launcher confirming={}",
                crowbar_protocol::launcher::power_word(act)
            );
            self.confirming = Some(act);
            self.navigated = true;
            self.results_revision += 1;
            cx.notify();
            return;
        }
        self.confirming = None;
        let model = self.model.read(cx);
        if let Some(event) = command.surface() {
            let tx = model.tx.clone();
            self.model.update(cx, |m, _| m.launcher_history.record(choice));
            self.close(window, cx);
            let _ = tx.send(event);
            return;
        }
        if let Some(reason) = self.command_unavailable(command, cx) {
            self.error = Some(reason.into());
            cx.notify();
            return;
        }
        match command {
            Command::AgentActivity(revision) => {
                if model.agent.mark_revision() != revision {
                    self.error = Some("Activity changed. Choose it again.".into());
                    cx.notify();
                    return;
                }
                let opened = crate::drawer::open_activity_from_launcher(&self.model, revision, window, cx);
                self.finish_agent_action(opened, None, window, cx);
            }
            Command::Scale | Command::TextSize => self.show_menu(window, cx),
            Command::Updates => self.launch(SearchLaunch::Software(SoftwareLink::Updates), cx),
            Command::Yolo(on) => {
                if model.agent.state().yolo_mode() != on {
                    self.error = Some("YOLO mode changed. Choose it again.".into());
                    cx.notify();
                    return;
                }
                let tx = model.tx.clone();
                self.model.update(cx, |m, _| m.launcher_history.record(choice));
                self.close(window, cx);
                let _ = tx.send(Event::YoloSwitch(on));
            }
            Command::Power(act) => {
                let client = model.launcher_client.clone();
                self.close(window, cx);
                log::info!("SHELL launcher power={}", crowbar_protocol::launcher::power_word(act));
                let task = cx
                    .background_executor()
                    .spawn(async move { client.power_action(act).map(|()| None) });
                self.command_result(choice, true, task, window, cx);
            }
            Command::Lock | Command::Screensaver => {
                let client = model.compositor.clone();
                let task = cx.background_executor().spawn(async move {
                    client
                        .adapter()
                        .and_then(|compositor| {
                            if command == Command::Screensaver {
                                compositor.start_screensaver()
                            } else {
                                compositor.lock(true)
                            }
                        })
                        .map(|()| None)
                        .map_err(|e| e.to_string())
                });
                self.command_result(choice, false, task, window, cx);
            }
            Command::Placement | Command::AppPlacement => {
                let Some(target) = model
                    .snapshot
                    .clients
                    .iter()
                    .find(|c| c.placement == crate::compositor::PlacementTarget::Focused)
                else {
                    self.error = Some("Focus a floating or snapped window first.".into());
                    cx.notify();
                    return;
                };
                let app_id = (command == Command::AppPlacement).then(|| target.class.clone());
                self.capture_placement(target.address.clone(), app_id, choice, window, cx);
            }
            Command::Wallpaper => {
                let client = model.launcher_client.clone();
                let task = cx
                    .background_executor()
                    .spawn(async move { client.cycle_background().map_err(|e| e.to_string()) });
                self.command_result(choice, false, task, window, cx);
            }
            _ => match command.change(&model.quick_status) {
                Ok(change) => self.make_change(change, choice, window, cx),
                Err(error) => {
                    self.error = Some(error.into());
                    cx.notify();
                }
            },
        }
    }

    pub(super) fn capture_placement(
        &mut self,
        address: String,
        app_id: Option<String>,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.model.read(cx).launcher_client.clone();
        let task = cx.background_executor().spawn(async move {
            client
                .capture_window_placement(address, app_id)
                .map(|()| None)
                .map_err(|error| error.to_string())
        });
        self.command_result(choice, false, task, window, cx);
    }

    pub(in crate::launcher) fn set_scale(
        &mut self,
        output: String,
        scale_120: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .selected_item()
            .filter(|item| matches!(item.kind, ItemKind::Command(Command::Scale)))
        else {
            return;
        };
        if let Some(reason) = self.command_unavailable(Command::Scale, cx) {
            self.error = Some(reason.into());
            cx.notify();
            return;
        }
        let choice = Choice::new(&item.id, Query::parse(&self.query).text);
        self.make_change(Change::DisplayScale { output, scale_120 }, choice, window, cx);
    }

    pub(in crate::launcher) fn set_text_size(&mut self, size: TextSize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .selected_item()
            .filter(|item| matches!(item.kind, ItemKind::Command(Command::TextSize)))
        else {
            return;
        };
        if let Some(reason) = self.command_unavailable(Command::TextSize, cx) {
            self.error = Some(reason.into());
            cx.notify();
            return;
        }
        if size == quick_settings::text_size(self.model.read(cx)) {
            self.error = Some("Already set. No change needed.".into());
            cx.notify();
            return;
        }
        let choice = Choice::new(&item.id, Query::parse(&self.query).text);
        self.make_change(Change::TextSize(size), choice, window, cx);
    }

    fn make_change(&mut self, change: Change, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let reply = quick_settings::change(&self.model, change, cx);
        self.command_result(
            choice,
            false,
            async move {
                reply
                    .recv()
                    .await
                    .map_err(|_| "The device did not respond.".to_owned())?
                    .map(|()| None)
            },
            window,
            cx,
        );
    }

    fn command_result(
        &mut self,
        choice: Choice,
        closed: bool,
        result: impl Future<Output = Result<Option<String>, String>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.session;
        let origin = closed.then(|| {
            let snapshot = &self.model.read(cx).snapshot;
            (
                snapshot.active.address.clone(),
                snapshot.workspace,
                snapshot.visiting.clone(),
            )
        });
        self.busy = !closed;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, w, cx| {
                if result.is_ok() {
                    this.model.update(cx, |m, _| m.launcher_history.record(choice));
                }
                if this.session != session {
                    return;
                }
                this.busy = false;
                match result {
                    Ok(None) if !closed => this.close(w, cx),
                    Ok(None) => {}
                    Ok(Some(notice)) => {
                        this.error = Some(notice);
                        cx.notify();
                    }
                    Err(message) => {
                        if let Some((address, workspace, visit)) = origin {
                            let model = this.model.read(cx);
                            if model.active_popover.is_some()
                                || model.snapshot.locked
                                || model.lock.is_some()
                                || model.snapshot.active.address != address
                                || model.snapshot.workspace != workspace
                                || model.snapshot.visiting != visit
                            {
                                return;
                            }
                            let Some(handle) = model.launcher_window.and_then(|w| w.downcast::<Launcher>()) else {
                                return;
                            };
                            this.model
                                .update(cx, |m, _| m.active_popover = Some(ActivePopover::new(handle)));
                            w.set_layer_mapped(true);
                            w.focus(&this.input.focus_handle(cx), cx);
                        }
                        this.error = Some(format!("Command failed. {message}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
