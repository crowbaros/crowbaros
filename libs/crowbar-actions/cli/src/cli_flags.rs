mod bluetooth;
mod displays;
mod network;
mod record;
mod remote;
mod system_copy;

use super::MAX_INPUT_BYTES;
use crowbar_actions::appearance::{TextSize, library::marketplace};
use crowbar_actions::describe::ActionId;
use crowbar_actions::error::ActionError;
use crowbar_actions::sound::{Change, EndpointKind, SoundSetArgs, Target};
use crowbar_actions::transfer::item_from_path;
use crowbar_actions::{apps, input, power, software};
use crowbar_protocol::transfer::TransferItem;
use serde_json::{Map, Value, json};
use std::io::Read;

const LOCK: &str = "--lock";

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

pub(crate) fn split_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (arg, None),
    }
}

pub(crate) fn parse_action_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    match id {
        ActionId::ViewerInfo
        | ActionId::ViewerFrame
        | ActionId::ViewerPage
        | ActionId::ViewerText
        | ActionId::ViewerOpen
        | ActionId::ViewerCompare
        | ActionId::ViewerJump => viewer_flags(id, flags),
        ActionId::GitClone => match flags {
            [remote, destination] => Ok(json!({"remote": remote, "destination": destination})),
            _ => Err(ActionError::invalid_input("Provide a remote and a destination folder.")),
        },
        ActionId::AppearanceGet
        | ActionId::AppearanceSync
        | ActionId::AppearanceReset
        | ActionId::WallpaperNext
        | ActionId::WallpaperList
        | ActionId::AppsList
        | ActionId::DefaultAppsGet
        | ActionId::InputGet
        | ActionId::SoundGet
        | ActionId::BluetoothGet
        | ActionId::NetworkGet
        | ActionId::DisplaysList
        | ActionId::PowerGet
        | ActionId::PowerLock
        | ActionId::IdleArtGet
        | ActionId::IdleArtDisable
        | ActionId::PowerRestart
        | ActionId::PowerOff
        | ActionId::PowerSleep
        | ActionId::SnapshotsList
        | ActionId::ServicesList
        | ActionId::WindowsList
        | ActionId::WindowsPlacementGet
        | ActionId::TransferStatus
        | ActionId::TransferDevices
        | ActionId::RemoteStatus
        | ActionId::RemoteDisable
        | ActionId::RemoteDevices
        | ActionId::RecordStop
        | ActionId::RecordStatus
        | ActionId::RecordPause
        | ActionId::RecordResume
        | ActionId::RecordDiscard
        | ActionId::TimeZoneGet
        | ActionId::SystemCopyCreate
        | ActionId::SystemCopyList
        | ActionId::SystemCopyApplied
        | ActionId::ClockStatus
        | ActionId::FontsList
        | ActionId::IconPacksList
        | ActionId::ZoneSuggestionsGet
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
        ActionId::WindowsPlacementSet | ActionId::WindowsPlacementCapture | ActionId::WindowsPlacementReset => {
            placement_flags(id, flags)
        }
        ActionId::TransferSet => parse_transfer_set_flags(flags),
        ActionId::TransferSend => parse_transfer_send_flags(flags),
        ActionId::AppearanceUndo => {
            let usage = || ActionError::invalid_input(super::action_help(id).trim_end());
            let revision = match flags {
                [] => return Ok(json!({})),
                [flag, revision] if flag == "--expected-revision" => revision.as_str(),
                [flag] => flag.strip_prefix("--expected-revision=").ok_or_else(usage)?,
                _ => return Err(usage()),
            };
            Ok(json!({"expected_revision": expected_revision(revision)?}))
        }
        ActionId::ThemeValidate => parse_theme_validate_flags(flags),
        ActionId::ThemeInstall | ActionId::ThemeDownload | ActionId::ThemeUpdate => parse_release_flags(id, flags),
        ActionId::ThemeExport => parse_theme_export_flags(flags),
        ActionId::ThemeFavorite => match flags {
            [id] if !id.starts_with('-') => Ok(json!({"id": id})),
            [id, remove] if !id.starts_with('-') && remove == "--remove" => Ok(json!({"id": id, "remove": true})),
            _ => Err(ActionError::invalid_input(
                "Usage: crowbar theme favorite <id> [--remove]",
            )),
        },
        ActionId::ThemeShow
        | ActionId::ThemeCreate
        | ActionId::ThemeEdit
        | ActionId::ThemeReset
        | ActionId::ThemeDelete
        | ActionId::ThemeRestore
        | ActionId::ThemeArtwork => parse_theme_flags(id, flags),
        ActionId::ThemeMarketplace => {
            let usage = || ActionError::invalid_input(super::action_help(id).trim_end());
            let mut args = Map::new();
            let mut query = Vec::new();
            let mut words = flags.iter().map(String::as_str);
            while let Some(word) = words.next() {
                let (key, value) = match split_flag(word) {
                    ("--appearance", inline) => (
                        "appearance",
                        Value::from(inline.or_else(|| words.next()).ok_or_else(usage)?),
                    ),
                    ("--offset", inline) => {
                        let offset = inline.or_else(|| words.next()).ok_or_else(usage)?;
                        ("offset", Value::from(offset.parse::<usize>().map_err(|_| usage())?))
                    }
                    _ if word.starts_with('-') => return Err(usage()),
                    _ => {
                        query.push(word);
                        continue;
                    }
                };
                if args.insert(key.into(), value).is_some() {
                    return Err(usage());
                }
            }
            if !query.is_empty() {
                args.insert("query".into(), Value::from(query.join(" ")));
            }
            Ok(Value::Object(args))
        }
        ActionId::ThemeList => {
            let usage = || ActionError::invalid_input(super::action_help(id).trim_end());
            let mut args = Map::new();
            let mut words = flags.iter().map(String::as_str);
            while let Some(word) = words.next() {
                let (key, value) = match split_flag(word) {
                    ("--hidden", None) => ("hidden", Value::Bool(true)),
                    ("--offset", inline) => {
                        let offset = inline.or_else(|| words.next()).ok_or_else(usage)?;
                        ("offset", Value::from(offset.parse::<usize>().map_err(|_| usage())?))
                    }
                    _ => return Err(usage()),
                };
                if args.insert(key.into(), value).is_some() {
                    return Err(usage());
                }
            }
            Ok(Value::Object(args))
        }
        ActionId::ThemePreview | ActionId::ThemeApply => {
            let usage = || ActionError::invalid_input(super::action_help(id).trim_end());
            let (selection, trial) = match flags {
                [rest @ .., flag, value] if id == ActionId::ThemeApply && flag == "--trial" => {
                    (rest, Some(value.as_str()))
                }
                [rest @ .., flag] if id == ActionId::ThemeApply && flag.starts_with("--trial=") => {
                    (rest, flag.strip_prefix("--trial="))
                }
                _ => (flags, None),
            };
            let mut result = match selection {
                [name] if !name.starts_with('-') => json!({"id":name}),
                [name, background] if !name.starts_with('-') && !background.starts_with('-') => {
                    json!({"id":name,"background":background})
                }
                _ => return Err(usage()),
            };
            if let Some(trial) = trial {
                result["trial_id"] = json!(trial);
            }
            Ok(result)
        }
        ActionId::ThemeCancel => match flags {
            [id] => Ok(json!({"trial_id":id})),
            _ => Err(ActionError::invalid_input("Usage: crowbar theme cancel <trial-id>")),
        },
        ActionId::WallpaperPin => {
            let usage = || ActionError::invalid_input("Usage: crowbar wallpaper pin <image> [--lock]");
            let (path, is_lock) = match flags {
                [value] if !value.starts_with('-') && !value.is_empty() => (value, false),
                [value, lock] | [lock, value] if lock == LOCK && !value.starts_with('-') && !value.is_empty() => {
                    (value, true)
                }
                [separator, value] if separator == "--" && !value.is_empty() => (value, false),
                [lock, separator, value] if lock == LOCK && separator == "--" && !value.is_empty() => (value, true),
                _ => return Err(usage()),
            };
            let path = std::path::absolute(path).map_err(|_| usage())?;
            Ok(targeted(json!({"path":path.to_str().ok_or_else(usage)?}), is_lock))
        }
        ActionId::WallpaperSet => match flags {
            [background] if !background.starts_with('-') => Ok(json!({"background": background})),
            [background, lock] | [lock, background] if lock == LOCK && !background.starts_with('-') => {
                Ok(targeted(json!({"background": background}), true))
            }
            _ => Err(ActionError::invalid_input(
                "Usage: crowbar wallpaper set <background|id|@solid|@gradient> [--lock]",
            )),
        },
        ActionId::WallpaperFollow => match flags {
            [] => Ok(json!({})),
            [lock] if lock == LOCK => Ok(targeted(json!({}), true)),
            _ => Err(ActionError::invalid_input("Usage: crowbar wallpaper follow [--lock]")),
        },
        ActionId::WallpaperRemove => match flags {
            [id] if !id.starts_with('-') => Ok(json!({"wallpaper": id})),
            _ => Err(ActionError::invalid_input("Usage: crowbar wallpaper remove <id>")),
        },
        ActionId::WallpaperAdd => {
            let usage = || ActionError::invalid_input("Usage: crowbar wallpaper add <image> [--generated]");
            let (path, generated) = match flags {
                [path] if !path.starts_with('-') => (path, false),
                [path, flag] | [flag, path] if flag == "--generated" && !path.starts_with('-') => (path, true),
                [separator, path] if separator == "--" => (path, false),
                _ => return Err(usage()),
            };
            let path = std::path::absolute(path).map_err(|_| usage())?;
            let mut args = json!({"path": path.to_str().ok_or_else(usage)?});
            if generated {
                args["generated"] = json!(true);
            }
            Ok(args)
        }
        ActionId::WallpaperAdjust => parse_wallpaper_adjust_flags(flags),
        ActionId::WorkspacesShow => parse_window_flags(id, flags, false, true),
        ActionId::WindowsMove => parse_window_flags(id, flags, true, true),
        ActionId::WindowsFocus | ActionId::WindowsClose | ActionId::WindowsMinimize | ActionId::WindowsUnminimize => {
            parse_window_flags(id, flags, true, false)
        }
        ActionId::SoftwareSearch => parse_software_search_flags(flags),
        ActionId::SoftwareShow => match flags {
            [package] if !package.starts_with('-') => Ok(json!({ "package": package })),
            _ => Err(ActionError::invalid_input("Usage: crowbar software show <package>")),
        },
        ActionId::VendorAppsShow
        | ActionId::VendorAppsInstall
        | ActionId::VendorAppsRemove
        | ActionId::VendorAppsNext
        | ActionId::VendorAppsDiscard => {
            let name = |name: &String| !name.starts_with('-');
            match flags {
                [app] if name(app) => Ok(json!({ "name": app })),
                [app, flag] | [flag, app] if name(app) && id == ActionId::VendorAppsShow && flag == "--release" => {
                    Ok(json!({ "name": app, "release": true }))
                }
                [app, flag] | [flag, app] if name(app) && id == ActionId::VendorAppsNext && flag == "--begin" => {
                    Ok(json!({ "name": app, "begin": true }))
                }
                [app, flag] | [flag, app] if name(app) && id == ActionId::VendorAppsRemove && flag == "--trash" => {
                    Ok(json!({ "name": app, "trash": true }))
                }
                [app, flag, revision] | [flag, revision, app]
                    if name(app) && id == ActionId::VendorAppsInstall && flag == "--revision" =>
                {
                    Ok(json!({ "name": app, "revision": revision }))
                }
                _ => Err(ActionError::invalid_input(super::action_help(id).trim_end())),
            }
        }
        ActionId::VendorAppsAddWebsite => parse_add_website_flags(flags),
        ActionId::VendorAppsUpdate | ActionId::VendorAppsCheck => {
            if let Some(bad) = flags.iter().find(|f| f.starts_with('-')) {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{bad}' for vendor-apps {}.",
                    id.act()
                )));
            }
            Ok(json!({ "names": flags }))
        }
        ActionId::VendorAppsSave => parse_vendor_apps_save_flags(flags),
        ActionId::SoftwareUpdateEverything => parse_update_everything_flags(flags),
        ActionId::SoftwareProgress => parse_software_progress_flags(flags),
        ActionId::SoftwareUpdate | ActionId::SoftwareCheck => {
            if let Some(unexpected) = flags.first() {
                return Err(ActionError::invalid_input(format!(
                    "Unexpected argument '{unexpected}' for software {}.",
                    id.act()
                )));
            }
            Ok(json!({}))
        }
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => match flags {
            [label] if !label.starts_with('-') => Ok(json!({ "label": label })),
            _ => Err(ActionError::invalid_input(format!(
                "Usage: crowbar snapshots {} <label>",
                id.act()
            ))),
        },
        ActionId::ServicesShow
        | ActionId::ServicesStart
        | ActionId::ServicesStop
        | ActionId::ServicesRestart
        | ActionId::ServicesEnable
        | ActionId::ServicesDisable => match flags {
            [name] if !name.starts_with('-') => Ok(json!({ "name": name })),
            _ => Err(ActionError::invalid_input(format!(
                "Usage: crowbar services {} <name>",
                id.act()
            ))),
        },
        ActionId::TimeZoneList => match flags {
            [] => Ok(json!({})),
            words if words.iter().all(|word| !word.starts_with('-')) => Ok(json!({ "search": words.join(" ") })),
            _ => Err(ActionError::invalid_input("Usage: crowbar time-zone list [<search>]")),
        },
        ActionId::TimeZoneSet => match flags {
            [zone] if !zone.starts_with('-') => Ok(json!({ "zone": zone })),
            _ => Err(ActionError::invalid_input("Usage: crowbar time-zone set <zone>")),
        },
        ActionId::ZoneSuggestionsSet => match flags {
            [value] if value == "on" => Ok(json!({ "enabled": true })),
            [value] if value == "off" => Ok(json!({ "enabled": false })),
            _ => Err(ActionError::invalid_input(
                "Usage: crowbar zone-suggestions set <on|off>",
            )),
        },
        ActionId::DiagnosticsCore => match flags {
            [name] if !name.starts_with('-') => Ok(json!({ "name": name })),
            _ => Err(ActionError::invalid_input("Usage: crowbar diagnostics core <name>")),
        },
        ActionId::SoftwareInstall | ActionId::SoftwareRemove => {
            let mut packages = Vec::new();
            for arg in flags {
                if arg.starts_with('-') {
                    return Err(ActionError::invalid_input(format!(
                        "Unknown option '{arg}' for software {}.",
                        id.act()
                    )));
                }
                packages.push(arg.clone());
            }
            if packages.is_empty() {
                return Err(ActionError::invalid_input(format!(
                    "Usage: crowbar software {} <pkg>...",
                    id.act()
                )));
            }
            Ok(json!({ "packages": packages }))
        }
        ActionId::AppearanceSet => {
            let mut map = Map::new();
            let mut visuals = Map::new();
            let mut typography = Map::new();
            let mut icons = Map::new();
            let mut cursor = Map::new();
            let mut lock_adjustments = Map::new();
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
                    "--theme"
                    | "--wallpaper"
                    | "--lock-layout"
                    | "--lock-wallpaper"
                    | "--lock-card-timeout"
                    | "--lock-card-reveal" => {
                        let key = flag[2..].replace('-', "_");
                        if map.insert(key, Value::from(take_val(&mut i)?)).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--lock-clock-dim" => {
                        let value = adjustment("dim", &take_val(&mut i)?)
                            .ok_or_else(|| ActionError::invalid_input("Use --lock-clock-dim <0-50>."))?;
                        if map.insert("lock_clock_dim".into(), value).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--lock-fit" | "--lock-dim" | "--lock-tint" => {
                        let choice = flag.trim_start_matches("--lock-");
                        let value = adjustment(choice, &take_val(&mut i)?).ok_or_else(|| {
                            ActionError::invalid_input(
                                "Use --lock-fit fill|fit|center, --lock-dim <0-80> or --lock-tint on|off.",
                            )
                        })?;
                        if lock_adjustments.insert(choice.into(), value).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--cursor-family" | "--cursor-size" => {
                        let argument = take_val(&mut i)?;
                        let (key, value) = if flag == "--cursor-size" {
                            let size = argument
                                .parse::<u8>()
                                .map_err(|_| ActionError::invalid_input("Choose a cursor size in logical pixels."))?;
                            ("size", Value::from(size))
                        } else {
                            ("family", Value::from(argument))
                        };
                        if cursor.insert(key.into(), value).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--icon-treatment" | "--folder-color" | "--app-icons" => {
                        let key = match flag {
                            "--folder-color" => "folder",
                            "--app-icons" => "apps",
                            _ => "treatment",
                        };
                        if icons.insert(key.into(), Value::from(take_val(&mut i)?)).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--interface-font" | "--monospace-font" => {
                        let key = flag[2..].trim_end_matches("-font");
                        if typography.insert(key.into(), Value::from(take_val(&mut i)?)).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--style" | "--density" | "--corners" | "--frame-border" | "--bar-and-dock" => {
                        let key = flag[2..].replace('-', "_");
                        if visuals.insert(key, Value::from(take_val(&mut i)?)).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--expected-revision" => {
                        let revision = expected_revision(&take_val(&mut i)?)?;
                        if map.insert("expected_revision".into(), Value::from(revision)).is_some() {
                            return Err(ActionError::invalid_input("Supply a single expected revision."));
                        }
                    }
                    "--reduced-motion" | "--lock-hide-clock" => {
                        let key = flag[2..].replace('-', "_");
                        let value = Value::from(parse_bool(flag, &take_val(&mut i)?)?);
                        if map.insert(key, value).is_some() {
                            return Err(ActionError::invalid_input(format!("Supply {flag} only once.")));
                        }
                    }
                    "--text-size" => {
                        let size = take_val(&mut i)?
                            .parse::<TextSize>()
                            .map_err(|error| ActionError::invalid_input(error.to_string()))?;
                        if map.insert("text_size".into(), Value::from(size.px())).is_some() {
                            return Err(ActionError::invalid_input("Supply --text-size only once."));
                        }
                    }
                    other => {
                        return Err(ActionError::invalid_input(format!(
                            "Unknown option '{other}' for appearance set."
                        )));
                    }
                }
                i += 1;
            }
            if !lock_adjustments.is_empty() {
                map.insert("lock_adjustments".into(), Value::Object(lock_adjustments));
            }
            if !cursor.is_empty() {
                map.insert("cursor".into(), Value::Object(cursor));
            }
            if !icons.is_empty() {
                map.insert("icons".into(), Value::Object(icons));
            }
            if !typography.is_empty() {
                map.insert("typography".into(), Value::Object(typography));
            }
            if !visuals.is_empty() {
                map.insert("visuals".into(), Value::Object(visuals));
            }
            Ok(Value::Object(map))
        }
        ActionId::AppsOpenFolder => match flags {
            [app, path] => Ok(json!({"app":app, "path":path})),
            [app, path, flag, owner] if flag == "--for" => Ok(json!({"app":app, "path":path, "for":owner})),
            [app, path, flag] if flag.starts_with("--for=") => Ok(json!({"app":app, "path":path, "for":&flag[6..]})),
            _ => Err(ActionError::invalid_input(super::action_help(id).trim_end())),
        },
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
        ActionId::DefaultAppsSet => match flags {
            [category, id] => Ok(json!({"category": category, "id": id})),
            _ => Err(ActionError::invalid_input(
                "Provide a category and a desktop entry ID from crowbar default-apps get.",
            )),
        },
        ActionId::SpellingGet => match flags {
            [] => Ok(json!({})),
            _ => Err(ActionError::invalid_input("Spelling get takes no arguments.")),
        },
        ActionId::SpellingSet => {
            let usage = || ActionError::invalid_input("Use crowbar spelling set --enabled true or false.");
            let value = match flags {
                [key, value] if key == "--enabled" => value.as_str(),
                [flag] => flag.strip_prefix("--enabled=").ok_or_else(usage)?,
                _ => return Err(usage()),
            };
            Ok(json!({"enabled":value.parse::<bool>().map_err(|_| usage())?}))
        }
        ActionId::SpellingAdd | ActionId::SpellingRemove => match flags {
            [word] => Ok(json!({"word":word})),
            _ => Err(ActionError::invalid_input("Provide one word.")),
        },
        ActionId::FontsInstall | ActionId::IconPacksInstall | ActionId::IconPacksRemove => match flags {
            [pack] if !pack.starts_with('-') => Ok(json!({"id":pack})),
            _ => Err(ActionError::invalid_input(super::action_help(id).trim_end())),
        },
        ActionId::FontsRemove => match flags {
            [name] if !name.starts_with('-') => Ok(json!({"name":name})),
            _ => Err(ActionError::invalid_input(super::action_help(id).trim_end())),
        },
        ActionId::FontsAdd => match flags {
            [] => Err(ActionError::invalid_input(super::action_help(id).trim_end())),
            files => {
                let files = files
                    .iter()
                    .map(|file| theme_path("font", file))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(json!({"files":files}))
            }
        },
        ActionId::TimeFormatGet => match flags {
            [] => Ok(json!({})),
            _ => Err(ActionError::invalid_input("Time format get takes no arguments.")),
        },
        ActionId::TimeFormatSet => match flags {
            [format] => Ok(json!({"format":format})),
            _ => Err(ActionError::invalid_input(
                "Use crowbar time-format set 12-hour or 24-hour.",
            )),
        },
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
        ActionId::RemoteEnable => remote::enable(flags),
        ActionId::RemotePair => remote::pair(flags),
        ActionId::RemoteRevoke => match flags {
            [end, id] if end == "--" && !id.is_empty() => Ok(json!({"id":id})),
            [id] if !id.is_empty() => Ok(json!({"id":id})),
            _ => Err(ActionError::invalid_input(
                "Give one device ID from crowbar remote devices.",
            )),
        },
        ActionId::RemoteName => match flags {
            [name] if !name.trim().is_empty() && !name.starts_with('-') => Ok(json!({"name":name})),
            _ => Err(ActionError::invalid_input(
                "Give one machine name. Put names with spaces in quotes.",
            )),
        },
        ActionId::RecordStart => record::start_flags(flags),
        ActionId::SystemCopyRun => system_copy::run_flags(flags),
        ActionId::SystemCopyChanges => system_copy::changes_flags(flags),
        ActionId::SystemCopyDiscard => system_copy::discard_flags(flags),
        ActionId::SystemCopyApply => system_copy::apply_flags(flags),
        ActionId::SystemCopyUndo => system_copy::undo_flags(flags),
        ActionId::SoundSet => parse_sound_set_flags(flags),
        ActionId::BluetoothSet => bluetooth::set_flags(flags),
        ActionId::BluetoothScan => bluetooth::scan_flags(flags),
        ActionId::BluetoothPair
        | ActionId::BluetoothConnect
        | ActionId::BluetoothDisconnect
        | ActionId::BluetoothRemove => bluetooth::device_flags(id, flags),
        ActionId::NetworkSet => network::set_flags(flags),
        ActionId::NetworkScan | ActionId::NetworkConnect | ActionId::NetworkDisconnect | ActionId::NetworkForget => {
            network::flags(id, flags)
        }
        ActionId::DisplaysConfigure => displays::configure_flags(flags),
        ActionId::DisplaysKeep | ActionId::DisplaysRevert => displays::trial_flags(id, flags),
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
        ActionId::IdleArtSet => parse_idle_art_set_flags(flags),
    }
}

