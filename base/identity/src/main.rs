// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

mod authority;

use authority::{Authority, NAME, PATH, caller_on_the_bus};
use crowbar_ipc::identity_check::SOCKET;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::fdo::RequestNameFlags;

const BUS_POLL: Duration = Duration::from_millis(500);

fn main() -> ExitCode {
    match serve() {
        Ok(()) => {
            println!("IDENTITY the system bus went: stopping");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("crowbar-identity: {error}");
            ExitCode::FAILURE
        }
    }
}

fn serve() -> zbus::Result<()> {
    let connection = Connection::system()?;
    let bus = connection.clone();
    let authority = Authority::new(Path::new(SOCKET), move |sender| caller_on_the_bus(&bus, sender));
    connection.object_server().at(PATH, authority)?;
    connection.request_name_with_flags(NAME, RequestNameFlags::ReplaceExisting | RequestNameFlags::DoNotQueue)?;
    println!("IDENTITY serving name={NAME}");
    while !connection.is_closed() {
        std::thread::park_timeout(BUS_POLL);
    }
    Ok(())
}
