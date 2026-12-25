// SPDX-License-Identifier: MIT

use std::{net::Shutdown, os::unix::net::UnixStream};

pub(super) struct Feed(pub(super) UnixStream);

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}