fn parse_sound_set_flags(flags: &[String]) -> Result<Value, ActionError> {
    let usage = || ActionError::invalid_input(super::action_help(ActionId::SoundSet).trim_end());
    let [kind, id, name, option, rest @ ..] = flags else {
        return Err(usage());
    };
    let target = Target {
        kind: match kind.as_str() {
            "output" => EndpointKind::Output,
            "input" => EndpointKind::Input,
            _ => {
                return Err(ActionError::invalid_input(
                    "Choose an output or input from 'crowbar sound get'.",
                ));
            }
        },
        id: parse_u32("device ID", id)?,
        name: name.clone(),
    };
    let (flag, inline) = split_flag(option);
    let change = match (flag, inline, rest) {
        ("--default", None, []) => Change::Default {},
        ("--volume" | "--mute", Some(value), []) => sound_value(flag, value)?,
        ("--volume" | "--mute", None, [value]) => sound_value(flag, value)?,
        _ => return Err(usage()),
    };
    Ok(json!(SoundSetArgs { target, change }))
}

fn sound_value(flag: &str, value: &str) -> Result<Change, ActionError> {
    if flag == "--mute" {
        Ok(Change::Mute {
            muted: parse_bool(flag, value)?,
        })
    } else {
        Ok(Change::Volume {
            percent: parse_u32(flag, value.strip_suffix('%').unwrap_or(value))?,
        })
    }
}

