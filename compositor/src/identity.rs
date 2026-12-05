//! Who a client is.
//!
//! An identity is fixed when the compositor accepts the connection. It comes
//! from which socket the client reached and the user ID the kernel reports
//! for its peer. Nothing a client says about itself changes it (ADR 0032,
//! ADR 0047).

/// Who a client is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    /// The shell. It draws the bar, the dock, the launcher, the wallpaper,
    /// and the lock screen.
    Shell,
    /// One of the person's apps, from the apps' socket.
    App,
    /// Lever's single Wayland connection, which creates and closes per-thread
    /// Wayland sockets (ADR 0047).
    Lever,
    /// A client connected to one thread's Wayland socket, identified by that
    /// listening socket's internal ID (ADR 0047).
    Thread(u64),
    /// The person's `crowbar` command on the person's actions socket, offered
    /// the actions on windows and workspaces alone (ADR 0057). A caller whose
    /// control group is a thread's is held to that thread's rules.
    Person,
}

impl Identity {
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
