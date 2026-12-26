// SPDX-License-Identifier: MIT
//! The `crowbar` command: thin CLI face on `crowbar-actions`.

mod cli_flags;
mod cli_help;
mod quote;
#[expect(
    unsafe_code,
    reason = "sigaction, the handler's write to its wake pipe, and re-raising a caught signal use libc"
)]
mod terminal;

use cli_flags::{parse_action_flags, split_flag};
use cli_help::{action_help, usage};
use crowbar_actions::appearance::AppearancePaths;
use crowbar_actions::apps::{FolderApps, open_web_app};
use crowbar_actions::describe::{ActionId, describe, describe_only};
use crowbar_actions::dispatch::{DispatchContext, format_human, prepare_json, run_json_streaming_in};
use crowbar_actions::error::ActionError;
use crowbar_actions::fulcrum::SocketFulcrumBridge;
use crowbar_actions::idle_art::IdleArtPaths;
use crowbar_actions::input::InputPaths;
use crowbar_actions::job::JOB_ENV;
use crowbar_actions::packs::Packs;
use crowbar_actions::power::PowerPaths;
use crowbar_actions::root_helper;
use crowbar_actions::software::app_job;
use crowbar_actions::spelling::SpellingPaths;
use crowbar_actions::system_copy::SystemCopies;
use crowbar_actions::time_format::TimeFormatPaths;
use crowbar_actions::vendor_apps::drawing;
use crowbar_actions::windows::SocketWindows;
use crowbar_actions::windows::placement::WindowsPaths;
use crowbar_actions::zone_suggestions::ZoneSuggestionsPaths;
use crowbar_ipc::root_helper::OutputStream;
use crowbar_protocol::lever::action_tool_name;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::process::ExitCode;

const MAX_INPUT_BYTES: u64 = 256 * 1024;

fn action_parts(positionals: &[String]) -> (&str, &str) {
    match positionals {
        [thing, group, act] if thing == "windows" && group == "placement" => ("windows placement", act),
        [thing, act] => (thing, act),
        _ => ("", ""),
    }
}

fn naming_the_tool(id: ActionId, error: ActionError) -> ActionError {
    if error != ActionError::settings_hidden() {
        return error;
    }
    let tool = action_tool_name(id.thing(), id.act());
    ActionError::new(
        error.kind,
        format!("This command cannot see the person's settings here, so use the Crowbar tool {tool} instead."),
    )
}

fn read_stdin_json() -> Result<Value, ActionError> {
    let mut buf = Vec::new();
    io::stdin()
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ActionError::io(format!("Failed to read --input from stdin: {e}")))?;
    if buf.len() as u64 > MAX_INPUT_BYTES {
        return Err(ActionError::invalid_input("JSON input exceeds the 256 KiB limit."));
    }
    serde_json::from_slice(&buf).map_err(|e| ActionError::invalid_input(format!("Invalid JSON input: {e}")))
}