fn parse_idle_art_set_flags(flags: &[String]) -> Result<Value, ActionError> {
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
            "--profile" => {
                let value = take_val(&mut i)?;
                if !matches!(value.as_str(), "automatic" | "eco" | "balanced") {
                    return Err(ActionError::invalid_input(
                        "Invalid value for --profile. Expected automatic, eco or balanced.",
                    ));
                }
                map.insert("profile".into(), Value::from(value));
            }
            "--fixed" | "--gentle" | "--dim" | "--natural" | "--wake-on-mouse" => {
                map.insert(
                    flag.trim_start_matches("--").replace('-', "_"),
                    Value::from(parse_bool(flag, &take_val(&mut i)?)?),
                );
            }
            other => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{other}' for idle-art set."
                )));
            }
        }
        i += 1;
    }
    if map.is_empty() {
        return Err(ActionError::invalid_input(
            "Choose at least one of --profile, --fixed, --gentle, --dim, --natural or --wake-on-mouse.",
        ));
    }
    Ok(Value::Object(map))
}

fn absolute_path(value: &str) -> Result<String, ActionError> {
    std::path::absolute(value)
        .ok()
        .and_then(|path| path.into_os_string().into_string().ok())
        .filter(|_| !value.is_empty())
        .ok_or_else(|| ActionError::invalid_input("Provide a UTF-8 path to a file or folder."))
}

