// SPDX-License-Identifier: MIT
use anyhow::{Context, Result, bail};
use crowbar_ipc::shell_control::AdoptError;
use crowbar_protocol::launcher::ActivationToken;
use crowbar_protocol::lever::{WorkspaceAction, WorkspaceExpectation};
use crowbar_protocol::settings_bridge::{self, FrameCapabilities};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::Write,
    os::unix::net::UnixStream,
    sync::{Mutex, MutexGuard, OnceLock},
    time::Duration,
};

use super::protocol::{
    Adapter, CONTROL_VERSION, ClipboardHistory, ControlRequest, Event, FrameReply, Frames, IncomingMessage,
    IncomingReply, LaunchingReply, ReplyBody, ShareKind, ShareScope, SharesGrantRequest, SharesPayload, SharesSnapshot,
    Snapshot, SnapshotPayload, Target, YoloDuration, deliver_compositor_event, frame,
};
use crate::channel::Sender;

/// The shell's end of the compositor's control channel.
///
/// The shell's wrapper connects to the compositor's control channel and hands
/// the shell the socket in `CROWBAR_SHELL_CONTROL_FD`. Each message is a
/// frame, and each end's first frame states the version. A request gets one
/// reply, and the compositor may send events at any time. See "The control
/// channel" in `compositor/README.md`.
pub(crate) struct Compositor {
    /// The socket. `None` once it has failed.
    channel: Mutex<Option<Channel>>,
    frame_capabilities: OnceLock<Option<FrameCapabilities>>,
    /// Where unsolicited compositor events are delivered.
    events: Option<Sender<Event>>,
}

struct Channel {
    reader: Frames,
    writer: UnixStream,
    /// Replies still to come to requests that gave up waiting for them.
    /// Replies come in the order of the requests, so these are the next
    /// ones read, and each is skipped.
    owed: usize,
}

/// How an exchange failed.
enum Failure {
    /// The request was sent and its reply did not come in time. It will
    /// come later, as the compositor can be busy for a moment, as when it
    /// sets a display's mode on the way back from the console.
    Late,
    /// The channel cannot be trusted any more.
    Broken(anyhow::Error),
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Failure::Broken(error)
    }
}

impl From<serde_json::Error> for Failure {
    fn from(error: serde_json::Error) -> Self {
        Failure::Broken(error.into())
    }
}

impl Compositor {
    /// Takes the socket and states the shell's version on it. The
    /// compositor's own version is checked when its first frame is read. If
    /// the version cannot be sent, the channel is closed from the start.
    pub(crate) fn new(stream: UnixStream, events: Option<Sender<Event>>) -> Result<Self> {
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        let mut channel = Channel {
            reader: Frames::new(stream.try_clone()?),
            writer: stream,
            owed: 0,
        };
        let stated = channel
            .writer
            .write_all(&crowbar_ipc::frames::version_frame(CONTROL_VERSION))
            .inspect_err(|e| log::warn!("Compositor: could not state the version: {e}"));
        Ok(Self {
            channel: Mutex::new(stated.ok().map(|()| channel)),
            frame_capabilities: OnceLock::new(),
            events,
        })
    }

    /// Adopts the socket the compositor handed over, named by the value of
    /// `CROWBAR_SHELL_CONTROL_FD`. The descriptor is made close-on-exec, so
    /// the programs the shell starts do not inherit it.
    pub(super) fn inherited(descriptor: &str, events: Option<Sender<Event>>) -> Result<Self> {
        let stream = match crowbar_ipc::shell_control::adopt(descriptor) {
            Ok(stream) => stream,
            Err(AdoptError::NotANumber(error)) => return Err(error).context("Invalid compositor control channel"),
            Err(AdoptError::Negative | AdoptError::NotOpen(_)) => bail!("Invalid compositor control channel"),
        };
        Self::new(stream, events)
    }

    pub(super) fn set_theme(&self, colors: &crowbar_theme::ThemeColors) -> Result<()> {
        Self::frame_ack(self.request(&ControlRequest::SetTheme(colors.into()))?)
    }

    fn frame_ack(reply: ReplyBody) -> Result<()> {
        match reply.decode::<FrameReply>()? {
            FrameReply::Ok => Ok(()),
            FrameReply::FrameCapabilities(_) => bail!("Unexpected frame acknowledgement"),
        }
    }

    pub(super) fn set_frame_style(
        &self,
        colors: &crowbar_theme::ThemeColors,
        agent: Option<u32>,
        style: crowbar_theme::style::SurfaceStyle,
        icons: Option<crowbar_theme::icons::Treatment>,
        cursor: Option<crowbar_theme::cursor::Cursor>,
    ) -> Result<()> {
        let reply = self.request(&ControlRequest::SetFrameStyle {
            version: 1,
            colors: colors.into(),
            agent: agent.map(crowbar_theme::hex),
            border: style.frame_border,
            radius: style.corners,
            shadow: style.shadow,
            opacity: 100,
            icons,
            cursor_family: cursor.map(|c| c.family),
            cursor_size: cursor.map(|c| c.size),
        })?;
        Self::frame_ack(reply)
    }

