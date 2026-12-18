// SPDX-License-Identifier: MIT

mod qr;
mod view;

#[cfg(test)]
mod tests;

use super::TransferApp;
use crowbar_protocol::transfer::{
    BrowserDropStatus, BrowserInterface, BrowserSession, Event, Reply, Request, StagedFile, exchange,
};
use gpui::{ClipboardItem, Context, PathPromptOptions};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Action {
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
    interfaces: Vec<BrowserInterface>,
    selected: Option<IpAddr>,
    owner: Option<Owner>,
    status: BrowserDropStatus,
    staged: Vec<StagedFile>,
    uploads: BTreeMap<String, Upload>,
    operation: Operation,
}

impl Panel {
    pub(super) fn interfaces(&mut self, interfaces: Vec<BrowserInterface>) {
        if !interfaces.iter().any(|item| Some(item.address) == self.selected) {
            self.selected = interfaces.first().map(|item| item.address);
        }
        self.interfaces = interfaces;
    }

    fn busy(&self) -> bool {
        self.operation != Operation::Idle
    }

    pub(super) fn snapshot(&mut self, status: BrowserDropStatus) {
        if self.owner.is_none() && self.operation != Operation::Starting {
            self.status(status);
        }
    }

    pub(super) fn disconnected(&mut self) {
        self.status(BrowserDropStatus::default());
    }

    fn status(&mut self, status: BrowserDropStatus) {
        self.status = status;
        if !status.active {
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

impl TransferApp {
    pub(super) fn browser_action(&mut self, action: Action, cx: &mut Context<Self>) {
        self.model.error = None;
        self.model.notice = None;
        match action {
            Action::Interface(address) if !self.browser.busy() && !self.browser.status.active => {
                self.browser.selected = Some(address);
            }
            Action::Refresh => self.refresh_interfaces(cx),
            Action::Start => {
                let Some(address) = self.browser.selected else { return };
                if self.browser.busy() || self.browser.status.active {
                    return;
                }
                self.browser.operation = Operation::Starting;
                let job = cx.background_executor().spawn(async move { Owner::start(address) });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |app, cx| {
                        if app.browser.operation != Operation::Starting {
                            return;
                        }
                        app.browser.operation = Operation::Idle;
                        match result {
                            Ok(owner) => {
                                app.browser.owner = Some(owner);
                                app.browser.status.active = true;
                            }
                            Err(message) => {
                                app.model.error = Some(message);
                                app.refresh_interfaces(cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Action::Stop => {
                let Some(session) = self.browser.stop() else { return };
                let job = cx.background_executor().spawn(async move {
                    let result = session.stop();
                    (session, result)
                });
                cx.spawn(async move |this, cx| {
                    let (session, result) = job.await;
                    let _ = this.update(cx, |app, cx| {
                        if app.browser.same_owner(&session) {
                            app.browser.disconnected();
                            if let Err(error) = result {
                                app.model.error = Some(error.to_string());
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Action::Copy => {
                if let Some(owner) = &self.browser.owner {
                    cx.write_to_clipboard(ClipboardItem::new_string(owner.session.url().0.clone()));
                    self.model.notice = Some("Private link copied".into());
                }
            }
            Action::Add if !self.browser.busy() => self.choose_staged(cx),
            Action::Remove(id) if !self.browser.busy() => self.remove_staged(id, cx),
            _ => {}
        }
        cx.notify();
    }

    fn refresh_interfaces(&self, cx: &mut Context<Self>) {
        let job = cx
            .background_executor()
            .spawn(async { exchange(&Request::BrowserInterfaces) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Reply::BrowserInterfaces { interfaces }) => app.browser.interfaces(interfaces),
                    Ok(Reply::Error { message }) => app.model.error = Some(message),
                    Err(error) => app.model.error = Some(error.to_string()),
                    Ok(_) => app.model.error = Some("Could not list network interfaces.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_staged(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = &self.browser.owner else { return };
        let session = Arc::clone(&owner.session);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Share files with this browser session".into()),
        });
        self.browser.operation = Operation::Editing;
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(paths)) => Ok(paths.unwrap_or_default()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("The file picker closed.".into()),
            };
            let _ = this.update(cx, |app, cx| {
                if !app.browser.editing(&session) {
                    return;
                }
                app.browser.operation = Operation::Idle;
                match result {
                    Ok(paths) if !paths.is_empty() => app.stage_paths(paths, cx),
                    Ok(_) => {}
                    Err(message) => app.model.error = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stage_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(owner) = &self.browser.owner else { return };
        let session = Arc::clone(&owner.session);
        self.browser.operation = Operation::Editing;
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
            let _ = this.update(cx, |app, cx| {
                if app.browser.editing(&session) {
                    app.browser.operation = Operation::Idle;
                    app.browser.add(files);
                    app.model.error = failed;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn remove_staged(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(owner) = &self.browser.owner else { return };
        let session = Arc::clone(&owner.session);
        self.browser.operation = Operation::Editing;
        let job = cx.background_executor().spawn(async move {
            let result = session.unstage(id.clone());
            (session, id, result)
        });
        cx.spawn(async move |this, cx| {
            let (session, id, result) = job.await;
            let _ = this.update(cx, |app, cx| {
                if app.browser.editing(&session) {
                    app.browser.operation = Operation::Idle;
                    match result {
                        Ok(()) => app.browser.remove(&id),
                        Err(error) => app.model.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
