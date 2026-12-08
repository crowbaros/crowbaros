use std::os::unix::net::UnixListener;

use crate::identity::Identity;

pub(crate) struct PathListener {
    pub(crate) listener: UnixListener,
    pub(crate) uid: u32,
    pub(crate) identity: Identity,
}
