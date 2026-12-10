//! `crowbar-agent`: the person's way to the Agent from any terminal. It is a
//! client of Lever's person socket (`lever/README.md`): it never starts Lever
//! or a harness, holds no thread of its own, and keeps no credential.
//!
//! `unsafe` code lives in `sys` alone.

mod cli;
mod commands;
mod connection;
mod ended;
mod onboarding;
mod render;
#[expect(
    unsafe_code,
    reason = "multi-fd poll, SIGINT pipe, FIONREAD, and non-blocking read use libc"
)]
mod sys;
mod talk;

use cli::{Command, USAGE, command};
use connection::{Connection, Unconnected};
use ended::Ended;
use std::process::ExitCode;

/// Runs `crowbar-agent` on this process's arguments, terminal, and standard
/// streams, and returns its exit status.
pub fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let asked = match command(&args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("crowbar-agent {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Login { instance }) => return onboarding::login(instance.as_deref()),
        Ok(asked) => asked,
        Err(why) => {
            eprintln!("crowbar-agent: {why}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut lever = match Connection::connect() {
        Ok(lever) => lever,
        Err(Unconnected::Interrupted) => return ExitCode::from(130),
        Err(Unconnected::Why(why)) => {
            eprintln!("crowbar-agent: {why}");
            return ExitCode::FAILURE;
        }
    };
    let ended = match &asked {
        Command::Talk {
            resumed,
            instance,
            model,
            mode,
        } => talk::repl(
            &mut lever,
            resumed.as_deref(),
            instance.as_deref(),
            model.as_deref(),
            mode.as_deref(),
        ),
        Command::Once {
            resumed,
            instance,
            model,
            mode,
            message,
        } => talk::once(
            &mut lever,
            resumed.as_deref(),
            instance.as_deref(),
            model.as_deref(),
            mode.as_deref(),
            message,
        ),
        Command::SetModel {
            thread,
            instance,
            model,
        } => commands::set_model(&mut lever, thread, instance.as_deref(), model),
        Command::SetMode { thread, mode } => commands::set_mode(&mut lever, thread, mode),
        Command::SetEffort { thread, effort } => commands::set_effort(&mut lever, thread, effort),
        Command::Answer {
            thread,
            request,
            answer,
        } => commands::answer(&mut lever, thread, request, answer),
        Command::Unqueue { thread, queued } => commands::unqueue(&mut lever, thread, queued),
        Command::MakeProject {
            thread,
            name,
            place,
            path,
        } => commands::make_project(&mut lever, thread, name.as_deref(), place.as_deref(), path.as_deref()),
        Command::DefaultMode { mode } => commands::default_mode(&mut lever, mode.as_deref()),
        Command::DefaultStart { update } => commands::default_start(&mut lever, update.clone()),
        Command::Harnesses => commands::harnesses(&mut lever),
        Command::HarnessesCheck { instance } => commands::harnesses_check(&mut lever, instance.as_deref()),
        Command::HarnessesAdd(opts) => commands::harnesses_add(&mut lever, opts),
        Command::HarnessesSet(opts) => commands::harnesses_set(&mut lever, opts),
        Command::HarnessesRemove { id } => commands::harnesses_remove(&mut lever, id),
        Command::HarnessesReset { id } => commands::harnesses_reset(&mut lever, id),
        Command::Lifecycle { op, thread } => commands::lifecycle(&mut lever, op, thread),
        Command::List => commands::list(&mut lever),
        Command::Stop { thread } => commands::stop(&mut lever, thread),
        Command::Models { instance } => commands::models(&mut lever, instance.as_deref()),
        Command::Efforts { instance, model } => commands::efforts(&mut lever, instance.as_deref(), model),
        Command::Commands { instance } => commands::commands(&mut lever, instance.as_deref()),
        Command::Waits => commands::waits(&mut lever),
        Command::EndWait { wait } => commands::end_wait(&mut lever, wait),
        Command::FreeModels { instance, enabled } => commands::free_models(&mut lever, instance.as_deref(), *enabled),
        Command::Status => commands::status(&mut lever),
        Command::Login { .. } | Command::Help | Command::Version => Ok(Ended::Done),
    };
    const {
        assert!(128 + libc::SIGINT == 130);
    }
    match ended {
        Ok(Ended::Done) => ExitCode::SUCCESS,
        Ok(Ended::Failed | Ended::Refused) => ExitCode::FAILURE,
        // 128 + SIGINT: conventional exit status for Ctrl-C interruption.
        Ok(Ended::Stopped) => ExitCode::from(130),
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => ExitCode::from(130),
        Err(error) => {
            eprintln!("crowbar-agent: Lever went away: {error}.");
            ExitCode::FAILURE
        }
    }
}