    /// The most replies owed before the channel is given up: a compositor
    /// that far behind is stuck.
    const MAX_OWED: usize = 8;

    const LOCK_REPLY_WITHIN: Duration = Duration::from_secs(3);

    fn lock_channel(&self) -> Result<MutexGuard<'_, Option<Channel>>> {
        self.channel
            .lock()
            .map_err(|_| anyhow::anyhow!("Compositor channel failed"))
    }

    /// Sends one request and returns its reply. Events that arrive first are
    /// delivered and skipped.
    fn request(&self, request: &ControlRequest<'_>) -> Result<ReplyBody> {
        self.request_if(request, &|| true)
    }

    fn request_if(&self, request: &ControlRequest<'_>, wanted: &dyn Fn() -> bool) -> Result<ReplyBody> {
        let mut guard = self.lock_channel()?;
        if !wanted() {
            bail!("The preview is no longer visible");
        }
        match self.exchange(&mut guard, request)? {
            IncomingReply::Error { message: why } => bail!("The compositor refused: {why}"),
            IncomingReply::Taken(body) => Ok(body),
        }
    }

    fn exchange(&self, guard: &mut Option<Channel>, request: &ControlRequest<'_>) -> Result<IncomingReply> {
        let channel = guard.as_mut().context("The compositor channel is closed")?;
        match channel.exchange(request, self.events.as_ref()) {
            Ok(reply) => Ok(reply),
            Err(Failure::Late) if channel.owed < Self::MAX_OWED => {
                channel.owed += 1;
                bail!("The compositor's reply is late")
            }
            Err(Failure::Late) => {
                *guard = None;
                bail!("The compositor has not replied to {} requests", Self::MAX_OWED + 1)
            }
            Err(Failure::Broken(error)) => {
                *guard = None;
                Err(error)
            }
        }
    }

    fn lock_and_wait(&self) -> Result<()> {
        let mut guard = self.lock_channel()?;
        let channel = guard.as_ref().context("The compositor channel is closed")?;
        let socket = channel.writer.try_clone()?;
        let usual = socket.read_timeout()?;
        socket.set_read_timeout(usual.map(|usual| usual.max(Self::LOCK_REPLY_WITHIN)))?;
        let reply = self.exchange(&mut guard, &ControlRequest::Lock);
        socket.set_read_timeout(usual)?;
        match reply? {
            IncomingReply::Error { message: why } => bail!("The compositor refused: {why}"),
            IncomingReply::Taken(_) => Ok(()),
        }
    }
}

impl Channel {
    fn exchange(
        &mut self,
        request: &ControlRequest<'_>,
        events: Option<&Sender<Event>>,
    ) -> Result<IncomingReply, Failure> {
        self.writer
            .write_all(&frame(request))
            .map_err(|error| Failure::Broken(error.into()))?;
        loop {
            let text = self.reader.next().map_err(|error| {
                let late = error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                    matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    )
                });
                if late { Failure::Late } else { Failure::Broken(error) }
            })?;
            match serde_json::from_str::<IncomingMessage>(&text)? {
                IncomingMessage::Event(event) => {
                    deliver_compositor_event(events, event);
                }
                IncomingMessage::Reply(reply) => {
                    if self.owed > 0 {
                        self.owed -= 1;
                        continue;
                    }
                    return Ok(reply);
                }
                IncomingMessage::Unexpected => {
                    return Err(Failure::Broken(anyhow::anyhow!(
                        "Unexpected message from the compositor"
                    )));
                }
            }
        }
    }
}

impl Adapter for Compositor {
    fn clipboard_start(&self) -> Result<()> {
        self.request(&ControlRequest::ClipboardStart).map(drop)
    }

    fn clipboard_history(&self, clear: bool) -> Result<Vec<String>> {
        if clear {
            self.request(&ControlRequest::ClipboardClear)?;
        }
        let reply = self.request(&ControlRequest::ClipboardHistory)?;
        Ok(reply.decode::<ClipboardHistory>()?.items)
    }

    fn frame_capabilities(&self) -> Result<&FrameCapabilities> {
        let mut channel = self.lock_channel()?;
        if self.frame_capabilities.get().is_none() {
            let reply = self.exchange(
                &mut channel,
                &ControlRequest::Settings(settings_bridge::Request::FrameCapabilities),
            )?;
            self.frame_capabilities.get_or_init(|| {
                let IncomingReply::Taken(body) = reply else { return None };
                match body.decode::<FrameReply>() {
                    Ok(FrameReply::FrameCapabilities(caps)) if caps.version == FrameCapabilities::VERSION => Some(caps),
                    _ => None,
                }
            });
        }
        self.frame_capabilities
            .get()
            .and_then(Option::as_ref)
            .context("Unsupported frame capabilities")
    }

