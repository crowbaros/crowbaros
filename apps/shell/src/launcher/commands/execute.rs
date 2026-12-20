// SPDX-License-Identifier: MIT

use super::{Command, ItemKind, PowerAct};
use crate::{
    chrome::Bar,
    compositor::Kind,
    events::Event,
    launcher::{ActivePopover, Choice, Launcher, Popover, Query},
    quick_settings,
    quick_status::Change,
};
use gpui::{Context, Focusable, Window};

impl Command {
    pub(in crate::launcher) fn is_control(self) -> bool {
        matches!(
            self,
            Self::Volume(_)
                | Self::Microphone(_)
                | Self::Wifi(_)
                | Self::Bluetooth(_)
                | Self::Transfer(_)
                | Self::Scale
        )
    }

    fn surface(self) -> Option<Event> {
        match self {
            Self::Screenshot => Some(Event::Screenshot),
            Self::Characters => Some(Event::Picker(Kind::Characters)),
            Self::Clipboard => Some(Event::Picker(Kind::History)),
            Self::QuickThemes => Some(Event::ThemeSwitcher),
            _ => None,
        }
    }
}

impl Launcher {
    pub(in crate::launcher) fn read_devices(&mut self, cx: &mut Context<Self>) {
        if !self.model.read(cx).launcher_client.is_configured() {
            return;
        }
        let session = self.session;
        let reply = quick_settings::read_devices(&self.model, cx);
        cx.spawn(async move |this, cx| {
            let ready = matches!(reply.recv().await, Ok(Ok(())));
            let _ = this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                this.devices_failed = !ready;
                if ready {
                    log::info!("SHELL launcher devices=ready");
                }
                this.set_apps(this.model.read(cx).apps.clone(), cx);
                cx.notify();
            });
        })
        .detach();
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
            return Some("Checking devices. Try again in a moment.");
        }
        if self.satisfied(command).is_some() {
            return Some("Already set. No change needed.");
        }
        None
    }

    pub(in crate::launcher) fn run_command(
        &mut self,
        command: Command,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            Command::Scale => self.show_menu(window, cx),
            Command::Yolo(on) => {
                if model.agent.state().yolo_mode() != on {
                    self.error = Some("YOLO mode changed. Choose it again.".into());
                    cx.notify();
                    return;
                }
                self.model.update(cx, |m, _| m.launcher_history.record(choice));
                self.close(window, cx);
                crate::yolo::press_switch(self.model.clone(), Bar::shield_center, cx);
            }
            Command::Power(act) => {
                let client = model.launcher_client.clone();
                self.close(window, cx);
                log::info!("SHELL launcher power={}", crowbar_protocol::launcher::power_word(act));
                let task = cx.background_executor().spawn(async move { client.power_action(act) });
                self.command_result(choice, true, task, window, cx);
            }
            Command::Lock => {
                let client = model.compositor.clone();
                let task = cx.background_executor().spawn(async move {
                    client
                        .adapter()
                        .and_then(|compositor| compositor.lock(true))
                        .map_err(|e| e.to_string())
                });
                self.command_result(choice, false, task, window, cx);
            }
            Command::Wallpaper => {
                let client = model.launcher_client.clone();
                let task = cx
                    .background_executor()
                    .spawn(async move { client.cycle_background().map(drop).map_err(|e| e.to_string()) });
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
            },
            window,
            cx,
        );
    }

    fn command_result(
        &mut self,
        choice: Choice,
        closed: bool,
        result: impl Future<Output = Result<(), String>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.session;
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
                    Ok(()) if !closed => this.close(w, cx),
                    Ok(()) => {}
                    Err(message) => {
                        if closed {
                            let model = this.model.read(cx);
                            if model.active_popover.is_some() || model.snapshot.locked || model.lock.is_some() {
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
