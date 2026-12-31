//! `crowbar-agent`: the person's way to the Agent from any terminal. It is a
//! client of Lever's person socket (`lever/README.md`): it never starts Lever
//! or a harness, holds no thread of its own, and keeps no credential.
//!
//! `unsafe` code lives in `sys` alone.

mod cli;
mod commands;
mod connection;
mod ended;
mod files_before;
mod fleet;
mod home;
mod integration;
mod links;
mod notes;
mod onboarding;
mod places;
mod render;
#[expect(
    unsafe_code,
    reason = "multi-fd poll, SIGINT pipe, FIONREAD, and non-blocking read use libc"
)]
mod sys;
mod talk;
mod thread_choice;

use cli::{Command, USAGE, command};
use connection::{Connection, FellBehind, Unconnected};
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
        Ok(Command::HomeHelp) => {
            println!("{}", home::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Command::FleetHelp) => {
            println!("{}", fleet::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Home { mut request, json }) => {
            if let Err(why) = home::input(&mut request) {
                eprintln!("crowbar-agent: {why}");
                return ExitCode::from(2);
            }
            Command::Home { request, json }
        }
        Ok(Command::Version) => {
            println!("crowbar-agent {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Login { instance }) => return onboarding::login(instance.as_deref()),
        Ok(asked) => asked,
        Err(why) => {
            let usage = match args.first().map(String::as_str) {
                Some("home") => home::USAGE,
                Some("fleet") => fleet::USAGE,
                _ => USAGE,
            };
            eprintln!("crowbar-agent: {why}\n{usage}");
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
            delegate,
            message,
        } => talk::once(
            &mut lever,
            resumed.as_deref(),
            instance.as_deref(),
            model.as_deref(),
            mode.as_deref(),
            delegate.as_deref(),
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
        Command::Home { request, json } => home::execute(&mut lever, request, *json),
        Command::Fleet(action) => fleet::execute(&mut lever, action),
        Command::HomeProjects => home::projects(&mut lever),
        Command::Harnesses => commands::harnesses(&mut lever),
        Command::HarnessesCheck { instance } => commands::harnesses_check(&mut lever, instance.as_deref()),
        Command::HarnessesAdd(opts) => commands::harnesses_add(&mut lever, opts),
        Command::HarnessesSet(opts) => commands::harnesses_set(&mut lever, opts),
        Command::HarnessesRemove { id } => commands::harnesses_remove(&mut lever, id),
        Command::HarnessesReset { id } => commands::harnesses_reset(&mut lever, id),
        Command::Lifecycle { op, thread } => commands::lifecycle(&mut lever, op, thread),
        Command::List => commands::list(&mut lever),
        Command::Activity(query) => commands::activity(&mut lever, query),
        Command::Decisions => commands::decisions(&mut lever),
        Command::Projects => commands::projects(&mut lever),
        Command::Notes(request) => notes::execute(&mut lever, request),
        Command::Copies(request) => places::copies(&mut lever, request),
        Command::Integrate(request) => integration::run(&mut lever, request),
        Command::RemoveCopy(target) => commands::remove_copy(&mut lever, target),
        Command::FilesBefore(request) => files_before::preview(&mut lever, request),
        Command::RestoreFiles(request) => files_before::restore(&mut lever, request),
        Command::Goals(request) => talk::project::goals::execute(&mut lever, request),
        Command::Project(request) => talk::project::open(&mut lever, request.clone()),
        Command::Launch(request) => commands::launch(&mut lever, request.clone()),
        Command::Stop { thread } => commands::stop(&mut lever, thread, None),
        Command::Subagent { thread, id } => talk::subagent::open(&mut lever, thread, id),
        Command::ControlSubagent { thread, id, run, text } => {
            talk::subagent::control(&mut lever, thread, id, *run, text.as_deref())
        }
        Command::StopRunning { thread, act } => commands::stop_command(&mut lever, thread, act),
        Command::WithdrawTask { thread, task } => commands::withdraw_task(&mut lever, thread, task),
        Command::StopGroup { thread, group } => commands::stop(&mut lever, thread, Some(group)),
        Command::GroupActivity { thread, group, action } => {
            commands::group_activity(&mut lever, thread, group, *action)
        }
        Command::Modes { instance } => commands::modes(&mut lever, instance.as_deref()),
        Command::Models { instance } => commands::models(&mut lever, instance.as_deref()),
        Command::Retry { thread, choice } => talk::retry(&mut lever, thread, choice),
        Command::Tasks { thread } => commands::tasks(&mut lever, thread),
        Command::Versions(request) => commands::versions(&mut lever, request),
        Command::Recover { thread, group, action } => commands::recover(&mut lever, thread, group.as_deref(), action),
        Command::Promote { thread } => commands::promote(&mut lever, thread),
        Command::Delegate(request) => commands::delegate(&mut lever, request.clone()),
        Command::Targets { thread, instance } => commands::targets(&mut lever, thread, instance.as_deref()),
        Command::SetSwitch { thread, switch, on } => commands::set_switch(&mut lever, thread, switch, *on),
        Command::Switches { instance, model } => commands::switches(&mut lever, instance.as_deref(), model),
        Command::Efforts { instance, model } => commands::efforts(&mut lever, instance.as_deref(), model),
        Command::Commands { instance, thread } => {
            commands::commands(&mut lever, instance.as_deref(), thread.as_deref())
        }
        Command::Waits => commands::waits(&mut lever),
        Command::EndWait { wait } => commands::end_wait(&mut lever, wait),
        Command::FreeModels { instance, enabled } => commands::free_models(&mut lever, instance.as_deref(), *enabled),
        Command::CapabilityStatus { json } => commands::capability_status(&mut lever, *json),
        Command::GenerateImage(args) => commands::generate_image(&mut lever, args),
        Command::Status => commands::status(&mut lever),
        Command::Login { .. } | Command::Help | Command::HomeHelp | Command::FleetHelp | Command::Version => {
            Ok(Ended::Done)
        }
    };
    const {
        assert!(128 + libc::SIGINT == 130);
    }
    match ended {
        Ok(Ended::Done) => ExitCode::SUCCESS,
        Ok(Ended::Failed | Ended::Refused | Ended::ProjectChanged) => ExitCode::FAILURE,
        // 128 + SIGINT: conventional exit status for Ctrl-C interruption.
        Ok(Ended::Stopped) => ExitCode::from(130),
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => ExitCode::from(130),
        Err(error) => match error.get_ref().and_then(|why| why.downcast_ref::<FellBehind>()) {
            Some(behind) => {
                eprintln!("crowbar-agent: {}", fell_behind(behind));
                ExitCode::from(75)
            }
            None => {
                eprintln!("crowbar-agent: Lever went away: {error}.");
                ExitCode::FAILURE
            }
        },
    }
}

/// What the person is told when Lever closed the connection because this
/// client fell behind.
fn fell_behind(behind: &FellBehind) -> String {
    let picked_up = match behind.threads.as_slice() {
        [] => "Each thread's record keeps all of it: `crowbar-agent --list` shows them.".to_string(),
        [thread] => format!(
            "Thread {} goes on working, and its record keeps all of it: `crowbar-agent --resume {}` picks it up.",
            connection::plain(thread),
            connection::plain(thread)
        ),
        threads => {
            let ids: Vec<String> = threads
                .iter()
                .map(|thread| connection::plain(thread).into_owned())
                .collect();
            format!(
                "Threads {} go on working, and their records keep all of it: `crowbar-agent --resume ID` picks one up.",
                ids.join(", ")
            )
        }
    };
    format!(
        "Lever closed the connection: this client fell behind reading what the Agent sent, and Lever does not hold the Agent back for it. {picked_up}"
    )
}