fn transfer_option<'a>(
    flag: &str,
    inline: Option<&'a str>,
    args: &mut impl Iterator<Item = &'a str>,
) -> Result<&'a str, ActionError> {
    inline
        .or_else(|| args.next().filter(|arg| !arg.starts_with("--")))
        .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
}

fn parse_transfer_set_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut result = Map::new();
    let mut args = flags.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let (flag, inline) = split_flag(arg);
        let mut value = || transfer_option(flag, inline, &mut args);
        let (key, setting) = match flag {
            "--discoverable" => ("discoverable", json!(parse_bool(flag, value()?)?)),
            "--alias" => ("alias", json!(value()?)),
            "--download-dir" => ("download_dir", json!(absolute_path(value()?)?)),
            "--revoke-peer" => ("revoke_peer", json!(value()?)),
            _ => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{flag}' for transfer set."
                )));
            }
        };
        if result.insert(key.into(), setting).is_some() {
            return Err(ActionError::invalid_input(format!(
                "{flag} may only be specified once."
            )));
        }
    }
    Ok(Value::Object(result))
}

fn parse_transfer_send_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut args = flags.iter().map(String::as_str);
    let Some(peer) = args.next().filter(|value| !value.starts_with('-')) else {
        return Err(ActionError::invalid_input("Provide a device fingerprint or alias."));
    };
    let mut items = Vec::new();
    let mut paths_only = false;
    while let Some(arg) = args.next() {
        if !paths_only && arg == "--" {
            paths_only = true;
        } else if paths_only || !arg.starts_with('-') {
            items.push(item_from_path(&absolute_path(arg)?)?);
        } else {
            let (flag, inline) = split_flag(arg);
            match flag {
                "--text" => items.push(TransferItem::Text {
                    text: transfer_option(flag, inline, &mut args)?.into(),
                }),
                "--url" => items.push(TransferItem::Url {
                    url: transfer_option(flag, inline, &mut args)?.into(),
                }),
                _ => {
                    return Err(ActionError::invalid_input(format!(
                        "Unknown option '{flag}' for transfer send."
                    )));
                }
            }
        }
    }
    Ok(json!({"peer": peer, "items": items}))
}

