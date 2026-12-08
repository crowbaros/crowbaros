// SPDX-License-Identifier: MIT
use anyhow::{Context, Result, bail};
use crowbar_ipc::shell_control::AdoptError;
use crowbar_protocol::settings_bridge;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde::Deserialize;
use std::{io::Write, os::unix::net::UnixStream, sync::Mutex, time::Duration};

use super::protocol::{
    Adapter, CONTROL_VERSION, ClipboardHistory, ControlRequest, Event, Frames, ShareKind, ShareScope,
    SharesGrantRequest, SharesSnapshot, Snapshot, Target, Verdict, deliver_compositor_event, frame,
    parse_shares_message, snapshot_from,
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
            .write_all(&frame(&serde_json::json!({ "version": CONTROL_VERSION })))
            .inspect_err(|e| log::warn!("Compositor: could not state the version: {e}"));
        Ok(Self {
            channel: Mutex::new(stated.ok().map(|()| channel)),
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

    /// The most replies owed before the channel is given up: a compositor
    /// that far behind is stuck.
    const MAX_OWED: usize = 8;

    /// Sends one request and returns its reply. Events that arrive first are
    /// delivered and skipped.
    fn request(&self, request: &ControlRequest<'_>) -> Result<serde_json::Value> {
        let mut guard = self
            .channel
            .lock()
            .map_err(|_| anyhow::anyhow!("Compositor channel failed"))?;
        let channel = guard.as_mut().context("The compositor channel is closed")?;
        let message = match channel.exchange(request, self.events.as_ref()) {
            Ok(message) => message,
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
                return Err(error);
            }
        };
        match Verdict::deserialize(&message) {
            Ok(Verdict::Error { message: why }) => bail!("The compositor refused: {why}"),
            Ok(Verdict::Taken) | Err(_) => Ok(message),
        }
    }
}

impl Channel {
    fn exchange(
        &mut self,
        request: &ControlRequest<'_>,
        events: Option<&Sender<Event>>,
    ) -> Result<serde_json::Value, Failure> {
        // A write that fails may have sent part of the frame.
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
            let message: serde_json::Value = serde_json::from_str(&text)?;
            if message.get("event").is_some() {
                deliver_compositor_event(events, &message);
                continue;
            }
            if message["reply"].is_string() {
                if self.owed > 0 {
                    self.owed -= 1;
                    continue;
                }
                return Ok(message);
            }
            return Err(Failure::Broken(anyhow::anyhow!(
                "Unexpected message from the compositor"
            )));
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
        Ok(serde_json::from_value::<ClipboardHistory>(reply)?.items)
    }

    fn set_theme(&self, colors: &crowbar_theme::ThemeColors) -> Result<()> {
        self.request(&ControlRequest::SetTheme {
            focused: crowbar_theme::hex(colors.focus),
            unfocused: crowbar_theme::hex(colors.line),
            background: crowbar_theme::hex(colors.canvas),
        })
        .map(drop)
    }

    fn snapshot(&self) -> Result<Snapshot> {
        snapshot_from(self.request(&ControlRequest::Snapshot)?)
    }

    fn focus_workspace(&self, id: i32) -> Result<()> {
        self.request(&ControlRequest::FocusWorkspace { id }).map(drop)
    }

    fn focus_window(&self, address: &str) -> Result<()> {
        self.request(&ControlRequest::FocusWindow { id: address }).map(drop)
    }

    fn show_agent_workspace(&self, thread: &str) -> Result<()> {
        self.request(&ControlRequest::ShowAgentWorkspace { thread }).map(drop)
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
        Ok(serde_json::from_value(
            self.request(&ControlRequest::PrepareScreenshot)?,
        )?)
    }
    fn launching(&self) -> Result<()> {
        self.request(&ControlRequest::Launching).map(drop)
    }

    fn lock(&self, locked: bool) -> Result<()> {
        let request = if locked {
            ControlRequest::Lock
        } else {
            ControlRequest::Unlock
        };
        self.request(&request).map(drop)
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
    }

    fn configure_output(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn input_config(&self) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Settings(settings_bridge::Request::InputConfig))
    }

    fn configure_input(&self, request: serde_json::Value) -> Result<()> {
        self.request(&ControlRequest::Configure(request)).map(drop)
    }

    fn power_config(&self) -> Result<serde_json::Value> {
        self.request(&ControlRequest::Settings(settings_bridge::Request::PowerConfig))
    }

    fn configure_power(&self, request: serde_json::Value) -> Result<()> {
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
        let reply = self.request(&ControlRequest::ListShares)?;
        Ok(parse_shares_message(&reply)?)
    }

    fn stop_agent(&self) -> Result<()> {
        self.request(&ControlRequest::StopAgent).map(drop)
    }

    fn resume_agent(&self) -> Result<()> {
        self.request(&ControlRequest::ResumeAgent).map(drop)
    }

    fn ask_yolo_mode(&self) -> Result<()> {
        self.request(&ControlRequest::AskYoloMode).map(drop)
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

    fn pump(&self) {
        let Ok(mut guard) = self.channel.lock() else {
            return;
        };
        let Some(channel) = guard.as_mut() else {
            return;
        };
        let (waiting, broken) = channel.reader.waiting();
        for text in waiting {
            match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(message) => {
                    if message.get("event").is_some() {
                        deliver_compositor_event(self.events.as_ref(), &message);
                    } else if message["reply"].is_string() && channel.owed > 0 {
                        channel.owed -= 1;
                    }
                }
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
