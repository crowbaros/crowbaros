// SPDX-License-Identifier: MIT

use crate::sys::{self, Account};
use crowbar_actions::{time_format::TimeFormatPaths, watch::TimeFormatWatcher};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{Reply, TimeFormatSnapshot};
use std::{io::Read, net::Shutdown, os::unix::net::UnixStream};

struct Feed(UnixStream);

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

pub(super) fn serve(person: &Account, mut stream: UnixStream) {
    if sys::uid() != person.uid {
        return;
    }
    let (Ok(output), Ok(())) = (stream.try_clone(), stream.set_read_timeout(None)) else {
        return;
    };
    let paths = TimeFormatPaths::in_dir(crowbar_fs::person_config_dir(&person.dir));
    let mut feed = Feed(output);
    let Ok(_watch) = TimeFormatWatcher::spawn_with(paths, move |next| {
        let reply = match next {
            Ok(format) => Reply::Accepted(TimeFormatSnapshot { format }),
            Err(_) => Reply::refused("Time format settings unavailable."),
        };
        write_json_line(&mut feed.0, &reply).is_ok()
    }) else {
        return;
    };
    let _ = stream.read(&mut [0]);
}
