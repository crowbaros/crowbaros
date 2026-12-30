// SPDX-License-Identifier: MIT
use anyhow::{Context, Result};
use crowbar_ipc::shell_control;
use crowbar_protocol::launcher::ActivationToken;
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use super::{
    fulcrum::Compositor,
    protocol::{
        Adapter, Event, OutputsReply, PreviewFrame, Request, ShareKind, ShareScope, SharesGrantRequest, SharesSnapshot,
        Snapshot, YoloDuration,
    },
};
use crate::channel::{Receiver, Sender, channel};

enum WindowRequest {
    Follow(Option<String>),
    OpenPreview {
        number: u64,
        thread: String,
        window: String,
    },
    Area {
        number: u64,
        area: [u32; 4],
    },
    Frame {
        number: u64,
        reply: async_channel::Sender<PreviewFrame>,
    },
    ClosePreview(u64),
}

fn serve_windows(adapter: &dyn Adapter, requests: mpsc::Receiver<WindowRequest>) {
    let mut previews = std::collections::BTreeSet::new();
    for request in requests {
        match request {
            WindowRequest::Follow(address) => {
                if let Err(error) = adapter.follow_window(address.as_deref()) {
                    log::warn!("Following a window: {error}");
                }
            }
            WindowRequest::OpenPreview { number, thread, window } => {
                if adapter.open_workspace_preview(number, &thread, &window).is_ok() {
                    previews.insert(number);
                }
            }
            WindowRequest::Area { number, area } => {
                if previews.contains(&number) && adapter.workspace_preview_area(number, area).is_err() {
                    previews.remove(&number);
                }
            }
            WindowRequest::Frame { number, reply } => {
                if previews.contains(&number)
                    && let Ok(pixels) =
                        adapter.workspace_preview(number, WorkspacePreview::WIDTH, &|| !reply.is_closed())
                {
                    let _ = reply.try_send(pixels);
                }
            }
            WindowRequest::ClosePreview(number) => {
                previews.remove(&number);
                let _ = adapter.close_workspace_preview(number);
            }
        }
    }
}

pub(crate) struct WorkspacePreview {
    pub(crate) number: u64,
    requests: mpsc::Sender<WindowRequest>,
    area: Option<[u32; 4]>,
    pending: Option<Receiver<PreviewFrame>>,
}

impl WorkspacePreview {
    pub(crate) const WIDTH: u32 = 192;
    pub(crate) const HEIGHT: u32 = 120;

    pub(crate) fn locate(&mut self, area: [u32; 4]) {
        if self.area != Some(area) {
            self.area = Some(area);
            let _ = self.requests.send(WindowRequest::Area {
                number: self.number,
                area,
            });
        }
    }

    pub(crate) fn frame(&mut self) -> Receiver<PreviewFrame> {
        self.cancel_frame();
        let (reply, receive) = async_channel::bounded(1);
        self.pending = Some(receive.clone());
        let _ = self.requests.send(WindowRequest::Frame {
            number: self.number,
            reply,
        });
        receive
    }

    pub(crate) fn cancel_frame(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.close();
        }
    }
}

impl Drop for WorkspacePreview {
    fn drop(&mut self) {
        self.cancel_frame();
        let _ = self.requests.send(WindowRequest::ClosePreview(self.number));
    }
}

enum Keyboard {
    FocusAgent(bool),
    Ready(Sender<()>),
}

pub(crate) enum WorkspaceOutcome {
    Applied,
    Changed,
    Unavailable,
    Failed,
}

/// Picks the adapter for the compositor the shell runs under.
///
/// A control channel means the CrowbarOS compositor started the shell. With
/// no control channel, or one that is unusable, there is no adapter.
pub(super) fn adapter_for(
    control_descriptor: Option<String>,
    events: Option<Sender<Event>>,
) -> Result<Arc<dyn Adapter>> {
    let descriptor = control_descriptor.context("No compositor control channel")?;
    Ok(Arc::new(Compositor::inherited(&descriptor, events)?))
}

/// Injected handle to the compositor adapter and its ordered Agent keyboard
/// request queue. Replaces the former global `CONNECTION`, `EVENTS`, and
/// `REQUESTS` `OnceLock` singletons.
#[derive(Clone)]
pub(crate) struct CompositorClient {
    adapter: Option<Arc<dyn Adapter>>,
    keyboard_tx: Option<mpsc::Sender<Keyboard>>,
    windows: Option<mpsc::Sender<WindowRequest>>,
}

