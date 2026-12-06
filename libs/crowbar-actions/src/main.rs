// SPDX-License-Identifier: MIT
//! The `crowbar` command: thin CLI face on `crowbar-actions` (ADR 0049).

use crowbar_actions::appearance::{AppearancePaths, Theme, Wallpaper};
use crowbar_actions::apps;
use crowbar_actions::describe::{ActionId, describe};
use crowbar_actions::dispatch::{DispatchContext, format_human, run_json_streaming_in};
use crowbar_actions::error::ActionError;
use crowbar_actions::fulcrum::SocketFulcrumBridge;
use crowbar_actions::input::{self, InputPaths};
use crowbar_actions::power::{self, PowerPaths};
use crowbar_actions::root_helper;
use crowbar_actions::software;
use crowbar_actions::windows::SocketWindows;
use crowbar_ipc::root_helper::OutputStream;
use serde_json::{Map, Value, json};
use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::str::FromStr;

const MAX_INPUT_BYTES: u64 = 256 * 1024;

fn usage() -> String {
    let mut out = String::from(
        "Usage:\n\
         \x20 crowbar describe\n\
         \x20 crowbar <thing> <act> [--json] [--input <json|->] [options]\n\
         \x20 crowbar --version | --help\n\n\
         Actions:\n",
    );
    for action in describe().actions {
        out.push_str(&format!("  {} {:<12} {}\n", action.thing, action.act, action.summary));
    }
    out
}

fn action_help(id: ActionId) -> String {
    let desc = crowbar_actions::describe::descriptor_for(id);
    match id {
        ActionId::AppearanceGet => format!("Usage: crowbar appearance get [--json]\n\n{}\n", desc.description),
        ActionId::AppearanceSet => format!(
            "Usage: crowbar appearance set [--theme <dark|light|warm-paper>] \\\n\
             \x20                            [--wallpaper <signal-feather|nightwatch|quiet-signal>] \\\n\
             \x20                            [--studio <true|false>] \\\n\
             \x20                            [--reduced-motion <true|false>] \\\n\
             \x20                            [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::AppsList => format!(
            "Usage: crowbar apps list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::AppsStart => format!(
            "Usage: crowbar apps start <id> [file-or-link ...] [--for <agent|person>] [--json]\n\
             \x20      crowbar apps start --id <id> [--file <path>]... [--link <uri>] [--for <agent|person>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::InputGet => format!("Usage: crowbar input get [--json]\n\n{}\n", desc.description),
        ActionId::InputSet => format!(
            "Usage: crowbar input set [--layout <code>] \\\n\
             \x20                       [--repeat-rate <10..80>] \\\n\
             \x20                       [--repeat-delay <150..1000>] \\\n\
             \x20                       [--pointer-speed <-10..10>] \\\n\
             \x20                       [--natural-scroll <true|false>] \\\n\
             \x20                       [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::PowerGet => format!("Usage: crowbar power get [--json]\n\n{}\n", desc.description),
        ActionId::PowerSet => format!(
            "Usage: crowbar power set [--lock-after-secs <0..7200>] \\\n\
             \x20                       [--suspend-after-secs <0..14400>] \\\n\
             \x20                       [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => format!(
            "Usage: crowbar power {} [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::SnapshotsList => format!(
            "Usage: crowbar snapshots list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => format!(
            "Usage: crowbar snapshots {} <label> [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::SoftwareSearch => format!(
            "Usage: crowbar software search <query> [--limit <1..{}>] [--json] [--input <json|->]\n\n{}\n",
            software::MAX_SEARCH_LIMIT,
            desc.description
        ),
        ActionId::SoftwareShow => format!(
            "Usage: crowbar software show <package> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareInstall => format!(
            "Usage: crowbar software install <pkg>... [--sync <true|false>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareRemove => format!(
            "Usage: crowbar software remove <pkg>... [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareUpdate => format!(
            "Usage: crowbar software update [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsList => format!(
            "Usage: crowbar windows list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ServicesList => format!(
            "Usage: crowbar services list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ServicesShow | ActionId::ServicesStart | ActionId::ServicesStop | ActionId::ServicesRestart => {
            format!(
                "Usage: crowbar services {} <name> [--json] [--input <json|->]\n\n{}\n",
                id.act(),
                desc.description
            )
        }
        ActionId::WorkspacesShow => format!(
            "Usage: crowbar workspaces show <1..9> [--json]\n\
             \x20      crowbar workspaces show --workspace <1..9> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsMove => format!(
            "Usage: crowbar windows move <window> <1..9> [--json]\n\
             \x20      crowbar windows move --window <0x...> --workspace <1..9> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsFocus => format!(
            "Usage: crowbar windows focus <window> [--json]\n\
             \x20      crowbar windows focus --window <0x...> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsClose => format!(
            "Usage: crowbar windows close <window> [--json]\n\
             \x20      crowbar windows close --window <0x...> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsList => format!(
            "Usage: crowbar vendor-apps list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsShow => format!(
            "Usage: crowbar vendor-apps show <name> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsSave => format!(
            "Usage: crowbar vendor-apps save <name> (--file <path> | --toml <toml>) [--check-release] [--json]\n\
             \x20      crowbar vendor-apps save --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsInstall => format!(
            "Usage: crowbar vendor-apps install <name> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsRemove => format!(
            "Usage: crowbar vendor-apps remove <name> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsUpdate => format!(
            "Usage: crowbar vendor-apps update [<name>...] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
    }
}

fn parse_bool(flag: &str, value: &str) -> Result<bool, ActionError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(ActionError::invalid_input(format!(
            "Invalid boolean for {flag}: '{other}'. Expected 'true' or 'false'."
        ))),
    }
}

fn parse_i32(flag: &str, value: &str) -> Result<i32, ActionError> {
    value.parse::<i32>().map_err(|_| {
        ActionError::invalid_input(format!(
            "Invalid integer for {flag}: '{value}'. Expected a whole number."
        ))
    })
}

fn parse_u32(flag: &str, value: &str) -> Result<u32, ActionError> {
    value.parse::<u32>().map_err(|_| {
        ActionError::invalid_input(format!(
            "Invalid non-negative integer for {flag}: '{value}'. Expected a whole number >= 0."
        ))
    })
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

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (arg, None),
    }
}

