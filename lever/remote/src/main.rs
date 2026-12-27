// SPDX-License-Identifier: MIT

use std::{path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if !rustix::process::geteuid().is_root()
        && let Some(home) = home.filter(|path| path.is_absolute())
        && crowbar_remote::run(&home).is_ok()
    {
        ExitCode::SUCCESS
    } else {
        eprintln!("Could not start remote access. Check the account, remote settings and local port.");
        ExitCode::FAILURE
    }
}
