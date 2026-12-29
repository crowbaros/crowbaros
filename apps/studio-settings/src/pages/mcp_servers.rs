// SPDX-License-Identifier: MIT

mod backend;
mod editor;
mod import;
mod view;

use super::{PageId, SettingsPage, common::tab_focus};
use crate::{Settings, async_state::AsyncState, theme::Palette};
pub(crate) use backend::{Backend, request};
use crowbar_protocol::lever::{
    ClientRequest, MAX_MCP_SERVERS, McpChange, McpKeyStatus, McpSnapshot, Reply, SharedMcpServer,
};
use editor::Editor;
use gpui::{Context, Div, FocusHandle, Window};
use import::Import;

const UNEXPECTED: &str = "Lever could not show the MCP servers. Check its version and try again.";

struct Row {
    id: String,
    power: FocusHandle,
    check: FocusHandle,
    edit: FocusHandle,
    remove: FocusHandle,
}

impl Row {
    fn focused(&self, window: &Window) -> bool {
        [&self.power, &self.check, &self.edit, &self.remove]
            .iter()
            .any(|handle| handle.is_focused(window))
    }
}

pub(crate) struct McpPage {
    backend: Backend,
    state: AsyncState<McpSnapshot>,
    rows: Vec<Row>,
    editor: Option<Editor>,
    preview: Option<Import>,
    removing: Option<SharedMcpServer>,
    add: FocusHandle,
    import: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    origin: Option<FocusHandle>,
    return_to_list: bool,
}

fn list(backend: &Backend) -> Result<McpSnapshot, String> {
    match backend(&ClientRequest::McpServers)? {
        Reply::McpServers(snapshot) => Ok(snapshot),
        _ => Err(UNEXPECTED.into()),
    }
}

impl McpPage {
    pub(crate) fn new(backend: Backend, cx: &mut Context<Settings>) -> Self {
        Self {
            backend,
            state: AsyncState::new(),
            rows: Vec::new(),
            editor: None,
            preview: None,
            removing: None,
            add: tab_focus(cx),
            import: tab_focus(cx),
            cancel: tab_focus(cx),
            confirm: tab_focus(cx),
            origin: None,
            return_to_list: false,
        }
    }

