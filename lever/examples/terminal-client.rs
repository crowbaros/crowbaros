//! `crowbar-agent` as a program built with Lever's tests, which start it
//! against the Lever they test.

use std::process::ExitCode;

fn main() -> ExitCode {
    crowbar_agent::run()
}
