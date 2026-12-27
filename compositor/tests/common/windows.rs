//! A real client of `crowbar_windows_v1`, on the person's actions
//! socket or on a thread's socket, as the `crowbar` command is.
#![allow(dead_code, reason = "not all integration binaries use every helper")]

use std::{
    path::Path,
    time::{Duration, Instant},
};

use fulcrum_wire::{
    ArgReader, ConnectionError, NewId,
    protocol::{
        crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1},
        wayland::wl_display,
    },
};

use super::capture::{RawWayland, WireFailure};

const DISPLAY_ID: u32 = 1;
const TIMEOUT: Duration = super::WAIT;

/// One window, as a list gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListedWindow {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: u32,
    pub display: Option<String>,
    pub focused: bool,
    pub minimized: bool,
    pub owned: bool,
    pub geometry: Option<Geometry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Geometry {
    pub state: u32,
    pub rect: (i32, i32, i32, i32),
    pub usable: (i32, i32),
    pub bp: (u32, u32, u32, u32),
}

/// What a list answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Listed {
    Windows { workspace: u32, windows: Vec<ListedWindow> },
    Refused { reason: u32, message: String },
}

/// What an action answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Done,
    Refused { reason: u32, message: String },
    Closed,
    StillOpen { dialog: Option<String> },
}

impl Answer {
    /// The refusal's reason by name, or `done`.
    pub(crate) fn name(&self) -> &'static str {
        use crowbar_windows_op_v1::reason;
        match self {
            Answer::Done => "done",
            Answer::Closed => "closed",
            Answer::StillOpen { .. } => "still_open",
            Answer::Refused { reason: r, .. } => match *r {
                reason::LOCKED => "locked",
                reason::TYPING => "typing",
                reason::NOT_FOUND => "not_found",
                reason::INVALID_REQUEST => "invalid_request",
                _ => "unknown",
            },
        }
    }
}

pub(crate) struct WindowsClient {
    raw: RawWayland,
    windows: u32,
}

