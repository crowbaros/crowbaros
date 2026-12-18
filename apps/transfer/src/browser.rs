// SPDX-License-Identifier: MIT

mod qr;
mod view;

#[cfg(test)]
mod tests;

use crowbar_protocol::transfer::{
    BrowserDropStatus, BrowserInterface, BrowserSession, Event, Reply, Request, StagedFile, exchange,
};
use crowbar_ui::{FocusPool, UiPalette};
use gpui::{ClipboardItem, Context, PathPromptOptions};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Action {
    Interface(IpAddr),
    Refresh,
    Start,
    Stop,
    Copy,
    Add,
    Remove(String),
}

struct Owner {
    session: Arc<BrowserSession>,
    code: qr::Code,
}

impl Owner {
    fn start(address: IpAddr) -> Result<Self, String> {
        let session = BrowserSession::start(address).map_err(|e| e.to_string())?;
        let code = qr::Code::encode(session.url())?;
        Ok(Self {
            session: Arc::new(session),
            code,
        })
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.session.disconnect();
    }
}

struct Upload {
    name: String,
    received: u64,
    total: u64,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Operation {
    #[default]
    Idle,
    Starting,
    Editing,
    Stopping,
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) palette: UiPalette,
    controls: FocusPool<Action>,
    connected: bool,
    revision: u64,
    error: Option<String>,
    notice: Option<String>,
    interfaces: Vec<BrowserInterface>,
    selected: Option<IpAddr>,
    owner: Option<Owner>,
    status: BrowserDropStatus,
    staged: Vec<StagedFile>,
    uploads: BTreeMap<String, Upload>,
    operation: Operation,
}

impl Panel {
    pub(super) fn new(palette: UiPalette) -> Self {
        Self {
            palette,
            ..Default::default()
        }
    }

    pub(super) fn active(&self) -> bool {
        self.status.active
    }

    pub(super) fn offline(&mut self) {
        self.revision += 1;
        self.connected = false;
        self.interfaces(Vec::new());
        self.disconnected();
    }

    fn prune_handles(&mut self) {
        self.controls.retain(|action| match action {
            Action::Interface(address) => self.interfaces.iter().any(|item| item.address == *address),
            Action::Remove(id) => self.staged.iter().any(|file| &file.id == id),
            _ => true,
        });
    }

    fn interfaces(&mut self, interfaces: Vec<BrowserInterface>) {
        if !interfaces.iter().any(|item| Some(item.address) == self.selected) {
            self.selected = interfaces.first().map(|item| item.address);
        }
        self.interfaces = interfaces;
    }

    fn busy(&self) -> bool {
        self.operation != Operation::Idle
    }

    pub(super) fn snapshot(&mut self, status: BrowserDropStatus) {
        self.connected = true;
        if self.owner.is_none() && self.operation != Operation::Starting {
            self.status(status);
        }
    }

    fn disconnected(&mut self) {
        self.status(BrowserDropStatus::default());
    }

    fn status(&mut self, status: BrowserDropStatus) {
        self.status = status;
        if !status.active {
            self.notice = None;
            self.owner = None;
            self.staged.clear();
            self.uploads.clear();
            self.operation = Operation::Idle;
        }
    }

    pub(super) fn event(&mut self, event: &Event) {
        match event {
            Event::BrowserDropChanged { status } => self.status(*status),
            Event::BrowserProgress {
                id,
                name,
                received,
                total,
            } if self.status.active => {
                self.uploads.insert(
                    id.clone(),
                    Upload {
                        name: name.clone(),
                        received: *received,
                        total: *total,
                    },
                );
            }
            Event::TransferCompleted { transfer } => {
                self.uploads.remove(&transfer.id);
            }
            Event::TransferFailed { id, .. } | Event::TransferCancelled { id } => {
                self.uploads.remove(id);
            }
            _ => {}
        }
    }

    fn same_owner(&self, session: &Arc<BrowserSession>) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(&owner.session, session))
    }

    fn editing(&self, session: &Arc<BrowserSession>) -> bool {
        self.operation == Operation::Editing && self.same_owner(session)
    }

    fn stop(&mut self) -> Option<Arc<BrowserSession>> {
        let owner = self.owner.as_ref()?;
        if self.operation == Operation::Stopping {
            return None;
        }
        self.operation = Operation::Stopping;
        Some(Arc::clone(&owner.session))
    }

    fn add(&mut self, files: Vec<StagedFile>) {
        self.staged.extend(files);
        self.status.staged_count = self.staged.len();
    }

    fn remove(&mut self, id: &str) {
        self.staged.retain(|file| file.id != id);
        self.status.staged_count = self.staged.len();
    }
}