impl CompositorClient {
    /// Picks the compositor adapter, adopts `CROWBAR_SHELL_CONTROL_FD` (making
    /// it close-on-exec before any child process or thread is started), and
    /// enables clipboard capture.
    pub(crate) fn connect(events: Sender<Event>) -> Self {
        let adapter = adapter_for(std::env::var(shell_control::FD_ENV).ok(), Some(events))
            .inspect_err(|e| log::warn!("Compositor: {e}"))
            .ok();
        let client = match adapter {
            Some(adapter) => Self::from_adapter(adapter),
            None => Self::disconnected(),
        };
        if let Err(error) = client.adapter().and_then(|c| c.clipboard_start()) {
            log::warn!("Starting clipboard history: {error}");
        }
        client
    }

    /// Wraps an injected compositor adapter (used by both production and tests).
    pub(crate) fn from_adapter(adapter: Arc<dyn Adapter>) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker_adapter = adapter.clone();
        std::thread::spawn(move || {
            for request in rx {
                match request {
                    Keyboard::FocusAgent(to_surface) => {
                        if let Err(e) = worker_adapter.agent_keyboard(to_surface) {
                            log::warn!("Agent's surface keyboard: {e}");
                        }
                    }
                    Keyboard::Ready(ready) => {
                        let _ = ready.send(());
                    }
                }
            }
        });
        let (windows, requests) = mpsc::channel();
        let worker = adapter.clone();
        std::thread::spawn(move || serve_windows(worker.as_ref(), requests));
        Self {
            adapter: Some(adapter),
            keyboard_tx: Some(tx),
            windows: Some(windows),
        }
    }

    pub(crate) fn disconnected() -> Self {
        Self {
            adapter: None,
            keyboard_tx: None,
            windows: None,
        }
    }

    pub(crate) fn adapter(&self) -> Result<&Arc<dyn Adapter>> {
        self.adapter.as_ref().context("No compositor to talk to")
    }

    pub(crate) fn preview_workspace(&self, thread: String, window: String) -> Option<WorkspacePreview> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let requests = self.windows.as_ref()?.clone();
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        requests
            .send(WindowRequest::OpenPreview { number, thread, window })
            .ok()?;
        Some(WorkspacePreview {
            number,
            requests,
            area: None,
            pending: None,
        })
    }

    pub(crate) fn clipboard_history(&self, clear: bool) -> Result<Vec<String>> {
        self.adapter()?.clipboard_history(clear)
    }

    pub(crate) fn set_frames(&self, theme: &crowbar_theme::ActiveTheme) -> Result<()> {
        self.adapter()?.set_frames(theme)
    }

    pub(crate) fn snapshot(&self) -> Result<Snapshot> {
        self.adapter()?.snapshot()
    }

    pub(crate) fn launching(&self) -> Result<ActivationToken> {
        self.adapter()?.launching()
    }

    pub(crate) fn grant_share(
        &self,
        thread: &str,
        kind: ShareKind,
        target: Option<&str>,
        scope: ShareScope,
        token: Option<&str>,
    ) -> Result<()> {
        self.adapter()?.grant_share(thread, kind, target, scope, token)
    }

    pub(crate) fn grant_shares(&self, thread: &str, request: &SharesGrantRequest<'_>) -> Result<()> {
        self.adapter()?.grant_shares(thread, request)
    }

    /// Connected display names reported by the compositor.
    pub(crate) fn display_names(&self) -> Option<Vec<String>> {
        let reply = self.adapter().ok()?.outputs().ok()?;
        let parsed: OutputsReply = serde_json::from_value(reply).ok()?;
        let mut names = Vec::new();
        for output in parsed.outputs {
            if let Some(name) = output.name.filter(|n| !n.trim().is_empty())
                && !names.iter().any(|existing| existing == &name)
            {
                names.push(name);
            }
        }
        Some(names)
    }

    /// Connected displays with their current geometry and scale from Fulcrum.
    pub(crate) fn outputs(&self) -> Result<Vec<crowbar_protocol::settings_bridge::OutputInfo>> {
        let reply = self.adapter()?.outputs()?;
        let parsed: crowbar_protocol::settings_bridge::Outputs = serde_json::from_value(reply)?;
        Ok(parsed.outputs)
    }

    /// Sets an output's fractional scale (in 120ths) in Fulcrum.
    pub(crate) fn set_output_scale(&self, name: &str, scale_120: u32) -> Result<()> {
        let request = serde_json::to_value(crowbar_protocol::settings_bridge::Request::ConfigureOutput(
            crowbar_protocol::settings_bridge::ConfigureOutput {
                name: name.to_owned(),
                width: None,
                height: None,
                refresh: None,
                x: None,
                y: None,
                scale: Some(i64::from(scale_120)),
            },
        ))?;
        self.adapter()?.configure_output(request).map(drop)
    }

    pub(crate) fn revoke_share(
        &self,
        thread: &str,
        kind: Option<ShareKind>,
        target: Option<&str>,
        token: Option<&str>,
    ) -> Result<()> {
        self.adapter()?.revoke_share(thread, kind, target, token)
    }

    pub(crate) fn bind_share(&self, from: &str, thread: &str) -> Result<()> {
        self.adapter()?.bind_share(from, thread)
    }

    pub(crate) fn ask_yolo_mode(&self, duration: YoloDuration) -> Result<()> {
        self.adapter()?.ask_yolo_mode(duration)
    }

    pub(crate) fn yolo_mode_off(&self) -> Result<()> {
        self.adapter()?.yolo_mode_off()
    }

    pub(crate) fn ask_root_allowance(&self, thread: &str) -> Result<()> {
        self.adapter()?.ask_root_allowance(thread)
    }

    pub(crate) fn end_root_allowance(&self, thread: &str) -> Result<()> {
        self.adapter()?.end_root_allowance(thread)
    }

    pub(crate) fn thread_title(&self, thread: &str, title: &str) -> Result<()> {
        self.adapter()?.thread_title(thread, title)
    }

    pub(crate) fn list_shares(&self) -> Result<SharesSnapshot> {
        self.adapter()?.list_shares()
    }

    /// Holds all Agent input across every window in Fulcrum while preserving active shares.
    pub(crate) fn stop_agent(&self) -> Result<()> {
        self.adapter()?.stop_agent()
    }

    /// Clears Fulcrum's global stop hold when the person sends their next message.
    pub(crate) fn resume_agent(&self) -> Result<()> {
        self.adapter()?.resume_agent()
    }

    /// The compositor's control channel is gone for good.
    pub(crate) fn closed(&self) -> bool {
        self.adapter.as_ref().is_some_and(|connection| connection.closed())
    }

    /// Asks the compositor to lock or unlock the session on a worker thread.
    pub(crate) fn lock(&self, locked: bool) {
        let Some(adapter) = self.adapter.clone() else {
            return;
        };
        std::thread::spawn(move || {
            if let Err(e) = adapter.lock(locked) {
                log::warn!("Lock: {e}");
            }
        });
    }

    /// Asks the compositor to give the Agent's surface the keyboard or return
    /// it to the window that had it, strictly in call order.
    pub(crate) fn agent_keyboard(&self, to_surface: bool) {
        if let Some(tx) = &self.keyboard_tx {
            let _ = tx.send(Keyboard::FocusAgent(to_surface));
        }
    }

    pub(crate) fn after_agent_keyboard(&self) -> Receiver<()> {
        let (ready, delivered) = channel();
        if let Some(tx) = &self.keyboard_tx {
            let _ = tx.send(Keyboard::Ready(ready));
        }
        delivered
    }

    /// Waits until the compositor has a display to show the shell's layers on.
    pub(crate) fn wait_for_a_display(&self) -> Result<()> {
        wait_for_a_display_on(self.adapter()?.as_ref(), || std::thread::sleep(DISPLAY_POLL))
    }

    /// Reads the compositor's events as they come, for `period`.
    pub(crate) fn read_events_for(&self, period: Duration) {
        for_a_while(
            period,
            |timeout| match self.adapter.as_ref() {
                Some(connection) => connection.wait(timeout),
                None => std::thread::sleep(timeout),
            },
            || self.pump(),
        );
    }

    /// Reads the compositor's events that wait, as Super tapped alone.
    pub(crate) fn pump(&self) {
        if let Some(connection) = self.adapter.as_ref() {
            connection.pump();
        }
    }

    pub(crate) fn focus_workspace(&self, id: i32) {
        if id > 0 {
            let Some(adapter) = self.adapter.clone() else {
                return;
            };
            std::thread::spawn(move || {
                if let Err(e) = adapter.focus_workspace(id) {
                    log::warn!("Workspace: {e}");
                }
            });
        }
    }

    /// Shows a thread's Agent's workspace in place of the person's.
    pub(crate) fn show_agent_workspace(&self, thread: String) {
        self.agent_workspace_requests(vec![Request::Show { thread }]);
    }

    /// Asks for each of an Agent's workspace's requests in turn, in order,
    /// off the thread that draws the shell.
    pub(crate) fn agent_workspace_requests(&self, requests: Vec<Request>) -> Receiver<WorkspaceOutcome> {
        self.workspace_requests(move |_| Ok(requests))
    }

    pub(crate) fn checked_workspace_requests(
        &self,
        resolve: impl FnOnce(&Snapshot) -> Option<Vec<Request>> + Send + 'static,
    ) -> Receiver<WorkspaceOutcome> {
        self.workspace_requests(move |adapter| Ok(resolve(&adapter.snapshot()?).unwrap_or_default()))
    }

    fn workspace_requests(
        &self,
        resolve: impl FnOnce(&dyn Adapter) -> Result<Vec<Request>> + Send + 'static,
    ) -> Receiver<WorkspaceOutcome> {
        let (reply, received) = channel();
        let Some(adapter) = self.adapter.clone() else {
            let _ = reply.send(WorkspaceOutcome::Unavailable);
            return received;
        };
        std::thread::spawn(move || {
            let outcome = match resolve(adapter.as_ref()) {
                Err(e) => {
                    log::warn!("Agent's workspace: {e}");
                    WorkspaceOutcome::Unavailable
                }
                Ok(requests) if requests.is_empty() => WorkspaceOutcome::Changed,
                Ok(requests) => match requests.iter().try_for_each(|request| request.send(adapter.as_ref())) {
                    Ok(()) => WorkspaceOutcome::Applied,
                    Err(e) => {
                        log::warn!("Agent's workspace: {e}");
                        WorkspaceOutcome::Failed
                    }
                },
            };
            let _ = reply.send(outcome);
        });
        received
    }

    /// Asks each window to close, off the thread that draws the shell.
    pub(crate) fn close_windows(&self, addresses: Vec<String>) {
        let Some(adapter) = self.adapter.clone() else {
            return;
        };
        let addresses: Vec<String> = addresses.into_iter().filter(|a| is_window_address(a)).collect();
        if addresses.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for address in addresses {
                if let Err(e) = adapter.close_window(&address) {
                    log::warn!("Close: {e}");
                }
            }
        });
    }

    pub(crate) fn focus_window(&self, address: String) {
        if is_window_address(&address) {
            let Some(adapter) = self.adapter.clone() else {
                return;
            };
            std::thread::spawn(move || {
                if let Err(e) = adapter.focus_window(&address) {
                    log::warn!("Focus: {e}");
                }
            });
        }
    }

    /// Asks the compositor to tell where a window is from here on, or no window. The last one asked
    /// for is the one that is followed.
    pub(crate) fn follow_window(&self, address: Option<String>) {
        if let Some(windows) = &self.windows {
            let _ = windows.send(WindowRequest::Follow(address));
        }
    }

    /// Asks the compositor to minimize a window in-place on its workspace.
    pub(crate) fn minimize_window(&self, address: String) {
        if is_window_address(&address) {
            let Some(adapter) = self.adapter.clone() else {
                return;
            };
            std::thread::spawn(move || {
                if let Err(e) = adapter.minimize_window(&address) {
                    log::warn!("Minimize: {e}");
                }
            });
        }
    }
}