fn run(raw_args: &[String]) -> Result<(String, bool), (ActionError, bool)> {
    let json_requested = raw_args
        .iter()
        .take_while(|a| a.as_str() != "--")
        .any(|a| a == "--json");
    if raw_args.is_empty() {
        return Err((ActionError::invalid_input(usage().trim_end()), json_requested));
    }

    let mut positionals: Vec<String> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let mut want_help = false;
    let mut want_version = false;
    let mut want_prepared = false;
    let mut input_arg: Option<String> = None;
    let mut seen_action_flag = false;
    let mut after_double_dash = false;

    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        if after_double_dash {
            rest.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--" && positionals.len() == 2 {
            after_double_dash = true;
            rest.push(arg.clone());
            i += 1;
            continue;
        }
        let (flag, inline_val) = split_flag(arg);
        match flag {
            "--json" if inline_val.is_none() => {
                i += 1;
            }
            "--help" | "-h" if inline_val.is_none() => {
                want_help = true;
                i += 1;
            }
            "--version" | "-V" if inline_val.is_none() => {
                want_version = true;
                i += 1;
            }
            "--prepare" if inline_val.is_none() => {
                want_prepared = true;
                i += 1;
            }
            "--input" => {
                let val = if let Some(v) = inline_val {
                    v.to_string()
                } else {
                    i += 1;
                    let Some(next) = raw_args.get(i) else {
                        return Err((ActionError::invalid_input("Missing value for --input."), json_requested));
                    };
                    next.clone()
                };
                if input_arg.is_some() {
                    return Err((
                        ActionError::invalid_input("--input may only be specified once."),
                        json_requested,
                    ));
                }
                input_arg = Some(val);
                i += 1;
            }
            _ => {
                if arg.starts_with('-') {
                    seen_action_flag = true;
                }
                let is_subcommand_word = !seen_action_flag
                    && ((positionals.is_empty() && arg == "describe")
                        || ((positionals.len() < 2
                            || (positionals.len() == 2
                                && positionals[0] == "windows"
                                && positionals[1] == "placement"))
                            && !arg.starts_with('-')
                            && positionals.first().map(String::as_str) != Some("describe")));
                if is_subcommand_word {
                    positionals.push(arg.clone());
                } else {
                    rest.push(arg.clone());
                }
                i += 1;
            }
        }
    }

    if want_version {
        if !positionals.is_empty() || !rest.is_empty() || input_arg.is_some() {
            return Err((
                ActionError::invalid_input("--version takes no other arguments."),
                json_requested,
            ));
        }
        return Ok((format!("crowbar {}", env!("CARGO_PKG_VERSION")), json_requested));
    }

    if want_help {
        let (thing, act) = action_parts(&positionals);
        if let Some(id) = ActionId::from_parts(thing, act) {
            return Ok((action_help(id).trim_end().to_string(), false));
        }
        return Ok((usage().trim_end().to_string(), false));
    }

    if positionals.first().map(String::as_str) == Some("describe") {
        if seen_action_flag || input_arg.is_some() {
            return Err((
                ActionError::invalid_input("Usage: crowbar describe [<thing> [<act>]]"),
                json_requested,
            ));
        }
        let catalog = if rest.is_empty() {
            describe()
        } else {
            describe_only(&rest).map_err(|e| (e, json_requested))?
        };
        let encoded =
            serde_json::to_string(&catalog).map_err(|e| (ActionError::internal(e.to_string()), json_requested))?;
        return Ok((encoded, true));
    }

    if positionals.len() < 2 {
        return Err((
            ActionError::invalid_input(format!(
                "Expected '<thing> <act>' or 'describe'.\n\n{}",
                usage().trim_end()
            )),
            json_requested,
        ));
    }

    let (thing, act) = action_parts(&positionals);
    let Some(id) = ActionId::from_parts(thing, act) else {
        return Err((
            ActionError::invalid_input(format!(
                "Unknown action '{thing} {act}'. Run 'crowbar --help' to list the actions."
            )),
            json_requested,
        ));
    };

    let args_value = if let Some(raw_input) = input_arg {
        if !rest.is_empty() {
            return Err((
                ActionError::invalid_input("Do not mix --input with action flags."),
                json_requested,
            ));
        }
        if raw_input == "-" {
            read_stdin_json().map_err(|e| (e, json_requested))?
        } else {
            serde_json::from_str(&raw_input).map_err(|e| {
                (
                    ActionError::invalid_input(format!("Invalid JSON input: {e}")),
                    json_requested,
                )
            })?
        }
    } else {
        parse_action_flags(id, &rest).map_err(|e| (e, json_requested))?
    };

    let refused = |error| (naming_the_tool(id, error), json_requested);
    let appearance_paths = match id {
        ActionId::AppearanceGet
        | ActionId::AppearanceSet
        | ActionId::AppearanceUndo
        | ActionId::AppearanceSync
        | ActionId::AppearanceReset
        | ActionId::ThemeShow
        | ActionId::ThemeCreate
        | ActionId::ThemeEdit
        | ActionId::ThemeReset
        | ActionId::ThemeDelete
        | ActionId::ThemeRestore
        | ActionId::ThemeExport
        | ActionId::ThemeInstall
        | ActionId::ThemeDownload
        | ActionId::ThemeUpdate
        | ActionId::ThemeArtwork
        | ActionId::ThemeList
        | ActionId::ThemeFavorite
        | ActionId::ThemeMarketplace
        | ActionId::ThemeApply
        | ActionId::ThemePreview
        | ActionId::ThemeCancel
        | ActionId::WallpaperSet
        | ActionId::WallpaperNext
        | ActionId::WallpaperPin
        | ActionId::WallpaperFollow
        | ActionId::WallpaperList
        | ActionId::WallpaperAdd
        | ActionId::WallpaperRemove
        | ActionId::WallpaperAdjust => Some(AppearancePaths::for_user().map_err(refused)?),
        _ => None,
    };
    let packs = match id {
        ActionId::FontsList
        | ActionId::FontsInstall
        | ActionId::FontsAdd
        | ActionId::FontsRemove
        | ActionId::IconPacksList
        | ActionId::IconPacksInstall
        | ActionId::IconPacksRemove
        | ActionId::AppearanceSet => Some(Packs::for_person().map_err(refused)?),
        _ => None,
    };
    let default_apps_paths = match id {
        ActionId::DefaultAppsGet | ActionId::DefaultAppsSet => Some(FolderApps::for_user().map_err(refused)?),
        _ => None,
    };
    let spelling_paths = match id {
        ActionId::SpellingGet | ActionId::SpellingSet | ActionId::SpellingAdd | ActionId::SpellingRemove => {
            Some(SpellingPaths::for_user().map_err(refused)?)
        }
        _ => None,
    };
    let time_format_paths = match id {
        ActionId::TimeFormatGet | ActionId::TimeFormatSet => Some(TimeFormatPaths::for_user().map_err(refused)?),
        _ => None,
    };
    let zone_suggestions_paths = match id {
        ActionId::ZoneSuggestionsGet | ActionId::ZoneSuggestionsSet => {
            Some(ZoneSuggestionsPaths::for_user().map_err(refused)?)
        }
        _ => None,
    };
    let input_paths = match id {
        ActionId::InputGet | ActionId::InputSet => Some(InputPaths::for_user().map_err(refused)?),
        _ => None,
    };
    let power_paths = match id {
        ActionId::PowerGet | ActionId::PowerSet => Some(PowerPaths::for_user().map_err(refused)?),
        _ => None,
    };
    let windows_paths = match id {
        ActionId::WindowsPlacementGet
        | ActionId::WindowsPlacementSet
        | ActionId::WindowsPlacementCapture
        | ActionId::WindowsPlacementReset => Some(WindowsPaths::for_user().map_err(refused)?),
        _ => None,
    };
    let idle_art_paths = match id {
        ActionId::IdleArtGet | ActionId::IdleArtSet | ActionId::IdleArtDisable => {
            Some(IdleArtPaths::for_user().map_err(refused)?)
        }
        _ => None,
    };
    let system_copies = match id {
        ActionId::SystemCopyCreate
        | ActionId::SystemCopyList
        | ActionId::SystemCopyRun
        | ActionId::SystemCopyChanges
        | ActionId::SystemCopyApply
        | ActionId::SystemCopyDiscard => Some(SystemCopies::for_caller().map_err(refused)?),
        _ => None,
    };
    let fulcrum = SocketFulcrumBridge::from_env();
    let windows = SocketWindows::from_env();
    let socket = root_helper::default_socket_path();
    let _signals = if matches!(
        id,
        ActionId::GitClone
            | ActionId::ThemeCreate
            | ActionId::FontsInstall
            | ActionId::IconPacksInstall
            | ActionId::ThemeMarketplace
            | ActionId::ThemeInstall
            | ActionId::ThemeDownload
            | ActionId::ThemeUpdate
            | ActionId::ThemeArtwork
            | ActionId::SystemCopyCreate
            | ActionId::SystemCopyRun
            | ActionId::SystemCopyChanges
            | ActionId::SystemCopyDiscard
    ) {
        Some(terminal::CaughtSignals::catch().ok_or_else(|| {
            (
                ActionError::unavailable("Could not listen for cancellation."),
                json_requested,
            )
        })?)
    } else {
        None
    };
    let ctx = DispatchContext {
        cancelled: &|| terminal::caught_signal().is_some(),
        appearance_paths: appearance_paths.as_ref(),
        default_apps_paths: default_apps_paths.as_ref(),
        input_paths: input_paths.as_ref(),
        spelling_paths: spelling_paths.as_ref(),
        time_format_paths: time_format_paths.as_ref(),
        zone_suggestions_paths: zone_suggestions_paths.as_ref(),
        power_paths: power_paths.as_ref(),
        windows_paths: windows_paths.as_ref(),
        idle_art_paths: idle_art_paths.as_ref(),
        system_copies: system_copies.as_ref(),
        packs: packs.as_ref(),
        fulcrum: &fulcrum,
        windows: &windows,
        theme_packages: Some(&crowbar_vendor_apps::Engine),
        vendor_apps: &crowbar_vendor_apps::Engine,
        passphrase: &terminal::TerminalPassphrase,
        root_helper_socket: &socket,
    };
    if want_prepared {
        let act = prepare_json(id, args_value, &ctx).map_err(refused)?;
        return Ok((act.to_string(), true));
    }
    let mut json_log_tail = String::new();
    const MAX_JSON_ERROR_TAIL: usize = 2048;
    let (id, output) = run_json_streaming_in(thing, act, args_value, &ctx, |stream, text| {
        if json_requested {
            json_log_tail.push_str(text);
            if json_log_tail.len() > MAX_JSON_ERROR_TAIL {
                let mut cut = json_log_tail.len() - MAX_JSON_ERROR_TAIL;
                while cut < json_log_tail.len() && !json_log_tail.is_char_boundary(cut) {
                    cut += 1;
                }
                json_log_tail.drain(..cut);
            }
            return;
        }
        match stream {
            OutputStream::Stdout => {
                let mut out = io::stdout().lock();
                let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
            }
            OutputStream::Stderr => {
                let mut err = io::stderr().lock();
                let _ = err.write_all(text.as_bytes()).and_then(|()| err.flush());
            }
        }
    })
    .map_err(|mut e| {
        if json_requested {
            let tail = json_log_tail.trim();
            if !tail.is_empty() && !e.message.contains(tail) {
                e.message = format!("{}\n\nLast output:\n{tail}", e.message);
            }
        }
        refused(e)
    })?;
    if json_requested {
        if id == ActionId::SoftwareSearch {
            return Ok((output.to_string(), true));
        }
        let mut encoded = serde_json::to_string_pretty(&output)
            .map_err(|e| (ActionError::internal(e.to_string()), json_requested))?;
        if encoded.len() >= 256 * 1024
            && matches!(
                id,
                ActionId::ViewerInfo
                    | ActionId::ViewerText
                    | ActionId::TransferStatus
                    | ActionId::TransferDevices
                    | ActionId::TransferSet
                    | ActionId::SystemCopyRun
                    | ActionId::SystemCopyChanges
            )
        {
            encoded = output.to_string();
        }
        Ok((encoded, true))
    } else {
        Ok((format_human(id, &output), false))
    }
}