impl Panel {
    fn browser_action(&mut self, action: Action, cx: &mut Context<Self>) {
        self.error = None;
        self.notice = None;
        match action {
            Action::Interface(address) if !self.busy() && !self.status.active => {
                self.selected = Some(address);
            }
            Action::Refresh => self.refresh_interfaces(cx),
            Action::Start => {
                let Some(address) = self.selected else { return };
                if !self.connected || self.busy() || self.status.active {
                    return;
                }
                self.operation = Operation::Starting;
                let job = cx.background_executor().spawn(async move { Owner::start(address) });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |panel, cx| {
                        if panel.operation != Operation::Starting {
                            return;
                        }
                        panel.operation = Operation::Idle;
                        match result {
                            Ok(owner) => {
                                panel.owner = Some(owner);
                                panel.status.active = true;
                            }
                            Err(message) => {
                                panel.error = Some(message);
                                panel.refresh_interfaces(cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Action::Stop => {
                let Some(session) = self.stop() else { return };
                let job = cx.background_executor().spawn(async move {
                    let result = session.stop();
                    (session, result)
                });
                cx.spawn(async move |this, cx| {
                    let (session, result) = job.await;
                    let _ = this.update(cx, |panel, cx| {
                        if panel.same_owner(&session) {
                            panel.disconnected();
                            if let Err(error) = result {
                                panel.error = Some(error.to_string());
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Action::Copy => {
                if let Some(owner) = &self.owner {
                    cx.write_to_clipboard(ClipboardItem::new_string(owner.session.url().0.clone()));
                    self.notice = Some("Private link copied".into());
                }
            }
            Action::Add if !self.busy() => self.choose_staged(cx),
            Action::Remove(id) if !self.busy() => self.remove_staged(id, cx),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn refresh_interfaces(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        let revision = self.revision;
        let job = cx
            .background_executor()
            .spawn(async { exchange(&Request::BrowserInterfaces) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                if revision != panel.revision {
                    return;
                }
                match result {
                    Ok(Reply::BrowserInterfaces { interfaces }) => panel.interfaces(interfaces),
                    Ok(Reply::Error { message }) => panel.error = Some(message),
                    Err(error) => panel.error = Some(error.to_string()),
                    Ok(_) => panel.error = Some("Could not list network interfaces.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_staged(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = &self.owner else { return };
        let session = Arc::clone(&owner.session);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Share files with this browser session".into()),
        });
        self.operation = Operation::Editing;
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(paths)) => Ok(paths.unwrap_or_default()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("The file picker closed.".into()),
            };
            let _ = this.update(cx, |panel, cx| {
                if !panel.editing(&session) {
                    return;
                }
                panel.operation = Operation::Idle;
                match result {
                    Ok(paths) if !paths.is_empty() => panel.stage_paths(paths, cx),
                    Ok(_) => {}
                    Err(message) => panel.error = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stage_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(owner) = &self.owner else { return };
        let session = Arc::clone(&owner.session);
        self.error = None;
        self.notice = None;
        self.operation = Operation::Editing;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let mut added = Vec::new();
            let mut failed = None;
            for path in paths {
                let Some(name) = path.to_str() else {
                    failed = Some("Only UTF-8 file names can be shared.".into());
                    break;
                };
                match session.stage(name.to_owned()) {
                    Ok(file) => added.push(file),
                    Err(error) => {
                        failed = Some(error.to_string());
                        break;
                    }
                }
            }
            (session, added, failed)
        });
        cx.spawn(async move |this, cx| {
            let (session, files, failed) = job.await;
            let _ = this.update(cx, |panel, cx| {
                if panel.editing(&session) {
                    panel.operation = Operation::Idle;
                    panel.add(files);
                    panel.error = failed;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn remove_staged(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(owner) = &self.owner else { return };
        let session = Arc::clone(&owner.session);
        self.operation = Operation::Editing;
        let job = cx.background_executor().spawn(async move {
            let result = session.unstage(id.clone());
            (session, id, result)
        });
        cx.spawn(async move |this, cx| {
            let (session, id, result) = job.await;
            let _ = this.update(cx, |panel, cx| {
                if panel.editing(&session) {
                    panel.operation = Operation::Idle;
                    match result {
                        Ok(()) => panel.remove(&id),
                        Err(error) => panel.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