impl WindowsClient {
    /// Connects, and binds `crowbar_windows_v1`.
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        Self::connect_at(path, crowbar_windows_v1::VERSION)
    }

    /// Connects, and binds `crowbar_windows_v1` at `version`.
    pub(crate) fn connect_at(path: &Path, version: u32) -> Result<Self, WireFailure> {
        let mut raw = RawWayland::connect(path)?;
        Self::sync(&mut raw)?;
        let windows = raw.bind_global(crowbar_windows_v1::NAME, version)?;
        Ok(Self { raw, windows })
    }

    /// The globals a client of `path` is offered.
    pub(crate) fn globals_at(path: &Path) -> Result<Vec<String>, WireFailure> {
        let mut raw = RawWayland::connect(path)?;
        Self::sync(&mut raw)?;
        Ok(raw.globals().iter().map(|global| global.interface.clone()).collect())
    }

    fn sync(raw: &mut RawWayland) -> Result<(), WireFailure> {
        let callback = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(callback),
            },
        )?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match raw.next_event(left)? {
                Some(msg) if msg.header.object == callback => return Ok(()),
                Some(_) => {}
                None => return Err(WireFailure::Timeout("windows sync")),
            }
        }
    }

    pub(crate) fn list(&mut self) -> Result<Listed, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw
            .send(self.windows, crowbar_windows_v1::Request::List { id: NewId(id) })?;
        let mut windows = Vec::new();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(msg) = self.raw.next_event(left)? else {
                return Err(WireFailure::Timeout("windows list"));
            };
            if msg.header.object != id {
                continue;
            }
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            let event = crowbar_windows_list_v1::Event::decode(msg.header.opcode, &mut reader)
                .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
            match event {
                crowbar_windows_list_v1::Event::Window {
                    id,
                    app_id,
                    title,
                    workspace,
                    display,
                    focused,
                } => windows.push(ListedWindow {
                    id,
                    app_id,
                    title,
                    workspace,
                    display,
                    focused: focused != 0,
                    minimized: false,
                    owned: false,
                    geometry: None,
                }),
                crowbar_windows_list_v1::Event::WindowGeometry {
                    id,
                    state,
                    x,
                    y,
                    width,
                    height,
                    usable_width,
                    usable_height,
                    x_bp,
                    y_bp,
                    width_bp,
                    height_bp,
                } => {
                    windows.iter_mut().find(|w| w.id == id).unwrap().geometry = Some(Geometry {
                        state,
                        rect: (x, y, width, height),
                        usable: (usable_width, usable_height),
                        bp: (x_bp, y_bp, width_bp, height_bp),
                    });
                }
                crowbar_windows_list_v1::Event::WindowOwned { id } => {
                    windows.iter_mut().find(|w| w.id == id).unwrap().owned = true;
                }
                crowbar_windows_list_v1::Event::WindowMinimized { id, minimized } => {
                    if let Some(window) = windows.iter_mut().find(|w| w.id == id) {
                        window.minimized = minimized != 0;
                    }
                }
                crowbar_windows_list_v1::Event::Done { workspace } => {
                    self.raw.send(id, crowbar_windows_list_v1::Request::Destroy)?;
                    return Ok(Listed::Windows { workspace, windows });
                }
                crowbar_windows_list_v1::Event::Refused { reason, message } => {
                    self.raw.send(id, crowbar_windows_list_v1::Request::Destroy)?;
                    return Ok(Listed::Refused { reason, message });
                }
            }
        }
    }

    /// Reads the one answer to the action whose object is `id`.
    pub(crate) fn answer(&mut self, id: u32) -> Result<Answer, WireFailure> {
        let answer = self.read_answer(id)?;
        self.destroy_op(id)?;
        Ok(answer)
    }

    fn read_answer(&mut self, id: u32) -> Result<Answer, WireFailure> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(msg) = self.raw.next_event(left)? else {
                return Err(WireFailure::Timeout("windows op"));
            };
            if msg.header.object != id {
                continue;
            }
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            let event = crowbar_windows_op_v1::Event::decode(msg.header.opcode, &mut reader)
                .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
            return Ok(match event {
                crowbar_windows_op_v1::Event::Done => Answer::Done,
                crowbar_windows_op_v1::Event::Refused { reason, message } => Answer::Refused { reason, message },
                crowbar_windows_op_v1::Event::Closed => Answer::Closed,
                crowbar_windows_op_v1::Event::StillOpen { dialog } => Answer::StillOpen { dialog },
            });
        }
    }

    pub(crate) fn inhibit_idle(&mut self) -> Result<(u32, Answer), WireFailure> {
        let id = self.raw.alloc_id();
        self.raw
            .send(self.windows, crowbar_windows_v1::Request::InhibitIdle { id: NewId(id) })?;
        Ok((id, self.read_answer(id)?))
    }

    pub(crate) fn show_workspace(&mut self, workspace: u32) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::ShowWorkspace {
                id: NewId(id),
                workspace,
            },
        )?;
        self.answer(id)
    }

    pub(crate) fn arrange(
        &mut self,
        action: u32,
        thread: &str,
        window: Option<&str>,
        workspace: u32,
        visiting: Option<&str>,
    ) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::ArrangeAgentWorkspace {
                id: NewId(id),
                action,
                thread: thread.into(),
                window: window.map(str::to_owned),
                workspace,
                visiting: visiting.map(str::to_owned),
            },
        )?;
        self.answer(id)
    }

    pub(crate) fn move_window(&mut self, window: &str, workspace: u32) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::MoveWindow {
                id: NewId(id),
                window: window.to_string(),
                workspace,
            },
        )?;
        self.answer(id)
    }

    pub(crate) fn focus_window(&mut self, window: &str) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::FocusWindow {
                id: NewId(id),
                window: window.to_string(),
            },
        )?;
        self.answer(id)
    }

    pub(crate) fn activate_window(&mut self, window: &str, token: &str) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::ActivateWindow {
                id: NewId(id),
                window: window.to_string(),
                token: token.to_string(),
            },
        )?;
        self.answer(id)
    }

    /// Asks a window to close and waits for the answer. An app on the same
    /// thread as the caller cannot answer meanwhile; use [`Self::ask_close`].
    pub(crate) fn close_window(&mut self, window: &str) -> Result<Answer, WireFailure> {
        let id = self.ask_close(window)?;
        self.answer(id)
    }

    /// Asks a window to close, and gives the object its answer comes on.
    pub(crate) fn ask_close(&mut self, window: &str) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.ask_close_on(id, window)?;
        Ok(id)
    }

    /// Asks a window to close, with its answer to come on the object `id`,
    /// which may be one destroyed before.
    pub(crate) fn ask_close_on(&mut self, id: u32, window: &str) -> Result<(), WireFailure> {
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::CloseWindow {
                id: NewId(id),
                window: window.to_string(),
            },
        )
    }

    /// Destroys the object an action's answer was to come on, unanswered.
    pub(crate) fn destroy_op(&mut self, id: u32) -> Result<(), WireFailure> {
        self.raw.send(id, crowbar_windows_op_v1::Request::Destroy)
    }

    /// Says a thread is about to start an app (version 2).
    pub(crate) fn starting_app(&mut self) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw
            .send(self.windows, crowbar_windows_v1::Request::StartingApp { id: NewId(id) })?;
        self.answer(id)
    }

    pub(crate) fn minimize_window(&mut self, window: &str) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::MinimizeWindow {
                id: NewId(id),
                window: window.to_string(),
            },
        )?;
        self.answer(id)
    }

    pub(crate) fn unminimize_window(&mut self, window: &str) -> Result<Answer, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.windows,
            crowbar_windows_v1::Request::UnminimizeWindow {
                id: NewId(id),
                window: window.to_string(),
            },
        )?;
        self.answer(id)
    }
}
