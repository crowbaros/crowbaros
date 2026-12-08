// SPDX-License-Identifier: MIT
//! Workspace maintenance CLI (`cargo run -p xtask`).

use std::process::ExitCode;

use xtask::Ratchet;

const USAGE: &str = "usage: xtask [check | shared | knots [--prune] | fields [--prune]]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(root) = xtask::repo_root() else {
        eprintln!("failed to resolve repository root");
        return ExitCode::FAILURE;
    };
    match args.as_slice() {
        [] | ["check"] => check(&root),
        ["shared"] => shared(&root),
        ["knots"] => ratchet(&root, Ratchet::StructKnots, false),
        ["knots", "--prune"] => ratchet(&root, Ratchet::StructKnots, true),
        ["fields"] => ratchet(&root, Ratchet::ServiceFields, false),
        ["fields", "--prune"] => ratchet(&root, Ratchet::ServiceFields, true),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn check(root: &std::path::Path) -> ExitCode {
    match xtask::check_repo(root) {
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

fn shared(root: &std::path::Path) -> ExitCode {
    match xtask::shared_types(root) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn ratchet(root: &std::path::Path, ratchet: Ratchet, prune: bool) -> ExitCode {
    let (file, source) = match xtask::ratchet_source(root, ratchet, prune) {
        Ok(found) => found,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    if !prune {
        print!("{source}");
        return ExitCode::SUCCESS;
    }
    match std::fs::write(root.join(file), source) {
        Ok(()) => {
            println!("xtask: pruned {file}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: failed to write {file}: {err}");
            ExitCode::FAILURE
        }
    }
}
