//! OpenCode-specific sign-in and first-run Model onboarding.
//!
//! Isolated from the harness-agnostic session driver in `talk.rs` so future
//! harness onboarding flows can live alongside or replace this cleanly.

use crate::connection::{Connection, Happening, Typing};
use crate::render::refused;
use crate::talk::Ended;
use crowbar_ipc::protocol::{ClientRequest, Reply};
use std::io::{Result, Write, stderr};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitCode};

/// Runs OpenCode's own sign-in directly in this terminal. Lever holds no
/// credential and relays none.
fn run_opencode_login() -> ExitCode {
    match Command::new("opencode").args(["auth", "login"]).status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) if status.signal() == Some(libc::SIGINT) => ExitCode::from(130),
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("crowbar-agent: could not run `opencode auth login`: {err}.");
            ExitCode::FAILURE
        }
    }
}

/// `crowbar-agent login`: runs OpenCode's own sign-in in this terminal, and if
/// Lever is reachable refreshes its Model list afterwards.
pub fn login() -> ExitCode {
    let code = run_opencode_login();
    if code == ExitCode::SUCCESS
        && let Ok(mut lever) = Connection::connect()
    {
        let _ = lever.request(&ClientRequest::CheckInstances { id: None });
        let _ = lever.request(&ClientRequest::Models {
            instance: None,
            refresh: true,
            include_hidden: false,
        });
    }
    code
}

/// Before starting a fresh interactive thread, checks whether any Model is
/// available. When OpenCode's free hosted Models are off and no provider is
/// signed in, offers the choice on a terminal: enable free hosted Models, or
/// sign in. Non-interactive (piped) input is never read as a choice.
pub fn ensure_model_choice(lever: &mut Connection, instance: Option<&str>, interactive: bool) -> Result<Option<Ended>> {
    let inst_owned = instance.map(str::to_string);
    let reply = lever.request(&ClientRequest::Models {
        instance: inst_owned.clone(),
        refresh: false,
        include_hidden: false,
    })?;
    if refused(&reply).is_some() {
        return Ok(Some(Ended::Failed));
    }
    let Reply::Models(offer) = reply else {
        return Ok(None);
    };
    if !offer.supported || !offer.models.is_empty() {
        return Ok(None);
    }

    if !interactive {
        eprintln!("crowbar-agent: No Model is available. Run `crowbar-agent free-models on` or `crowbar-agent login`.");
        return Ok(Some(Ended::Failed));
    }

    eprintln!("No Model is available yet. Choose how to connect:");
    eprintln!("  1. Use OpenCode's free hosted Models (requests go to OpenCode's makers)");
    eprintln!("  2. Sign in to a provider (`opencode auth login`)");
    eprint!("Choice [1/2]: ");
    let _ = stderr().flush();

    let choice = loop {
        match lever.next(Typing::Wanted)? {
            Happening::Line(line) => break line,
            Happening::EndOfInput => {
                eprintln!();
                eprintln!(
                    "crowbar-agent: No Model is available. Run `crowbar-agent free-models on` or `crowbar-agent login`."
                );
                return Ok(Some(Ended::Failed));
            }
            Happening::Interrupt => {
                eprintln!();
                return Ok(Some(Ended::Stopped));
            }
            Happening::Server(_) => continue,
        }
    };

    match choice.trim() {
        "1" => {
            let reply = lever.request(&ClientRequest::SetFreeModels {
                instance: inst_owned.clone(),
                enabled: true,
            })?;
            if refused(&reply).is_some() {
                return Ok(Some(Ended::Failed));
            }
            eprintln!("Enabled OpenCode's free hosted Models.");
            let refreshed = lever.request(&ClientRequest::Models {
                instance: inst_owned.clone(),
                refresh: true,
                include_hidden: false,
            })?;
            if refused(&refreshed).is_some() {
                return Ok(Some(Ended::Failed));
            }
            let now_has_models = matches!(refreshed, Reply::Models(ref o) if !o.models.is_empty());
            if !now_has_models {
                eprintln!("crowbar-agent: No Model is available after enabling free hosted Models.");
                return Ok(Some(Ended::Failed));
            }
            Ok(None)
        }
        "2" => {
            let code = run_opencode_login();
            if code == ExitCode::from(130) {
                return Ok(Some(Ended::Stopped));
            }
            if code != ExitCode::SUCCESS {
                return Ok(Some(Ended::Failed));
            }
            let refreshed = lever.request(&ClientRequest::Models {
                instance: inst_owned,
                refresh: true,
                include_hidden: false,
            })?;
            if refused(&refreshed).is_some() {
                return Ok(Some(Ended::Failed));
            }
            let now_has_models = matches!(refreshed, Reply::Models(ref o) if !o.models.is_empty());
            if !now_has_models {
                eprintln!("crowbar-agent: No Model is available after sign-in.");
                return Ok(Some(Ended::Failed));
            }
            Ok(None)
        }
        _ => {
            eprintln!("crowbar-agent: No Model chosen. Run `crowbar-agent free-models on` or `crowbar-agent login`.");
            Ok(Some(Ended::Failed))
        }
    }
}