fn expected_revision(value: &str) -> Result<u64, ActionError> {
    value
        .parse()
        .map_err(|_| ActionError::invalid_input("Expected a revision number from 'crowbar appearance get'."))
}

fn targeted(mut args: Value, is_lock: bool) -> Value {
    if is_lock {
        args["target"] = json!("lock");
    }
    args
}

fn adjustment(choice: &str, value: &str) -> Option<Value> {
    match (choice, value) {
        ("fit", fit) => Some(Value::from(fit)),
        ("dim", percent) => percent.trim_end_matches('%').parse::<u8>().ok().map(Value::from),
        ("tint" | "keep", "on") => Some(Value::Bool(true)),
        ("tint" | "keep", "off") => Some(Value::Bool(false)),
        _ => None,
    }
}

fn parse_wallpaper_adjust_flags(flags: &[String]) -> Result<Value, ActionError> {
    let usage = || ActionError::invalid_input(super::action_help(ActionId::WallpaperAdjust).trim_end());
    let mut args = Map::new();
    let mut words = flags.iter().map(String::as_str);
    let mut is_lock = false;
    while let Some(word) = words.next() {
        if word == LOCK && !is_lock {
            is_lock = true;
            continue;
        }
        let (flag, inline) = split_flag(word);
        let choice = flag.strip_prefix("--").ok_or_else(usage)?;
        let value = inline.or_else(|| words.next()).ok_or_else(usage)?;
        let value = adjustment(choice, value).ok_or_else(usage)?;
        if args.insert(choice.to_owned(), value).is_some() {
            return Err(usage());
        }
    }
    if args.is_empty() {
        Err(usage())
    } else {
        Ok(targeted(Value::Object(args), is_lock))
    }
}

