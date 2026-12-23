//! Who a client is.
//!
//! An identity is fixed when the compositor accepts the connection. It comes
//! from which socket the client reached and the user ID the kernel reports
//! for its peer. Nothing a client says about itself changes it.

/// Who a client is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    /// The shell. It draws the bar, the dock, the launcher, the wallpaper,
    /// and the lock screen.
    Shell,
    /// One of the person's apps, from the apps' socket.
    App,
    /// A display connection offered to the idle player by Fulcrum.
    IdleArt,
    /// Lever's single Wayland connection, which creates and closes per-thread
    /// Wayland sockets.
    Lever,
    /// A client connected to one thread's Wayland socket, identified by that
    /// listening socket's internal ID.
    Thread(u64),
    /// The person's `crowbar` command on the person's actions socket, offered
    /// the actions on windows and workspaces alone. A caller in Lever's
    /// control group, or whose group cannot be read, is held to a thread's
    /// rules.
    Person,
    /// The person's screen recorder on the recorder's socket, offered capture
    /// of displays, regions, and windows, and nothing it could act with. No
    /// process in Lever's control group is accepted there.
    Recorder,
}

/// Whose a capture session or a list of windows is, which decides what it may
/// hold and who is told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureOwner {
    /// A thread, by its socket's internal ID: held to its shares, and shown
    /// to the person as it looks.
    Thread(u64),
    /// The person's own recorder, which needs no share.
    Recorder,
    /// The person's recorder at work for a thread, under the grant with this
    /// number: held to the thread's shares, and shown to the person.
    ThreadRecording(u64),
}

impl CaptureOwner {
    /// Whether the recorder holds it, for the person or for a thread.
    pub(crate) fn is_recorders(self) -> bool {
        matches!(self, Self::Recorder | Self::ThreadRecording(_))
    }
}

impl Identity {
    /// Whose this client's captures are, if it may capture.
    pub(crate) fn capture_owner(self) -> Option<CaptureOwner> {
        match self {
            Identity::Thread(id) => Some(CaptureOwner::Thread(id)),
            Identity::Recorder => Some(CaptureOwner::Recorder),
            _ => None,
        }
    }

    /// Whether this client is the shell and may use the shell's descriptor
    /// reserve.
    pub fn is_shell(self) -> bool {
        matches!(self, Identity::Shell)
    }

    /// The thread socket ID if this client connected on a thread's Wayland
    /// socket.
    pub fn thread_socket(self) -> Option<u64> {
        match self {
            Identity::Thread(id) => Some(id),
            _ => None,
        }
    }
}