fn run(raw_args: &[String]) -> Result<(String, bool), (ActionError, bool)> {
    let json_requested = raw_args
        .iter()
        .take_while(|a| a.as_str() != "--")
        .any(|a| a == "--json");
    if raw_args.is_empty() {
        return Err((ActionError::invalid_input(usage().trim_end()), json_requested));
    }

    // Separate leading global flags before positional subcommand words.
    let mut positionals: Vec<String> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let mut want_help = false;
    let mut want_version = false;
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
                        || (positionals.len() < 2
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
        if positionals.len() == 2
            && let Some(id) = ActionId::from_parts(&positionals[0], &positionals[1])
        {
            return Ok((action_help(id).trim_end().to_string(), false));
        }
        return Ok((usage().trim_end().to_string(), false));
    }

    if positionals.first().map(String::as_str) == Some("describe") {
        if positionals.len() != 1 || !rest.is_empty() || input_arg.is_some() {
            return Err((
                ActionError::invalid_input("crowbar describe takes no arguments."),
                json_requested,
            ));
        }
        let encoded = serde_json::to_string_pretty(&describe())
            .map_err(|e| (ActionError::internal(e.to_string()), json_requested))?;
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

    let thing = &positionals[0];
    let act = &positionals[1];
    let Some(id) = ActionId::from_parts(thing, act) else {
        return Err((
            ActionError::invalid_input(format!(
                "Unknown action '{thing} {act}'. Run 'crowbar describe' to list available actions."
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

    let appearance_paths = match id {
        ActionId::AppearanceGet | ActionId::AppearanceSet => {
            Some(AppearancePaths::for_user().map_err(|e| (e, json_requested))?)
        }
        _ => None,
    };
    let input_paths = match id {
        ActionId::InputGet | ActionId::InputSet => Some(InputPaths::for_user().map_err(|e| (e, json_requested))?),
        _ => None,
    };
    let power_paths = match id {
        ActionId::PowerGet | ActionId::PowerSet => Some(PowerPaths::for_user().map_err(|e| (e, json_requested))?),
        _ => None,
    };
    let fulcrum = SocketFulcrumBridge::from_env();
    let windows = SocketWindows::from_env();
    let socket = root_helper::default_socket_path();
    let ctx = DispatchContext {
        appearance_paths: appearance_paths.as_ref(),
        input_paths: input_paths.as_ref(),
        power_paths: power_paths.as_ref(),
        fulcrum: &fulcrum,
        windows: &windows,
        root_helper_socket: &socket,
    };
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
                let _ = out.write_all(text.as_bytes()).and_then(|_| out.flush());
            }
            OutputStream::Stderr => {
                let mut err = io::stderr().lock();
                let _ = err.write_all(text.as_bytes()).and_then(|_| err.flush());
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
        (e, json_requested)
    })?;
    if json_requested {
        let encoded = serde_json::to_string_pretty(&output)
            .map_err(|e| (ActionError::internal(e.to_string()), json_requested))?;
        Ok((encoded, true))
    } else {
        Ok((format_human(id, &output), false))
    }
}

fn parse_action_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    match id {
        ActionId::AppearanceGet
        | ActionId::AppsList
        | ActionId::InputGet
        | ActionId::PowerGet
        | ActionId::PowerRestart
        | ActionId::PowerOff
        | ActionId::PowerSleep
        | ActionId::SnapshotsList
        | ActionId::ServicesList
        | ActionId::WindowsList
        | ActionId::VendorAppsList => {
            if let Some(unexpected) = flags.first() {
                return Err(ActionError::invalid_input(format!(
                    "Unexpected argument '{unexpected}' for {} {}.",
                    id.thing(),
                    id.act()
                )));
            }
            Ok(json!({}))
        }
        ActionId::WorkspacesShow => parse_window_flags(id, flags, false, true),
        ActionId::WindowsMove => parse_window_flags(id, flags, true, true),
        ActionId::WindowsFocus | ActionId::WindowsClose => parse_window_flags(id, flags, true, false),
        ActionId::SoftwareSearch => parse_software_search_flags(flags),
        ActionId::SoftwareShow => match flags {
            [package] if !package.starts_with('-') => Ok(json!({ "package": package })),
            _ => Err(ActionError::invalid_input("Usage: crowbar software show <package>")),
        },
        ActionId::VendorAppsShow | ActionId::VendorAppsInstall | ActionId::VendorAppsRemove => match flags {
            [name] if !name.starts_with('-') => Ok(json!({ "name": name })),
            _ => Err(ActionError::invalid_input(format!(
                "Usage: crowbar vendor-apps {} <name>",
                id.act()
            ))),
        },
        ActionId::VendorAppsUpdate => {
            if let Some(bad) = flags.iter().find(|f| f.starts_with('-')) {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{bad}' for vendor-apps update."
                )));
            }
            Ok(json!({ "names": flags }))
        }
        ActionId::VendorAppsSave => parse_vendor_apps_save_flags(flags),
        ActionId::SoftwareUpdate => {
            if let Some(unexpected) = flags.first() {
                return Err(ActionError::invalid_input(format!(
                    "Unexpected argument '{unexpected}' for software update."
                )));
            }
            Ok(json!({}))
        }
        ActionId::SoftwareInstall => {
            let mut packages = Vec::new();
            let mut sync: Option<bool> = None;
            let mut i = 0;
            while i < flags.len() {
                let arg = &flags[i];
                let (flag, inline_val) = split_flag(arg);
                if flag == "--sync" {
                    let val = if let Some(v) = inline_val {
                        v.to_string()
                    } else {
                        i += 1;
                        flags
                            .get(i)
                            .cloned()
                            .ok_or_else(|| ActionError::invalid_input("Missing value for --sync."))?
                    };
                    sync = Some(parse_bool("--sync", &val)?);
                } else if arg.starts_with('-') {
                    return Err(ActionError::invalid_input(format!(
                        "Unknown option '{arg}' for software install."
                    )));
                } else {
                    packages.push(arg.clone());
                }
                i += 1;
            }
            if packages.is_empty() {
                return Err(ActionError::invalid_input("Usage: crowbar software install <pkg>..."));
            }
            let mut map = Map::new();
            map.insert("packages".to_string(), json!(packages));
            if let Some(s) = sync {
                map.insert("sync".to_string(), Value::Bool(s));
            }
            Ok(Value::Object(map))
        }
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => match flags {
            [label] if !label.starts_with('-') => Ok(json!({ "label": label })),
            _ => Err(ActionError::invalid_input(format!(
                "Usage: crowbar snapshots {} <label>",
                id.act()
            ))),
        },
        ActionId::ServicesShow | ActionId::ServicesStart | ActionId::ServicesStop | ActionId::ServicesRestart => {
            match flags {
                [name] if !name.starts_with('-') => Ok(json!({ "name": name })),
                _ => Err(ActionError::invalid_input(format!(
                    "Usage: crowbar services {} <name>",
                    id.act()
                ))),
            }
        }
        ActionId::SoftwareRemove => {
            let mut packages = Vec::new();
            for arg in flags {
                if arg.starts_with('-') {
                    return Err(ActionError::invalid_input(format!(
                        "Unknown option '{arg}' for software remove."
                    )));
                }
                packages.push(arg.clone());
            }
            if packages.is_empty() {
                return Err(ActionError::invalid_input("Usage: crowbar software remove <pkg>..."));
            }
            Ok(json!({ "packages": packages }))
        }
        ActionId::AppearanceSet => {
            let mut map = Map::new();
            let mut i = 0;
            while i < flags.len() {
                let (flag, inline_val) = split_flag(&flags[i]);
                let take_val = |i: &mut usize| -> Result<String, ActionError> {
                    if let Some(v) = inline_val {
                        Ok(v.to_string())
                    } else {
                        *i += 1;
                        flags
                            .get(*i)
                            .cloned()
                            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
                    }
                };
                match flag {
                    "--theme" => {
                        let val = take_val(&mut i)?;
                        let theme = Theme::from_str(&val)?;
                        map.insert("theme".to_string(), Value::from(theme.slug()));
                    }
                    "--wallpaper" => {
                        let val = take_val(&mut i)?;
                        let wp = Wallpaper::from_str(&val)?;
                        map.insert("wallpaper".to_string(), Value::from(wp.slug()));
                    }
                    "--studio" => {
                        let val = take_val(&mut i)?;
                        map.insert("studio".to_string(), Value::from(parse_bool(flag, &val)?));
                    }
                    "--reduced-motion" => {
                        let val = take_val(&mut i)?;
                        map.insert("reduced_motion".to_string(), Value::from(parse_bool(flag, &val)?));
                    }
                    other => {
                        return Err(ActionError::invalid_input(format!(
                            "Unknown option '{other}' for appearance set."
                        )));
                    }
                }
                i += 1;
            }
            Ok(Value::Object(map))
        }
        ActionId::AppsStart => {
            let mut app_id: Option<String> = None;
            let mut files: Vec<String> = Vec::new();
            let mut link: Option<String> = None;
            let mut start_for: Option<String> = None;
            let mut literal = false;
            let mut i = 0;
            while i < flags.len() {
                let raw = &flags[i];
                if !literal && raw == "--" {
                    literal = true;
                    i += 1;
                    continue;
                }
                if !literal && raw.starts_with('-') {
                    let (flag, inline_val) = split_flag(raw);
                    let take_val = |i: &mut usize| -> Result<String, ActionError> {
                        if let Some(v) = inline_val {
                            Ok(v.to_string())
                        } else {
                            *i += 1;
                            flags
                                .get(*i)
                                .cloned()
                                .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
                        }
                    };
                    match flag {
                        "--id" => {
                            let val = take_val(&mut i)?;
                            if app_id.is_some() {
                                return Err(ActionError::invalid_input("App ID may only be specified once."));
                            }
                            app_id = Some(val);
                        }
                        "--file" => {
                            let val = take_val(&mut i)?;
                            files.push(val);
                        }
                        "--link" => {
                            let val = take_val(&mut i)?;
                            if link.is_some() {
                                return Err(ActionError::invalid_input("--link may only be specified once."));
                            }
                            link = Some(val);
                        }
                        "--for" => {
                            let val = take_val(&mut i)?;
                            if start_for.is_some() {
                                return Err(ActionError::invalid_input("--for may only be specified once."));
                            }
                            start_for = Some(val);
                        }
                        other => {
                            return Err(ActionError::invalid_input(format!(
                                "Unknown option '{other}' for apps start."
                            )));
                        }
                    }
                } else if app_id.is_none() {
                    app_id = Some(raw.clone());
                } else if !literal && apps::looks_like_cli_link(raw) {
                    if link.is_some() {
                        return Err(ActionError::invalid_input(
                            "Pass at most one link to open with apps start.",
                        ));
                    }
                    link = Some(raw.clone());
                } else {
                    files.push(raw.clone());
                }
                i += 1;
            }
            let Some(id_val) = app_id else {
                return Err(ActionError::invalid_input(
                    "Missing app ID for apps start. Run 'crowbar apps list' to see available apps.",
                ));
            };
            let mut map = Map::new();
            map.insert("id".to_string(), Value::from(id_val));
            if !files.is_empty() {
                map.insert("files".to_string(), json!(files));
            }
            if let Some(uri) = link {
                map.insert("link".to_string(), Value::from(uri));
            }
            if let Some(whose) = start_for {
                map.insert("for".to_string(), Value::from(whose));
            }
            Ok(Value::Object(map))
        }
        ActionId::InputSet => {
            let mut map = Map::new();
            let mut i = 0;
            while i < flags.len() {
                let (flag, inline_val) = split_flag(&flags[i]);
                let take_val = |i: &mut usize| -> Result<String, ActionError> {
                    if let Some(v) = inline_val {
                        Ok(v.to_string())
                    } else {
                        *i += 1;
                        flags
                            .get(*i)
                            .cloned()
                            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
                    }
                };
                match flag {
                    "--layout" => {
                        let val = take_val(&mut i)?;
                        input::validate_layout_syntax(&val)?;
                        map.insert("layout".to_string(), Value::from(val));
                    }
                    "--repeat-rate" => {
                        let val = take_val(&mut i)?;
                        let rate = parse_i32(flag, &val)?;
                        input::validate_repeat_rate(rate)?;
                        map.insert("repeat_rate".to_string(), Value::from(rate));
                    }
                    "--repeat-delay" => {
                        let val = take_val(&mut i)?;
                        let delay = parse_i32(flag, &val)?;
                        input::validate_repeat_delay(delay)?;
                        map.insert("repeat_delay".to_string(), Value::from(delay));
                    }
                    "--pointer-speed" => {
                        let val = take_val(&mut i)?;
                        let speed = parse_i32(flag, &val)?;
                        input::validate_pointer_speed(speed)?;
                        map.insert("pointer_speed".to_string(), Value::from(speed));
                    }
                    "--natural-scroll" => {
                        let val = take_val(&mut i)?;
                        map.insert("natural_scroll".to_string(), Value::from(parse_bool(flag, &val)?));
                    }
                    other => {
                        return Err(ActionError::invalid_input(format!(
                            "Unknown option '{other}' for input set."
                        )));
                    }
                }
                i += 1;
            }
            Ok(Value::Object(map))
        }
        ActionId::PowerSet => {
            let mut map = Map::new();
            let mut i = 0;
            while i < flags.len() {
                let (flag, inline_val) = split_flag(&flags[i]);
                let take_val = |i: &mut usize| -> Result<String, ActionError> {
                    if let Some(v) = inline_val {
                        Ok(v.to_string())
                    } else {
                        *i += 1;
                        flags
                            .get(*i)
                            .cloned()
                            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
                    }
                };
                match flag {
                    "--lock-after-secs" => {
                        let val = take_val(&mut i)?;
                        let secs = parse_u32(flag, &val)?;
                        power::validate_lock_after_secs(secs)?;
                        map.insert("lock_after_secs".to_string(), Value::from(secs));
                    }
                    "--suspend-after-secs" => {
                        let val = take_val(&mut i)?;
                        let secs = parse_u32(flag, &val)?;
                        power::validate_suspend_after_secs(secs)?;
                        map.insert("suspend_after_secs".to_string(), Value::from(secs));
                    }
                    other => {
                        return Err(ActionError::invalid_input(format!(
                            "Unknown option '{other}' for power set."
                        )));
                    }
                }
                i += 1;
            }
            Ok(Value::Object(map))
        }
    }
}

