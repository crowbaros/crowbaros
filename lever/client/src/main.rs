//! The `crowbar-agent` program: the library's `run`, and nothing else.

use std::process::ExitCode;

fn main() -> ExitCode {
    crowbar_agent::run()
}