/// Whether an Omarchy source is an address or a marketplace name. A file or folder that is there
/// comes before a name.
fn is_remote_theme(source: &str) -> bool {
    marketplace::has_host(source)
        || !source.contains('/')
            && !source.starts_with('.')
            && source != "colors.toml"
            && std::path::Path::new(source).symlink_metadata().is_err()
}

fn parse_theme_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let usage = || ActionError::invalid_input(super::action_help(id).trim_end());
    let mut args = Map::new();
    let mut colors = Vec::new();
    let mut words = flags.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let (flag, inline) = split_flag(word);
        let mut value = || {
            inline
                .or_else(|| words.next().filter(|s| !s.starts_with("--")))
                .filter(|s| !s.is_empty())
                .ok_or_else(usage)
        };
        if flag == "--color" && matches!(id, ActionId::ThemeCreate | ActionId::ThemeEdit) {
            let (role, color) = value()?.split_once('=').ok_or_else(usage)?;
            colors.push(json!({"role":role,"value":color}));
            continue;
        }
        let (key, argument) = match (id, flag) {
            (ActionId::ThemeArtwork, "--image" | "--offer" | "--prompt" | "--reference")
            | (ActionId::ThemeCreate, "--from" | "--counterpart") => (&flag[2..], Value::from(value()?)),
            (ActionId::ThemeCreate, "--import") => {
                let format = value()?;
                let source = words
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .ok_or_else(usage)?;
                let import = if format == "omarchy" && is_remote_theme(source) {
                    json!({"format":format,"address":source})
                } else {
                    let path = std::path::absolute(source).map_err(|_| usage())?;
                    json!({"format":format,"path":path.to_str().ok_or_else(usage)?})
                };
                ("import", import)
            }
            (ActionId::ThemeCreate, "--all-wallpapers") if inline.is_none() => ("all_wallpapers", Value::Bool(true)),
            (ActionId::ThemeCreate | ActionId::ThemeEdit, "--image") | (ActionId::ThemeEdit, "--add") => {
                let path = std::path::absolute(value()?).map_err(|_| usage())?;
                (&flag[2..], Value::from(path.to_str().ok_or_else(usage)?))
            }
            (ActionId::ThemeCreate | ActionId::ThemeEdit, "--appearance" | "--study" | "--accent") => {
                (&flag[2..], Value::from(value()?))
            }
            (ActionId::ThemeEdit, "--relink") => ("color", json!({"action":"relink","role":value()?})),
            (ActionId::ThemeEdit, "--correct") if inline.is_none() => ("color", json!({"action":"correct"})),
            (ActionId::ThemeEdit, "--select" | "--remove") => {
                (&flag[2..], Value::from(value()?.parse::<usize>().map_err(|_| usage())?))
            }
            (ActionId::ThemeEdit, "--name") => ("name", Value::from(value()?)),
            (ActionId::ThemeEdit | ActionId::ThemeReset | ActionId::ThemeDelete, "--expected-version") => {
                ("expected_version", Value::from(value()?))
            }
            _ if id == ActionId::ThemeArtwork || word.starts_with('-') || word.is_empty() => return Err(usage()),
            (ActionId::ThemeCreate, _) => ("name", Value::from(word)),
            _ => ("id", Value::from(word)),
        };
        if args.insert(key.to_owned(), argument).is_some() {
            return Err(usage());
        }
    }
    if id == ActionId::ThemeArtwork {
        return match args.len() {
            0 => Ok(json!({})),
            2 if args.contains_key("image") && args.contains_key("offer") => Ok(json!({"returned":args})),
            2 | 3
                if args.contains_key("prompt")
                    && args.contains_key("offer")
                    && (args.len() == 2 || args.contains_key("reference")) =>
            {
                Ok(json!({"generate":args}))
            }
            _ => Err(usage()),
        };
    }
    if let Some(all) = args.remove("all_wallpapers") {
        let import = args.get_mut("import").and_then(Value::as_object_mut);
        import
            .filter(|import| import.contains_key("address"))
            .ok_or_else(usage)?
            .insert("all_wallpapers".into(), all);
    }
    if !colors.is_empty() {
        args.insert("colors".into(), Value::Array(colors));
    }
    let required: &[&str] = match id {
        ActionId::ThemeCreate => &["name"],
        ActionId::ThemeShow | ActionId::ThemeRestore => &["id"],
        _ => &["id", "expected_version"],
    };
    if required.iter().any(|key| !args.contains_key(*key)) {
        return Err(usage());
    }
    Ok(Value::Object(args))
}

