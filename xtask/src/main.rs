// SPDX-License-Identifier: MIT
//! Workspace maintenance CLI (`cargo run -p xtask`).

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None | Some("check") if args.next().is_none() => {}
        _ => {
            eprintln!("usage: xtask [check]");
            return ExitCode::FAILURE;
        }
    }

    let Some(root) = xtask::repo_root() else {
        eprintln!("failed to resolve repository root");
        return ExitCode::FAILURE;
    };

    match xtask::check_repo(&root) {
        Ok(()) => {
            println!("xtask: workspace layering and hygiene checks passed");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for err in errors {
                eprintln!("error: {err}");
            }
            ExitCode::FAILURE
        }
    }
}
