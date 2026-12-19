// SPDX-License-Identifier: MIT

use crowbar_protocol::launcher::{Done, PersonRequest, Reply, person_socket};
use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::zvariant::Value;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Notice {
    Review,
    Received(String),
}

pub(super) fn start(uid: u32) -> io::Result<SyncSender<Notice>> {
    let (sender, receiver) = sync_channel(16);
    std::thread::Builder::new()
        .name("transfer-desktop".into())
        .spawn(move || {
            for notice in receiver {
                match notice {
                    Notice::Review => launch(uid),
                    Notice::Received(alias) => {
                        let _ = notify(&alias);
                    }
                }
            }
        })?;
    Ok(sender)
}

fn launch(uid: u32) {
    let request = PersonRequest::Launch {
        desktop: "/usr/share/applications/com.crowbaros.Transfer.desktop".into(),
        args: Vec::new(),
    };
    let timeout = Duration::from_secs(2);
    let _: Result<Reply<Done>, _> =
        crowbar_ipc::line::line_exchange_with_timeouts(&person_socket(uid), &request, 65536, timeout, timeout);
}

fn notify(alias: &str) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let actions: [&str; 0] = [];
    let hints = HashMap::<&str, Value<'_>>::new();
    let body = format!("Received a transfer from {alias}.");
    bus.call_method(
        Some(crowbar_protocol::notifications::BUS_NAME),
        crowbar_protocol::notifications::OBJECT_PATH,
        Some(crowbar_protocol::notifications::BUS_NAME),
        "Notify",
        &(
            "Transfer",
            0u32,
            "",
            "Transfer complete",
            body,
            actions.as_slice(),
            hints,
            -1i32,
        ),
    )?;
    Ok(())
}