fn parse_theme_export_flags(flags: &[String]) -> Result<Value, ActionError> {
    let usage = || ActionError::invalid_input(super::action_help(ActionId::ThemeExport).trim_end());
    let path = |value: &str| -> Result<Value, ActionError> {
        let path = std::path::absolute(value).map_err(|_| usage())?;
        Ok(Value::from(path.to_str().ok_or_else(usage)?))
    };
    let mut args = Map::new();
    let mut source = Map::new();
    let mut parents = Vec::new();
    let mut include = Vec::new();
    let mut words = flags.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let (flag, inline) = split_flag(word);
        let mut value = || {
            inline
                .or_else(|| words.next().filter(|s| !s.starts_with("--")))
                .filter(|s| !s.is_empty())
                .ok_or_else(usage)
        };
        let (object, key, item) = match flag {
            "--to" => (&mut args, "destination", path(value()?)?),
            "--confirm" => (&mut args, "confirm", Value::from(value()?)),
            "--bundle" => (&mut source, "bundle", path(value()?)?),
            "--theme" | "--author" | "--license" => (&mut source, &flag[2..], Value::from(value()?)),
            "--expected-version" => (&mut source, "expected_version", Value::from(value()?)),
            "--parent" => {
                parents.push(path(value()?)?);
                continue;
            }
            "--include" => {
                include.push(Value::from(value()?));
                continue;
            }
            _ => return Err(usage()),
        };
        if object.insert(key.into(), item).is_some() {
            return Err(usage());
        }
    }
    if !args.contains_key("destination") || source.contains_key("theme") == source.contains_key("bundle") {
        return Err(usage());
    }
    if !parents.is_empty() {
        source.insert("parents".into(), Value::Array(parents));
    }
    if !include.is_empty() {
        source.insert("include".into(), Value::Array(include));
    }
    args.insert("source".into(), Value::Object(source));
    Ok(Value::Object(args))
}

fn theme_path(key: &str, value: &str) -> Result<Value, ActionError> {
    let path = std::path::Path::new(value);
    if path.is_absolute() {
        return Ok(Value::from(value));
    }
    let joined = std::env::current_dir()
        .map_err(|e| ActionError::io(format!("Cannot resolve {key}: {e}")))?
        .join(path);
    joined
        .to_str()
        .map(Value::from)
        .ok_or_else(|| ActionError::invalid_input(format!("{key}: expected a UTF-8 path")))
}

fn parse_release_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let usage = || ActionError::invalid_input(super::action_help(id).trim_end());
    let install = id == ActionId::ThemeInstall;
    let update = id == ActionId::ThemeUpdate;
    let source = if update { "proposal" } else { "source" };
    let mut args = Map::new();
    let mut words = flags.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let (flag, inline) = split_flag(word);
        let mut value = || {
            inline
                .or_else(|| words.next().filter(|s| !s.starts_with('-')))
                .filter(|s| !s.is_empty())
                .ok_or_else(usage)
        };
        let (key, item) = match flag {
            "--review" if install && inline.is_none() => ("review", Value::Bool(true)),
            "--as" if install => ("alias", Value::from(value()?)),
            "--pin" | "--unpin" | "--rollback" if update && inline.is_none() => (source, Value::from(&flag[2..])),
            "--accept" if update => ("accept", Value::from(value()?)),
            "--sha256" if !update => ("sha256", Value::from(value()?)),
            "--revision" if !install && !update => ("revision", Value::from(value()?)),
            "--download" if install || update => {
                let key = value()?;
                if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
                    return Err(usage());
                }
                (source, Value::from(key))
            }
            _ if !word.starts_with('-') && !word.is_empty() => {
                if update && !args.contains_key("id") {
                    ("id", Value::from(word))
                } else if install || update {
                    (source, theme_path(source, word)?)
                } else {
                    ("repository", Value::from(word))
                }
            }
            _ => return Err(usage()),
        };
        if args.insert(key.into(), item).is_some() {
            return Err(usage());
        }
    }
    if (install && !args.contains_key("source"))
        || (update && !args.contains_key("id"))
        || (id == ActionId::ThemeDownload && args.len() != 3)
    {
        return Err(usage());
    }
    Ok(Value::Object(args))
}

fn parse_theme_validate_flags(flags: &[String]) -> Result<Value, ActionError> {
    let usage = || ActionError::invalid_input("Usage: crowbar theme validate <path> [--parent <path>]");
    let mut args = Map::new();
    let mut words = flags.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let (key, value) = match split_flag(word) {
            ("--parent", inline) => (
                "parent",
                inline
                    .or_else(|| words.next().filter(|v| !v.starts_with('-')))
                    .ok_or_else(usage)?,
            ),
            ("--", None) => {
                let path = words.next().ok_or_else(usage)?;
                if words.next().is_some() {
                    return Err(usage());
                }
                ("path", path)
            }
            _ if word.starts_with('-') => return Err(usage()),
            _ => ("path", word),
        };
        if value.is_empty() || args.contains_key(key) {
            return Err(usage());
        }
        args.insert(key.to_owned(), theme_path(key, value)?);
    }
    if !args.contains_key("path") {
        return Err(usage());
    }
    Ok(Value::Object(args))
}

fn parse_add_website_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut args = Map::new();
    let mut rest = flags.iter();
    while let Some(raw) = rest.next() {
        let (flag, inline) = split_flag(raw);
        let key = match flag {
            "--name" => "name",
            "--icon" => "icon",
            _ if raw.starts_with('-') => {
                return Err(ActionError::invalid_input(format!(
                    "Unknown option '{raw}' for vendor-apps add-website."
                )));
            }
            _ => "address",
        };
        let value = match (key, inline) {
            ("address", _) => raw.clone(),
            (_, Some(value)) => value.to_string(),
            (_, None) => rest
                .next()
                .cloned()
                .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))?,
        };
        if args.insert(key.to_string(), json!(value)).is_some() {
            return Err(ActionError::invalid_input(format!("Give {key} once.")));
        }
    }
    Ok(Value::Object(args))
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

