use std::{
    collections::HashMap,
    os::unix::net::{UnixListener, UnixStream},
};

use crate::{event_loop::TimerId, frames::Unread};

pub(crate) struct ControlListener {
    pub(crate) listener: UnixListener,
    pub(crate) uid: u32,
}

/// Which of Fulcrum's own framed channels a connection belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelKind {
    Shell,
    Authority,
}

impl ChannelKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ChannelKind::Shell => "shell control",
            ChannelKind::Authority => "unlock authority",
        }
    }
}

pub(crate) struct ControlConnection {
    /// Which channel this peer connected on.
    pub(crate) kind: ChannelKind,
    /// It stated the version. Until it has, it is sent nothing.
    pub(crate) versioned: bool,
    pub(crate) stream: UnixStream,
    pub(crate) input: Unread,
    pub(crate) output: Vec<u8>,
    /// The socket is watched for room to write.
    pub(crate) writing: bool,
    /// The snapshot it was last sent as an event.
    pub(crate) told: Option<String>,
    /// The active allowances, turn uses, active uses, active capture streams JSON,
    /// and global stop flag last sent as a `shares_changed` event.
    pub(crate) told_shares: (String, String, String, String, bool),
    /// The threads whose asks wait, last sent as an `asks` event.
    pub(crate) told_asks: Option<Vec<String>>,
    /// YOLO mode and the threads' root allowances, last sent as a `root`
    /// event.
    pub(crate) told_root: crate::model::ask::RootState,
    /// What it is sent while its `lock` waits for the displays to show the
    /// session locked, from that `lock`'s reply on, and the timer that ends
    /// the wait (see `lock.rs`).
    pub(crate) held: Option<(Vec<u8>, TimerId)>,
}

impl ControlConnection {
    /// Whether it is sent events: the shell's, once it has stated the
    /// version.
    pub(crate) fn hears_events(&self) -> bool {
        self.versioned && self.kind == ChannelKind::Shell
    }
}

#[derive(Default)]
pub(crate) struct Controls {
    pub(crate) listener: Option<ControlListener>,
    /// The unlock authority's listener, where one is named.
    pub(crate) authority: Option<ControlListener>,
    pub(crate) connections: HashMap<u64, ControlConnection>,
    pub(crate) next: u64,
}