fn parse_vendor_apps_save_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut name: Option<String> = None;
    let mut toml_text: Option<String> = None;
    let mut check_release = false;
    let mut i = 0;
    while i < flags.len() {
        let raw = &flags[i];
        let (flag, inline_val) = split_flag(raw);
        let take_val = |i: &mut usize| -> Result<String, ActionError> {
            if let Some(v) = inline_val {
                Ok(v.to_string())
            } else {
                *i += 1;
                flags
                    .get(*i)
                    .cloned()
                    .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
            }
        };
        match flag {
            "--file" => {
                if toml_text.is_some() {
                    return Err(ActionError::invalid_input("Specify only one of --file or --toml."));
                }
                let path = take_val(&mut i)?;
                let file = std::fs::File::open(&path)
                    .map_err(|e| ActionError::io(format!("Cannot read recipe file '{path}': {e}")))?;
                let mut bytes = Vec::new();
                file.take(MAX_INPUT_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| ActionError::io(format!("Cannot read recipe file '{path}': {e}")))?;
                if bytes.len() as u64 > MAX_INPUT_BYTES {
                    return Err(ActionError::invalid_input(format!(
                        "Recipe file '{path}' exceeds the {MAX_INPUT_BYTES}-byte limit."
                    )));
                }
                let text = String::from_utf8(bytes)
                    .map_err(|_| ActionError::invalid_input(format!("Recipe file '{path}' is not valid UTF-8.")))?;
                toml_text = Some(text);
            }
            "--toml" => {
                if toml_text.is_some() {
                    return Err(ActionError::invalid_input("Specify only one of --file or --toml."));
                }
                toml_text = Some(take_val(&mut i)?);
            }
            "--check-release" => {
                check_release = if let Some(v) = inline_val {
                    parse_bool("--check-release", v)?
                } else {
                    true
                };
            }
            other if other.starts_with('-') => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{other}' for vendor-apps save."
                )));
            }
            _ => {
                if name.is_some() {
                    return Err(ActionError::invalid_input(
                        "Usage: crowbar vendor-apps save <name> (--file <path> | --toml <toml>) [--check-release]",
                    ));
                }
                name = Some(raw.clone());
            }
        }
        i += 1;
    }
    let Some(name) = name else {
        return Err(ActionError::invalid_input(
            "Usage: crowbar vendor-apps save <name> (--file <path> | --toml <toml>) [--check-release]",
        ));
    };
    let Some(toml) = toml_text else {
        return Err(ActionError::invalid_input(
            "Pass --file <path>, --toml <toml>, or --input <json|-> for vendor-apps save.",
        ));
    };
    let mut map = Map::new();
    map.insert("name".to_string(), Value::from(name));
    map.insert("toml".to_string(), Value::from(toml));
    if check_release {
        map.insert("check_release".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(map))
}