    fn check(&mut self, server: SharedMcpServer, cx: &mut Context<Settings>) {
        let name = server.setup.name.clone();
        if !self.state.begin_mutation(format!("Checking {name}…")) {
            return;
        }
        let backend = self.backend.clone();
        let request = ClientRequest::CheckMcpServer {
            server: Box::new(server.clone()),
        };
        let task = cx.background_executor().spawn(async move {
            let reply = backend(&request);
            (reply, list(&backend))
        });
        cx.spawn(async move |this, cx| {
            let (reply, snapshot) = task.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.pages.mcp_servers.state;
                state.busy = false;
                match snapshot {
                    Ok(snapshot) => state.sync_value(snapshot),
                    Err(error) => {
                        if matches!(reply, Ok(Reply::McpServerChecked { .. }))
                            && !server.setup.variables.is_empty()
                            && let Some(row) = state
                                .value_mut()
                                .and_then(|v| v.servers.iter_mut().find(|r| r.server == server))
                        {
                            row.key = McpKeyStatus::Set;
                        }
                        state.finish_load_failed(error);
                    }
                }
                match reply {
                    Ok(Reply::McpServerChecked { tools }) => {
                        let noun = if tools == 1 { "tool" } else { "tools" };
                        state.status = format!("{name} connected and listed {tools} {noun}.");
                    }
                    other => {
                        let reason = other.err().unwrap_or_else(|| UNEXPECTED.into());
                        state.finish_mutation_err(format!("{name} · {reason}"), "Check failed");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn preview(&mut self, cx: &mut Context<Settings>) {
        if !self.state.begin_mutation("Reading harness settings…") {
            return;
        }
        self.origin = Some(self.import.clone());
        let backend = self.backend.clone();
        let task = cx
            .background_executor()
            .spawn(async move { backend(&ClientRequest::PreviewMcpServers) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.mcp_servers;
                page.state.busy = false;
                page.state.status.clear();
                if this.page == PageId::McpServers {
                    match result {
                        Ok(Reply::McpPreview(preview)) => {
                            page.preview = Some(Import::new(preview, cx));
                            this.navigation.reveal = true;
                        }
                        other => page.state.finish_mutation_err(
                            other.err().unwrap_or_else(|| UNEXPECTED.into()),
                            "Could not preview servers",
                        ),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_selected(&mut self, cx: &mut Context<Settings>) {
        let (Some(preview), Some(snapshot)) = (&self.preview, self.state.value()) else {
            return;
        };
        match preview.selection(snapshot, cx) {
            Ok(selection) => self.apply_request(ClientRequest::ImportMcpServers(selection), cx),
            Err(reason) => {
                self.state.error = Some(reason.into());
                cx.notify();
            }
        }
    }
    fn apply(&mut self, change: McpChange, cx: &mut Context<Settings>) {
        self.apply_request(ClientRequest::ChangeMcpServers(Box::new(change)), cx);
    }

    fn apply_request(&mut self, request: ClientRequest, cx: &mut Context<Settings>) {
        if !self.state.begin_mutation("Saving MCP servers…") {
            return;
        }
        let backend = self.backend.clone();
        let task = cx.background_executor().spawn(async move {
            match backend(&request)? {
                Reply::Ok => Ok(list(&backend)),
                _ => Err(String::from(UNEXPECTED)),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.mcp_servers;
                match result {
                    Ok(snapshot) => {
                        page.return_to_list = page.close_form();
                        match snapshot {
                            Ok(snapshot) => page
                                .state
                                .finish_mutation_ok(snapshot, "Saved. Changes apply when a thread next starts."),
                            Err(error) => {
                                page.state.busy = false;
                                page.state.finish_load_failed(format!("Saved. {error}"));
                            }
                        }
                    }
                    Err(error) => page
                        .state
                        .finish_mutation_err(error, "Refresh to check the saved settings."),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_form(&mut self) -> bool {
        let closed = self.editor.take().is_some() || self.removing.take().is_some() || self.preview.take().is_some();
        if closed {
            self.state.error = None;
            self.state.status.clear();
        }
        closed
    }

    fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let origin = self.origin.take().filter(|handle| {
            (self.rows.len() < MAX_MCP_SERVERS && *handle == self.import)
                || self.rows.iter().any(|row| row.edit == *handle || row.remove == *handle)
        });
        window.focus(origin.as_ref().unwrap_or_else(|| self.first_control()), cx);
    }

    fn first_control(&self) -> &FocusHandle {
        if self.rows.len() == MAX_MCP_SERVERS {
            &self.rows[0].power
        } else {
            &self.add
        }
    }
}

impl SettingsPage for McpPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.refresh(cx);
    }

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.close_form();
        self.return_to_list = false;
        self.origin = None;
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.can_refresh() || !self.state.begin_refresh() {
            return false;
        }
        let backend = self.backend.clone();
        let task = cx.background_executor().spawn(async move { list(&backend) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.mcp_servers;
                match result {
                    Ok(snapshot) => {
                        log::info!("STUDIO event=mcp-servers-loaded count={}", snapshot.servers.len());
                        page.state.finish_ready(snapshot);
                    }
                    Err(error) => {
                        log::info!("STUDIO event=mcp-servers-loaded unavailable");
                        page.state.finish_load_failed(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn can_refresh(&self) -> bool {
        self.editor.is_none() && self.removing.is_none() && self.preview.is_none() && self.state.can_refresh()
    }

    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn footer_status(&self) -> String {
        if self.state.is_loading() {
            "Reading MCP servers…".into()
        } else if !self.state.status.is_empty() {
            self.state.status.clone()
        } else if self.editor.is_some() || self.removing.is_some() || self.preview.is_some() {
            "Esc to cancel".into()
        } else if self.state.value().is_none() {
            "MCP servers unavailable".into()
        } else {
            "Changes apply when a thread next starts.".into()
        }
    }

    fn error(&self) -> Option<String> {
        self.state.error().map(str::to_owned)
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.state.busy {
            return self.editor.is_some() || self.removing.is_some() || self.preview.is_some();
        }
        if !self.close_form() {
            return false;
        }
        self.focus_list(window, cx);
        cx.notify();
        true
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        if let Some(preview) = &mut self.preview {
            preview.prepare(p, self.state.busy, &self.cancel, window, cx);
            return;
        }
        if let Some(editor) = &self.editor {
            for input in editor.fields() {
                input.update(cx, |field, _| {
                    field.set_palette(p);
                    field.set_disabled(self.state.busy);
                });
            }
            return;
        }
        if let Some(snapshot) = self.state.value() {
            if self
                .rows
                .iter()
                .map(|row| &row.id)
                .eq(snapshot.servers.iter().map(|item| &item.server.id))
            {
                if std::mem::take(&mut self.return_to_list) {
                    self.focus_list(window, cx);
                }
                return;
            }
            let mut previous = std::mem::take(&mut self.rows);
            self.rows = snapshot
                .servers
                .iter()
                .map(|item| {
                    let id = &item.server.id;
                    match previous.iter().position(|row| &row.id == id) {
                        Some(pos) => previous.swap_remove(pos),
                        None => Row {
                            id: id.clone(),
                            power: tab_focus(cx),
                            check: tab_focus(cx),
                            edit: tab_focus(cx),
                            remove: tab_focus(cx),
                        },
                    }
                })
                .collect();
            if std::mem::take(&mut self.return_to_list)
                || previous.iter().any(|row| row.focused(window))
                || (self.rows.len() == MAX_MCP_SERVERS
                    && (self.add.is_focused(window) || self.import.is_focused(window)))
            {
                self.focus_list(window, cx);
            }
        }
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.editor.is_some() || self.removing.is_some() || self.preview.is_some() {
            window.focus(&self.cancel, cx);
        } else if self.state.value().is_some() {
            window.focus(self.first_control(), cx);
        }
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        self.content(p, window, cx)
    }
}