fn placement_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let mut args = flags.iter().map(String::as_str);
    let mut map = Map::new();
    while let Some(raw) = args.next() {
        let (flag, inline) = split_flag(raw);
        let key = match (id, flag) {
            (_, "--app-id") => "app_id",
            (ActionId::WindowsPlacementCapture, "--window") => "window",
            (ActionId::WindowsPlacementReset, "--all") if inline.is_none() => "all",
            (ActionId::WindowsPlacementSet, "--mode") => "mode",
            (ActionId::WindowsPlacementSet, "--x-bp") => "x_bp",
            (ActionId::WindowsPlacementSet, "--y-bp") => "y_bp",
            (ActionId::WindowsPlacementSet, "--width-bp") => "width_bp",
            (ActionId::WindowsPlacementSet, "--height-bp") => "height_bp",
            (ActionId::WindowsPlacementSet, "--apply-size") => "apply_size",
            _ => {
                return Err(ActionError::invalid_input(format!(
                    "Unexpected option '{raw}' for windows {}.",
                    id.act()
                )));
            }
        };
        if map.contains_key(key) {
            return Err(ActionError::invalid_input(format!(
                "{flag} may only be specified once."
            )));
        }
        if key == "all" {
            map.insert(key.into(), Value::Bool(true));
            continue;
        }
        let value = inline
            .or_else(|| args.next().filter(|s| !s.starts_with("--")))
            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))?;
        let parsed = match key {
            "x_bp" | "y_bp" | "width_bp" | "height_bp" => Value::from(parse_u32(flag, value)?),
            "apply_size" => Value::Bool(parse_bool(flag, value)?),
            _ => Value::String(value.to_owned()),
        };
        map.insert(key.into(), parsed);
    }
    Ok(Value::Object(map))
}

fn parse_update_everything_flags(flags: &[String]) -> Result<Value, ActionError> {
    let mut args = serde_json::Map::new();
    for flag in flags {
        let name = match flag.as_str() {
            "--without-snapshot" => "without_snapshot",
            "--background" => "background",
            other => {
                return Err(ActionError::invalid_input(format!(
                    "Unexpected argument '{other}' for software update-everything."
                )));
            }
        };
        args.insert(name.to_string(), json!(true));
    }
    Ok(Value::Object(args))
}

fn parse_software_progress_flags(flags: &[String]) -> Result<Value, ActionError> {
    let words: Vec<&str> = match flags {
        [one] => split_flag(one)
            .1
            .map_or(vec![one.as_str()], |value| vec![split_flag(one).0, value]),
        more => more.iter().map(String::as_str).collect(),
    };
    match words.as_slice() {
        [] => Ok(json!({})),
        ["--wait", seconds] => seconds
            .parse::<u64>()
            .map(|seconds| json!({ "wait": seconds }))
            .map_err(|_| ActionError::invalid_input("--wait takes a number of seconds.")),
        _ => Err(ActionError::invalid_input(
            "Usage: crowbar software progress [--wait <seconds>]",
        )),
    }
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

fn viewer_flags(id: ActionId, flags: &[String]) -> Result<Value, ActionError> {
    let usage = || {
        ActionError::invalid_input(format!(
            "Usage: crowbar viewer {} {}",
            id.act(),
            crowbar_actions::describe::viewer_usage(id)
        ))
    };
    let mut args = flags.iter().map(String::as_str);
    let mut options = Map::new();
    let mut paths = Vec::new();
    let mut literal = false;
    while let Some(arg) = args.next() {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if literal || !arg.starts_with('-') {
            paths.push(arg);
            continue;
        }
        let (flag, inline) = split_flag(arg);
        let name = match flag {
            "-o" | "--output" => "output",
            "--page" | "--dpi" | "--region" | "--at" | "--mode" | "--highlight" | "--thread" | "--search" | "--for" => {
                &flag[2..]
            }
            _ => return Err(usage()),
        };
        let value = inline
            .or_else(|| {
                args.next().filter(|v| {
                    !v.starts_with('-')
                        || (matches!(name, "search" | "highlight") && !v.starts_with("--") && split_flag(v).0 != "-o")
                })
            })
            .filter(|v| !v.is_empty())
            .ok_or_else(usage)?;
        let parsed = match name {
            "page" | "dpi" => json!(parse_u32(flag, value)?),
            "region" => json!(
                value
                    .split(',')
                    .map(|v| parse_u32(flag, v))
                    .collect::<Result<Vec<_>, _>>()?
            ),
            "output" => json!(absolute_path(value)?),
            _ => json!(value),
        };
        if options.insert(name.to_owned(), parsed).is_some() {
            return Err(usage());
        }
    }
    match (id, paths.as_slice()) {
        (ActionId::ViewerOpen | ActionId::ViewerCompare, [_, ..]) => {
            options.insert(
                "paths".into(),
                json!(paths.iter().map(|p| absolute_path(p)).collect::<Result<Vec<_>, _>>()?),
            );
        }
        (ActionId::ViewerJump, [window]) => {
            options.insert("window".into(), json!(window));
        }
        (_, [path]) => {
            options.insert("path".into(), json!(absolute_path(path)?));
        }
        _ => return Err(usage()),
    }
    Ok(Value::Object(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_apps_takes_one_category_and_one_desktop_id_only_for_set() {
        let get = ActionId::DefaultAppsGet;
        let set = ActionId::DefaultAppsSet;
        assert_eq!(parse_action_flags(get, &[]).unwrap(), json!({}));
        let args = ["terminal".into(), "app.desktop".into(), "extra".into()];
        assert_eq!(
            parse_action_flags(set, &args[..2]).unwrap(),
            json!({"category":"terminal","id":"app.desktop"})
        );
        assert!(parse_action_flags(get, &args[..1]).is_err());
        for invalid in [&args[..0], &args[..1], &args[..]] {
            assert!(parse_action_flags(set, invalid).is_err());
        }
    }

    #[test]
    fn viewer_text_queries_accept_a_leading_minus_without_consuming_an_option() {
        for (id, path, flag) in [
            (ActionId::ViewerText, "report.pdf", "--search"),
            (ActionId::ViewerJump, "0x2", "--highlight"),
        ] {
            let parse = |query: &str| parse_action_flags(id, &[path.into(), flag.into(), query.into()]);
            for query in ["-42", "-test"] {
                let inline = parse_action_flags(id, &[path.into(), format!("{flag}={query}")]).unwrap();
                assert_eq!(parse(query).unwrap(), inline);
            }
            for option in ["--", "--page", "--at=1", "-o"] {
                assert!(parse(option).is_err());
            }
        }
    }
}
