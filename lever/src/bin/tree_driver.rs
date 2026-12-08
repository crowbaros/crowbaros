//! `crowbar-tree-driver`: Lever's tree bridge alone, for the lab's compositor
//! check. Base installs it only in an image built with the lab account.

#![deny(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [manager, listen] = args.as_slice() else {
        eprintln!("usage: crowbar-tree-driver <fulcrum-agent-socket> <listen-socket>");
        return ExitCode::from(2);
    };
    if let Err(err) = crowbar_lever::tree::driver::run(PathBuf::from(manager), Path::new(listen)) {
        eprintln!("crowbar-tree-driver: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
