// SPDX-License-Identifier: MIT

use crate::{
    feed::Feed,
    sys::{self, Account},
};
use crowbar_actions::{job::Jobs, software::updates::UpdatesWatcher};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{Reply, UpdatesSnapshot};
use std::{io::Read, os::unix::net::UnixStream};

pub(super) fn serve(person: &Account, mut stream: UnixStream) {
    if sys::uid() != person.uid {
        return;
    }
    let (Ok(output), Ok(())) = (stream.try_clone(), stream.set_read_timeout(None)) else {
        return;
    };
    let mut feed = Feed(output);
    let Ok(_watch) = UpdatesWatcher::spawn_with(Jobs::of(&person.dir), move |ready| {
        let ready = u32::try_from(ready).unwrap_or(u32::MAX);
        write_json_line(&mut feed.0, &Reply::Accepted(UpdatesSnapshot { ready })).is_ok()
    }) else {
        return;
    };
    let _ = stream.read(&mut [0]);
}