    fn set_frames(&self, theme: &crowbar_theme::ActiveTheme) -> Result<()> {
        if let Ok(caps) = self.frame_capabilities() {
            let mut style = theme.contrast.surface_style(theme.visuals);
            if !caps.shadows {
                style.shadow = 0;
            }
            let agent = caps.agent.then(|| theme.colors.agent());
            let icons = caps.icons.then_some(theme.icons.treatment);
            let cursor = caps.cursor.then_some(theme.cursor);
            if self.set_frame_style(&theme.colors, agent, style, icons, cursor).is_ok() {
                return Ok(());
            }
        }
        self.set_theme(&theme.colors)
    }

    fn snapshot(&self) -> Result<Snapshot> {
        Ok(self
            .request(&ControlRequest::Snapshot)?
            .decode::<SnapshotPayload>()?
            .into_snapshot())
    }

    fn focus_workspace(&self, id: i32) -> Result<()> {
        self.request(&ControlRequest::FocusWorkspace { id }).map(drop)
    }

    fn focus_window(&self, address: &str) -> Result<()> {
        self.request(&ControlRequest::FocusWindow { id: address }).map(drop)
    }

    fn window_icon(&self, address: &str, rgba: &str) -> Result<()> {
        self.request(&ControlRequest::WindowIcon { id: address, rgba })
            .map(drop)
    }

    fn minimize_window(&self, address: &str) -> Result<()> {
        self.request(&ControlRequest::MinimizeWindow { id: address }).map(drop)
    }

    fn follow_window(&self, address: Option<&str>) -> Result<()> {
        self.request(&ControlRequest::FollowWindow { id: address }).map(drop)
    }

    fn show_agent_workspace(&self, thread: &str) -> Result<()> {
        self.request(&ControlRequest::ShowAgentWorkspace { thread }).map(drop)
    }

    fn open_workspace_preview(&self, preview: u64, thread: &str, window: &str) -> Result<()> {
        Self::frame_ack(self.request(&ControlRequest::OpenWorkspacePreview {
            preview,
            thread,
            window,
        })?)
    }

    fn workspace_preview_area(&self, preview: u64, [x, y, width, height]: [u32; 4]) -> Result<()> {
        Self::frame_ack(self.request(&ControlRequest::WorkspacePreviewArea {
            preview,
            x,
            y,
            width,
            height,
        })?)
    }

    fn workspace_preview(&self, preview: u64, width: u32, visible: &dyn Fn() -> bool) -> Result<super::PreviewFrame> {
        self.request_if(&ControlRequest::WorkspacePreview { preview, width }, visible)?
            .decode::<super::protocol::PreviewReply>()?
            .frame(preview, width)
    }

    fn close_workspace_preview(&self, preview: u64) -> Result<()> {
        Self::frame_ack(self.request(&ControlRequest::CloseWorkspacePreview { preview })?)
    }

    fn arrange_agent_workspace(
        &self,
        action: WorkspaceAction,
        window: Option<&str>,
        expected: &WorkspaceExpectation,
    ) -> Result<()> {
        self.request(&ControlRequest::ArrangeAgentWorkspace {
            action,
            thread: &expected.thread,
            window,
            workspace: expected.workspace,
            visiting: expected.visiting.as_deref(),
        })
        .map(drop)
    }

    fn move_window(&self, address: &str, workspace: i32) -> Result<()> {
        self.request(&ControlRequest::MoveWindow { id: address, workspace })
            .map(drop)
    }

    fn return_window(&self, address: &str) -> Result<()> {
        self.request(&ControlRequest::ReturnWindow { id: address }).map(drop)
    }

    fn close_window(&self, address: &str) -> Result<()> {
        self.request(&ControlRequest::CloseWindow { id: address }).map(drop)
    }

    fn prepare_screenshot(&self) -> Result<Target> {
        Ok(self.request(&ControlRequest::PrepareScreenshot)?.decode::<Target>()?)
    }
    fn launching(&self) -> Result<ActivationToken> {
        let reply = self.request(&ControlRequest::Launching)?;
        Ok(reply.decode::<LaunchingReply>()?.token)
    }

    fn start_screensaver(&self) -> Result<()> {
        self.request(&ControlRequest::StartScreensaver).map(drop)
    }

    fn lock(&self, locked: bool) -> Result<()> {
        if locked {
            self.lock_and_wait()
        } else {
            self.request(&ControlRequest::Unlock).map(drop)
        }
    }

    fn agent_keyboard(&self, to_surface: bool) -> Result<()> {
        let request = if to_surface {
            ControlRequest::FocusAgent
        } else {
            ControlRequest::UnfocusAgent
        };
        self.request(&request).map(drop)
    }