/// A window's address as the compositor gives it: `0x` and hex digits.
pub(super) fn is_window_address(address: &str) -> bool {
    address.len() > 2 && address.starts_with("0x") && address[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// How often the shell asks again while there is no display. The compositor
/// sends no event when a display comes, and this is only while there is none.
const DISPLAY_POLL: Duration = Duration::from_millis(250);

pub(super) fn wait_for_a_display_on(adapter: &dyn Adapter, mut pause: impl FnMut()) -> Result<()> {
    let mut said = false;
    loop {
        match adapter.outputs() {
            Ok(reply) => {
                if serde_json::from_value::<OutputsReply>(reply).is_ok_and(|parsed| !parsed.outputs.is_empty()) {
                    if said {
                        log::info!("SHELL display connected");
                    }
                    return Ok(());
                }
            }
            Err(e) if adapter.closed() => return Err(e),
            // A late reply: ask again.
            Err(e) => log::debug!("Outputs: {e}"),
        }
        if !said {
            log::info!("SHELL waits for a display");
            said = true;
        }
        pause();
    }
}

/// Waits, then reads, until `period` is over. A wait may end late.
pub(super) fn for_a_while(period: Duration, mut wait: impl FnMut(Duration), mut read: impl FnMut()) {
    let start = Instant::now();
    while start.elapsed() < period {
        wait(period.saturating_sub(start.elapsed()));
        read();
    }
}
