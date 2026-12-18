// SPDX-License-Identifier: MIT

use crate::{
    TransferApp,
    model::{SendDraft, unix_now},
};
use crowbar_actions::transfer::{TransferSetArgs, send, set};
use crowbar_protocol::transfer::{self, Event, Peer, Reply, Request, TransferConfig, TransferStatus};
use gpui::{Context, Task};
use std::time::Duration;

pub(super) enum Command {
    Decision(Request),
    Set(TransferSetArgs),
    Send(SendDraft),
}

impl Command {
    fn execute(&self) -> Result<Reply, String> {
        match self {
            Self::Decision(request) => exchange(request),
            Self::Set(args) => set(args)
                .map(|view| Reply::Config { config: view.value })
                .map_err(|error| error.message),
            Self::Send(draft) => send(&draft.args()?)
                .map(|sent| Reply::Sent { id: sent.id })
                .map_err(|error| error.message),
        }
    }
}

fn exchange(request: &Request) -> Result<Reply, String> {
    match transfer::exchange(request).map_err(|error| error.to_string())? {
        Reply::Error { message } => Err(message),
        reply => Ok(reply),
    }
}

struct Snapshot {
    status: TransferStatus,
    devices: Vec<Peer>,
}

fn snapshot() -> Result<Snapshot, String> {
    let Reply::Status { status } = exchange(&Request::Status)? else {
        return Err("Could not read transfer status.".into());
    };
    let Reply::Devices { devices } = exchange(&Request::Devices)? else {
        return Err("Could not refresh nearby devices.".into());
    };
    Ok(Snapshot { status, devices })
}

enum Update {
    Connected(Snapshot),
    Event(Event),
    Disconnected,
}