    fn outputs(&self) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Settings(settings_bridge::Request::Outputs))
            .map(ReplyBody::into_value)
    }

    fn configure_output(&self, request: serde_json::Value) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Configure(request))
            .map(ReplyBody::into_value)
    }

    fn input_config(&self) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Settings(settings_bridge::Request::InputConfig))
            .map(ReplyBody::into_value)
    }

    fn configure_input(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn power_config(&self) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Settings(settings_bridge::Request::PowerConfig))
            .map(ReplyBody::into_value)
    }

    fn configure_power(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn window_placement_config(&self) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Settings(
            settings_bridge::Request::WindowPlacementConfig,
        ))
        .map(ReplyBody::into_value)
    }

    fn configure_window_default(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn configure_window_app(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn clear_window_placement(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn grant_share(
        &self,
        thread: &str,
        kind: ShareKind,
        target: Option<&str>,
        scope: ShareScope,
        token: Option<&str>,
    ) -> Result<()> {
        self.request(&ControlRequest::GrantShare {
            thread,
            kind,
            scope,
            target,
            token,
        })
        .map(drop)
    }

    fn grant_shares(&self, thread: &str, request: &SharesGrantRequest<'_>) -> Result<()> {
        self.request(&ControlRequest::GrantShares {
            thread,
            shares: request,
        })
        .map(drop)
    }

    fn revoke_share(
        &self,
        thread: &str,
        kind: Option<ShareKind>,
        target: Option<&str>,
        token: Option<&str>,
    ) -> Result<()> {
        self.request(&ControlRequest::RevokeShare {
            thread,
            kind,
            target,
            token,
        })
        .map(drop)
    }

    fn bind_share(&self, from: &str, thread: &str) -> Result<()> {
        self.request(&ControlRequest::BindShare { from, thread }).map(drop)
    }

    fn list_shares(&self) -> Result<SharesSnapshot> {
        Ok(self
            .request(&ControlRequest::ListShares)?
            .decode::<SharesPayload>()?
            .into_snapshot())
    }

    fn stop_agent(&self) -> Result<()> {
        self.request(&ControlRequest::StopAgent).map(drop)
    }

    fn resume_agent(&self) -> Result<()> {
        self.request(&ControlRequest::ResumeAgent).map(drop)
    }

    fn ask_yolo_mode(&self, duration: YoloDuration) -> Result<()> {
        self.request(&ControlRequest::AskYoloMode { duration }).map(drop)
    }

    fn yolo_mode_off(&self) -> Result<()> {
        self.request(&ControlRequest::YoloModeOff).map(drop)
    }

    fn ask_root_allowance(&self, thread: &str) -> Result<()> {
        self.request(&ControlRequest::AskRootAllowance { thread }).map(drop)
    }

    fn end_root_allowance(&self, thread: &str) -> Result<()> {
        self.request(&ControlRequest::EndRootAllowance { thread }).map(drop)
    }

    fn thread_title(&self, thread: &str, title: &str) -> Result<()> {
        self.request(&ControlRequest::ThreadTitle { thread, title }).map(drop)
    }

    fn pump(&self) {
        let Ok(mut guard) = self.channel.lock() else {
            return;
        };
        let Some(channel) = guard.as_mut() else {
            return;
        };
        let (waiting, broken) = channel.reader.waiting();
        for text in waiting {
            match serde_json::from_str::<IncomingMessage>(&text) {
                Ok(IncomingMessage::Event(event)) => deliver_compositor_event(self.events.as_ref(), event),
                Ok(IncomingMessage::Reply(_)) if channel.owed > 0 => channel.owed -= 1,
                Ok(IncomingMessage::Reply(_) | IncomingMessage::Unexpected) => {}
                Err(e) => log::warn!("Compositor: {e}"),
            }
        }
        if let Some(e) = broken {
            log::warn!("Compositor: {e}");
            *guard = None;
        }
    }

    fn closed(&self) -> bool {
        self.channel.lock().map_or(true, |channel| channel.is_none())
    }

    /// Waits on a copy of the socket, so that a request on another thread
    /// does not wait for this. A request may read what woke it first.
    fn wait(&self, timeout: Duration) {
        let copy = match self.channel.lock() {
            Ok(guard) => guard
                .as_ref()
                .and_then(|channel| channel.reader.stream.try_clone().ok()),
            Err(_) => None,
        };
        let Some(copy) = copy else {
            std::thread::sleep(timeout);
            return;
        };
        let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
        let timeout = Timespec {
            tv_sec: (millis / 1000).into(),
            tv_nsec: (millis % 1000 * 1_000_000).into(),
        };
        let _ = poll(&mut [PollFd::new(&copy, PollFlags::IN)], Some(&timeout));
    }
}
