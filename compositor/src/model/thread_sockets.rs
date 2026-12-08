use std::{collections::HashMap, os::unix::net::UnixListener, path::PathBuf};

use crate::model::ids::ClientId;

pub(crate) struct ThreadSocket {
    pub id: u64,
    pub thread_id: String,
    pub owner_client: ClientId,
    pub owner_object: u32,
    pub path: PathBuf,
    pub listener: UnixListener,
}

#[derive(Default)]
pub(crate) struct ThreadSockets {
    /// Directory where per-thread sockets are created (typically `<agent-dir>/threads`).
    pub dir: Option<PathBuf>,
    /// Allowed peer UID for per-thread sockets (`--apps-uid`).
    pub uid: u32,
    pub next_id: u64,
    pub sockets: HashMap<u64, ThreadSocket>,
}