fn listen(tx: &async_channel::Sender<Update>) -> Result<(), String> {
    let events = transfer::subscribe().map_err(|error| error.to_string())?;
    tx.send_blocking(Update::Connected(snapshot()?))
        .map_err(|error| error.to_string())?;
    for event in events {
        let event = event.map_err(|error| error.to_string())?;
        tx.send_blocking(Update::Event(event))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Session {
    pub(super) connected: bool,
    pub(super) submitting: bool,
    refreshing: bool,
    generation: u64,
    revision: u64,
    _updates: Option<Task<()>>,
    _expiry: Option<Task<()>>,
}

impl TransferApp {
    pub(super) fn connect(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::bounded(32);
        std::thread::spawn(move || {
            while !tx.is_closed() {
                if let Err(reason) = listen(&tx) {
                    log::debug!("Transfer connection ended: {reason}");
                }
                if tx.send_blocking(Update::Disconnected).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        self.session._updates = Some(cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                if this.update(cx, |app, cx| app.receive(update, cx)).is_err() {
                    break;
                }
            }
        }));
        self.session._expiry = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update(cx, |app, cx| {
                        if app.model.expire_peers(unix_now()) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn receive(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Connected(snapshot) => {
                self.session.connected = true;
                if self.model.page == crate::Page::Browser {
                    self.browser.update(cx, crate::browser::Panel::refresh_interfaces);
                }
                self.model.error = None;
                self.apply_snapshot(snapshot, cx);
            }
            Update::Event(event) => {
                if matches!(
                    event,
                    Event::BrowserProgress { .. }
                        | Event::BrowserDropChanged { .. }
                        | Event::TransferCompleted { .. }
                        | Event::TransferFailed { .. }
                        | Event::TransferCancelled { .. }
                ) {
                    self.browser.update(cx, |panel, cx| {
                        panel.event(&event);
                        cx.notify();
                    });
                }
                let refresh = matches!(
                    event,
                    Event::TransferStarted { .. }
                        | Event::TransferCompleted { .. }
                        | Event::TransferCancelled { .. }
                        | Event::TransferFailed { .. }
                );
                if !matches!(event, Event::TransferProgress { .. } | Event::BrowserProgress { .. }) {
                    self.session.revision += 1;
                }
                let previous = self.model.pending.first().map(|record| record.id.clone());
                if let Event::ConfigChanged { config } = event {
                    self.synchronize(config, cx);
                } else {
                    self.model.apply_event(event);
                }
                self.review_changed(previous.as_deref());
                if refresh {
                    self.refresh(cx);
                }
            }
            Update::Disconnected => {
                if !self.session.connected {
                    return;
                }
                self.session.connected = false;
                self.session.generation += 1;
                self.session.refreshing = false;
                self.session.submitting = false;
                self.browser.update(cx, |panel, cx| {
                    panel.offline();
                    cx.notify();
                });
                self.model.disconnect();
                self.trust_pending = None;
            }
        }
        cx.notify();
    }

    fn review_changed(&mut self, previous: Option<&str>) {
        let next = self.model.pending.first().map(|item| item.id.as_str());
        if previous != next {
            self.trust_pending = None;
            self.reveal_review = next.is_some();
        }
    }

    fn synchronize(&mut self, config: TransferConfig, cx: &mut Context<Self>) {
        for (field, old, new) in [
            (&self.alias, &self.model.config.alias, &config.alias),
            (
                &self.download_dir,
                &self.model.config.download_dir,
                &config.download_dir,
            ),
        ] {
            if old != new && field.read(cx).text() == old {
                field.update(cx, |input, cx| input.set_text(new, cx));
            }
        }
        self.model.update_config(config);
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let status = snapshot.status;
        self.browser.update(cx, |panel, cx| {
            panel.snapshot(status.browser_drop);
            cx.notify();
        });
        let previous = self.model.pending.first().map(|record| record.id.clone());
        self.model.peers = snapshot.devices;
        self.synchronize(status.config, cx);
        self.model.expire_peers(unix_now());
        self.model.pending = status.pending;
        self.review_changed(previous.as_deref());
        self.model.recent = status.recent;
        self.model.outgoing = status.outgoing;
        let old = std::mem::replace(&mut self.model.active, status.active);
        for job in &mut self.model.active {
            if let Some(newer) = old
                .iter()
                .find(|prev| prev.id == job.id && prev.received > job.received)
            {
                job.received = newer.received;
                job.total = newer.total;
            }
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.session.refreshing || !self.session.connected {
            return;
        }
        self.session.refreshing = true;
        let generation = self.session.generation;
        let revision = self.session.revision;
        let task = cx.background_executor().spawn(async { snapshot() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                if app.session.generation != generation {
                    return;
                }
                app.session.refreshing = false;
                if app.session.revision != revision {
                    app.refresh(cx);
                    return;
                }
                match result {
                    Ok(snapshot) => app.apply_snapshot(snapshot, cx),
                    Err(error) => app.model.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn submit(&mut self, command: Result<Command, String>, cx: &mut Context<Self>) {
        if self.session.submitting || !self.session.connected {
            return;
        }
        let command = match command {
            Ok(command) => command,
            Err(error) => {
                self.model.error = Some(error);
                return;
            }
        };
        self.session.submitting = true;
        let generation = self.session.generation;
        let task = cx.background_executor().spawn(async move {
            let result = command.execute();
            (command, result)
        });
        cx.spawn(async move |this, cx| {
            let (command, result) = task.await;
            let _ = this.update(cx, |app, cx| {
                if app.session.generation != generation {
                    return;
                }
                app.session.submitting = false;
                app.session.revision += 1;
                match result {
                    Ok(Reply::Sent { .. }) => {
                        if let Command::Send(draft) = command {
                            app.model.selected_paths.retain(|path| !draft.paths.contains(path));
                            if app.model.snippet == draft.snippet {
                                app.model.snippet.clear();
                                app.snippet.update(cx, |input, cx| input.set_text("", cx));
                            }
                        }
                    }
                    Ok(Reply::Accepted { id } | Reply::Declined { id }) => {
                        let previous = app.model.pending.first().map(|record| record.id.clone());
                        app.model.pending.retain(|record| record.id != id);
                        app.review_changed(previous.as_deref());
                    }
                    Ok(Reply::Cancelled { id }) => app.model.active.retain(|item| item.id != id),
                    Ok(Reply::Config { .. }) => app.model.notice = Some("Transfer settings saved".into()),
                    Ok(_) => app.model.error = Some("Unexpected reply from the transfer service.".into()),
                    Err(error) => app.model.error = Some(error),
                }
                app.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::transfer::{TransferRecord, TrustedPeer};

    #[gpui::test]
    fn external_settings_preserve_unsaved_edits_and_disconnect_ends_the_review(cx: &mut gpui::TestAppContext) {
        cx.update(crowbar_ui::bootstrap_app);
        let (app, window) = cx.add_window_view(|w, cx| TransferApp::new(Vec::new(), w, cx));
        window.update(|_, cx| {
            app.update(cx, |app, cx| {
                let mut config = TransferConfig::with_defaults("Studio", "/downloads");
                config.discoverable = true;
                let pin = "ef".repeat(32);
                let peer = Peer {
                    alias: "Tablet".into(),
                    device_type: "mobile".into(),
                    model: "Tablet".into(),
                    address: "192.0.2.5".into(),
                    protocol: "https".into(),
                    port: 53317,
                    expires_at: 0,
                    trusted: false,
                    fingerprint: pin.clone(),
                };
                app.receive(
                    Update::Connected(Snapshot {
                        devices: vec![peer],
                        status: TransferStatus {
                            config: config.clone(),
                            ..Default::default()
                        },
                    }),
                    cx,
                );
                assert!(app.model.select_peer(&pin));
                assert_eq!(app.alias.read(cx).text(), "Studio");
                app.alias.update(cx, |input, cx| input.set_text("Draft", cx));
                config.download_dir = "/documents".into();
                config.alias = "Other".into();
                config.trusted_peers.push(TrustedPeer {
                    fingerprint: pin,
                    ..Default::default()
                });
                app.receive(Update::Event(Event::ConfigChanged { config: config.clone() }), cx);
                assert_eq!(app.alias.read(cx).text(), "Draft");
                assert_eq!(app.download_dir.read(cx).text(), "/documents");
                assert!(app.model.peers[0].trusted);
                config.discoverable = false;
                app.receive(Update::Event(Event::ConfigChanged { config }), cx);
                assert!(app.model.peers.is_empty());
                assert!(app.model.selected_peer.is_none());
                app.model.pending.push(TransferRecord {
                    id: "pending".into(),
                    verified: true,
                    ..Default::default()
                });
                app.trust_pending = Some("pending".into());
                app.receive(Update::Disconnected, cx);
                assert!(!app.session.connected);
                assert!(app.trust_pending.is_none());
                assert!(app.model.pending.is_empty());
                assert_eq!(app.alias.read(cx).text(), "Draft");
            });
        });
    }
}