/// Reads `--window` and `--workspace` for an action on windows, or the same
/// as plain words in that order. The action checks the values.
fn parse_window_flags(
    id: ActionId,
    flags: &[String],
    wants_window: bool,
    wants_workspace: bool,
) -> Result<Value, ActionError> {
    let name = format!("{} {}", id.thing(), id.act());
    let mut window: Option<String> = None;
    let mut workspace: Option<u32> = None;
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < flags.len() {
        let raw = &flags[i];
        let (flag, inline_val) = split_flag(raw);
        let take_val = |i: &mut usize| -> Result<String, ActionError> {
            if let Some(v) = inline_val {
                Ok(v.to_string())
            } else {
                *i += 1;
                flags
                    .get(*i)
                    .cloned()
                    .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
            }
        };
        match flag {
            "--window" if wants_window => {
                if window.is_some() {
                    return Err(ActionError::invalid_input("--window may only be given once."));
                }
                window = Some(take_val(&mut i)?);
            }
            "--workspace" if wants_workspace => {
                if workspace.is_some() {
                    return Err(ActionError::invalid_input("--workspace may only be given once."));
                }
                workspace = Some(parse_u32(flag, &take_val(&mut i)?)?);
            }
            _ if raw.starts_with('-') => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{raw}' for {name}."
                )));
            }
            _ => words.push(raw.clone()),
        }
        i += 1;
    }
    let mut words = words.into_iter();
    if wants_window && window.is_none() {
        window = words.next();
    }
    if wants_workspace
        && workspace.is_none()
        && let Some(word) = words.next()
    {
        workspace = Some(parse_u32("the workspace", &word)?);
    }
    if let Some(extra) = words.next() {
        return Err(ActionError::invalid_input(format!(
            "Unexpected argument '{extra}' for {name}."
        )));
    }
    let mut map = Map::new();
    if wants_window {
        let Some(window) = window else {
            return Err(ActionError::invalid_input(format!(
                "Missing window for {name}. Run 'crowbar windows list' to see each window's ID."
            )));
        };
        map.insert("window".to_string(), Value::from(window));
    }
    if wants_workspace {
        let Some(workspace) = workspace else {
            return Err(ActionError::invalid_input(format!(
                "Missing workspace (1 to 9) for {name}."
            )));
        };
        map.insert("workspace".to_string(), Value::from(workspace));
    }
    Ok(Value::Object(map))
}