fn ended(went: Result<(), ActionError>) -> ExitCode {
    let Err(error) = went else {
        return ExitCode::SUCCESS;
    };
    eprintln!("crowbar: {}: {}", error.kind, error.message);
    ExitCode::from(error.exit_code())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("quote") {
        return match quote::run_cli(&args[1..]) {
            Ok(Some((output, _))) => {
                println!("{output}");
                ExitCode::SUCCESS
            }
            Ok(None) => ExitCode::SUCCESS,
            Err((err, json_mode)) => {
                if json_mode {
                    let payload = json!({
                        "error": {
                            "kind": err.kind.as_str(),
                            "message": err.message,
                        }
                    });
                    eprintln!("{payload}");
                } else {
                    eprintln!("crowbar: {}: {}", err.kind, err.message);
                }
                ExitCode::from(err.exit_code())
            }
        };
    }
    if args.first().map(String::as_str) == Some("web-app") {
        let failed = match &args[1..] {
            [address] => open_web_app(address),
            _ => ActionError::invalid_input("Usage: crowbar web-app <address>"),
        };
        eprintln!("crowbar: {}: {}", failed.kind, failed.message);
        return ExitCode::from(failed.exit_code());
    }
    if args == app_job::COMMAND {
        let engine = &crowbar_vendor_apps::Engine;
        return ended(app_job::carry_out(&root_helper::default_socket_path(), engine));
    }
    if args == drawing::COMMAND {
        return ended(crowbar_vendor_apps::draw_website_icon());
    }
    // Off the desktop, CLI acts as root prompt for the user's password on the terminal.
    if std::env::var_os(JOB_ENV).is_none() {
        root_helper::set_password_source(Box::new(terminal::TerminalPasswordSource));
    }
    let result = run(&args);
    // Re-raise any signal caught during the password prompt now that the terminal is restored.
    terminal::reraise_caught_signal();
    match result {
        Ok((output, _)) => {
            let _ = writeln!(io::stdout().lock(), "{output}");
            ExitCode::SUCCESS
        }
        Err((err, json_mode)) => {
            if json_mode {
                let payload = json!({
                    "error": {
                        "kind": err.kind.as_str(),
                        "message": err.message,
                    }
                });
                eprintln!("{payload}");
            } else {
                eprintln!("crowbar: {}: {}", err.kind, err.message);
            }
            ExitCode::from(err.exit_code())
        }
    }
}