fn parse_software_search_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut query: Option<String> = None;
    let mut limit: Option<usize> = None;
    let mut literal = false;
    let mut i = 0;
    while i < flags.len() {
        let raw = &flags[i];
        if !literal && raw == "--" {
            literal = true;
            i += 1;
            continue;
        }
        if !literal && raw.starts_with('-') {
            let (flag, inline_val) = split_flag(raw);
            if flag == "--limit" {
                if limit.is_some() {
                    return Err(ActionError::invalid_input("--limit may only be specified once."));
                }
                let raw_val = match inline_val {
                    Some(v) => v,
                    None => {
                        i += 1;
                        flags
                            .get(i)
                            .map(String::as_str)
                            .ok_or_else(|| ActionError::invalid_input("Missing value for --limit."))?
                    }
                };
                let val = parse_u32(flag, raw_val)? as usize;
                limit = Some(software::validate_search_limit(val)?);
            } else {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{flag}' for software search."
                )));
            }
        } else if query.is_some() {
            return Err(ActionError::invalid_input(format!(
                "Unexpected argument '{raw}' for software search."
            )));
        } else {
            query = Some(raw.clone());
        }
        i += 1;
    }
    let Some(query) = query else {
        return Err(ActionError::invalid_input(format!(
            "Usage: crowbar software search <query> [--limit <1..{}>]",
            software::MAX_SEARCH_LIMIT
        )));
    };
    let mut map = Map::new();
    map.insert("query".to_string(), Value::from(query));
    if let Some(limit) = limit {
        map.insert("limit".to_string(), json!(limit));
    }
    Ok(Value::Object(map))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Off the desktop, the person's own act as root takes their password
    // here, at the terminal, as `sudo` does (ADR 0054).
    root_helper::take_password_at_terminal();
    let result = run(&args);
    // A signal that ended the password prompt, with the terminal put back,
    // now ends the program as it would have, whatever came of the act.
    crowbar_actions::terminal::reraise_caught_signal();
    match result {
        Ok((output, _)) => {
            println!("{output}");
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
