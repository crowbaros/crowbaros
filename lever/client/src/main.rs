//! `crowbar-agent`: the person's way to the Agent from any terminal. It is a
//! client of Lever's person socket (`lever/README.md`): it never starts Lever
//! or a harness, holds no thread of its own, and keeps no credential.
//!
//! `unsafe` code lives in `sys` alone.
#![deny(unsafe_code)]

mod commands;
mod connection;
mod onboarding;
mod render;
#[allow(unsafe_code)]
mod sys;
mod talk;

use commands::{AddHarnessArgs, SetHarnessArgs};
use connection::{Connection, Unconnected};
use crowbar_ipc::protocol::{HarnessKind, NewThreadStart};
use std::collections::BTreeMap;
use std::process::ExitCode;
use talk::Ended;

const USAGE: &str = "\
usage: crowbar-agent                          talk with the Agent, a line at a time
       crowbar-agent \"<request>\"              one turn, and out
       crowbar-agent --harness ID [\"<req>\"]   start a thread on harness instance ID
       crowbar-agent --list                   list the threads
       crowbar-agent --archive ID             hide a thread, keeping its record
       crowbar-agent --delete ID              delete a stopped thread and its session
       crowbar-agent --resume ID              go on with a thread
       crowbar-agent --resume ID \"<request>\"  one more turn of it, and out
       crowbar-agent --resume ID --model M    set a thread's Model
       crowbar-agent --model M \"<request>\"    start a thread with Model M
       crowbar-agent --resume ID --effort E   set a thread's effort
       crowbar-agent --resume ID --mode MODE  set a thread's mode
       crowbar-agent --mode MODE \"<request>\"  start a thread in a mode
       crowbar-agent --resume ID --answer R A answer a thread's request R with A
       crowbar-agent --resume ID --unqueue Q  take back message Q that waits in a thread
       crowbar-agent --resume ID (--project N [--place DIR] | --path DIR)
                                              make a thread a project in ~/Projects/N or DIR
       crowbar-agent --stop ID                stop the working turn of a thread
       crowbar-agent harnesses                list harness instances and their state
       crowbar-agent harnesses check [ID]     re-check harness instance state
       crowbar-agent harnesses add ID KIND PROGRAM [--name N] [--accent #RRGGBB]
                     [--config-dir DIR] [--arg A]... [--env K=V]... [--off]
       crowbar-agent harnesses set ID [--name N] [--accent #RRGGBB] [--on|--off]
                     [--program P] [--config-dir DIR|--clear-config-dir]
                     [--arg A]... [--env K=V]... [--unset-env K]...
       crowbar-agent harnesses remove ID      remove a custom harness instance
       crowbar-agent harnesses reset ID       reset a built-in harness instance
       crowbar-agent models [--harness ID]    list the Models a harness offers
       crowbar-agent efforts [--harness ID] M list the effort levels of Model M
       crowbar-agent commands [--harness ID]  list the slash commands a harness offers
       crowbar-agent waits                    list what the threads wait on
       crowbar-agent end-wait W               end wait W
       crowbar-agent free-models [--harness ID] [on|off]
                                              show or switch OpenCode's free hosted Models
       crowbar-agent default-mode [MODE]      show or set the mode new threads start in
       crowbar-agent default-start [--harness ID] [--model M] [--effort E] [--mode MODE] [--clear]
                                              show or set how new threads start
       crowbar-agent login [--harness ID]     sign in to a harness instance
       crowbar-agent status                   Lever's status and available harnesses

Modes are ask-first, accept-edits, auto, plan, and full-access. New threads start in ask-first
or full-access. A command of the harness's is sent as a request that begins
with / and its name. Ctrl-C stops the turn the Agent is working on. Ctrl-D
leaves.";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Command {
    /// A thread, a line at a time: a new one, or the one named.
    Talk {
        resumed: Option<String>,
        instance: Option<String>,
        model: Option<String>,
        mode: Option<String>,
    },
    /// One turn, in a new thread or the one named.
    Once {
        resumed: Option<String>,
        instance: Option<String>,
        model: Option<String>,
        mode: Option<String>,
        message: String,
    },
    SetModel {
        thread: String,
        model: String,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    SetEffort {
        thread: String,
        effort: String,
    },
    Answer {
        thread: String,
        request: String,
        answer: String,
    },
    Unqueue {
        thread: String,
        queued: String,
    },
    MakeProject {
        thread: String,
        name: Option<String>,
        place: Option<String>,
        path: Option<String>,
    },
    DefaultMode {
        mode: Option<String>,
    },
    DefaultStart {
        update: Option<NewThreadStart>,
    },
    Harnesses,
    HarnessesCheck {
        instance: Option<String>,
    },
    HarnessesAdd(AddHarnessArgs),
    HarnessesSet(SetHarnessArgs),
    HarnessesRemove {
        id: String,
    },
    HarnessesReset {
        id: String,
    },
    List,
    Lifecycle {
        op: String,
        thread: String,
    },
    Stop {
        thread: String,
    },
    Models {
        instance: Option<String>,
    },
    Efforts {
        instance: Option<String>,
        model: String,
    },
    Commands {
        instance: Option<String>,
    },
    Waits,
    EndWait {
        wait: String,
    },
    FreeModels {
        instance: Option<String>,
        enabled: Option<bool>,
    },
    Login {
        instance: Option<String>,
    },
    Status,
    Help,
    Version,
}

fn parse_kind(raw: &str) -> Result<HarnessKind, String> {
    match raw {
        "opencode" => Ok(HarnessKind::OpenCode),
        "claude-code" => Ok(HarnessKind::ClaudeCode),
        "acp" => Ok(HarnessKind::Acp),
        other => Err(format!(
            "unknown harness kind `{other}` (use opencode, claude-code, or acp)"
        )),
    }
}

fn parse_harnesses_subcommand(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        None => Ok(Command::Harnesses),
        Some("check") => match args.len() {
            1 => Ok(Command::HarnessesCheck { instance: None }),
            2 if !args[1].trim().is_empty() && !args[1].starts_with('-') => Ok(Command::HarnessesCheck {
                instance: Some(args[1].clone()),
            }),
            _ => Err("harnesses check takes at most one instance ID".to_string()),
        },
        Some("remove") => {
            if args.len() == 2 && !args[1].trim().is_empty() && !args[1].starts_with('-') {
                Ok(Command::HarnessesRemove { id: args[1].clone() })
            } else {
                Err("harnesses remove needs exactly one instance ID".to_string())
            }
        }
        Some("reset") => {
            if args.len() == 2 && !args[1].trim().is_empty() && !args[1].starts_with('-') {
                Ok(Command::HarnessesReset { id: args[1].clone() })
            } else {
                Err("harnesses reset needs exactly one instance ID".to_string())
            }
        }
        Some("add") => {
            if args.len() < 4 {
                return Err("harnesses add needs ID KIND PROGRAM".to_string());
            }
            let id = args[1].clone();
            let kind = parse_kind(&args[2])?;
            let program = args[3].clone();
            if id.trim().is_empty() || program.trim().is_empty() {
                return Err("harnesses add needs non-empty ID and PROGRAM".to_string());
            }
            let mut name = None;
            let mut accent = None;
            let mut config_dir = None;
            let mut h_args = Vec::new();
            let mut env = BTreeMap::new();
            let mut enabled = true;
            let mut iter = args[4..].iter();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--name" => {
                        let v = iter.next().ok_or("--name needs a value")?;
                        name = Some(v.clone());
                    }
                    "--accent" => {
                        let v = iter.next().ok_or("--accent needs a color like #8a7a6a")?;
                        accent = Some(v.clone());
                    }
                    "--config-dir" => {
                        let v = iter.next().ok_or("--config-dir needs a directory path")?;
                        config_dir = Some(v.clone());
                    }
                    "--arg" => {
                        let v = iter.next().ok_or("--arg needs a value")?;
                        h_args.push(v.clone());
                    }
                    "--env" => {
                        let v = iter.next().ok_or("--env needs KEY=VALUE")?;
                        let (k, val) = v.split_once('=').ok_or("--env needs KEY=VALUE")?;
                        if k.is_empty() {
                            return Err("--env needs a non-empty variable name".to_string());
                        }
                        env.insert(k.to_string(), val.to_string());
                    }
                    "--off" => enabled = false,
                    "--on" => enabled = true,
                    other => return Err(format!("unknown option `{other}` for harnesses add")),
                }
            }
            Ok(Command::HarnessesAdd(AddHarnessArgs {
                id,
                kind,
                program,
                name,
                accent,
                config_dir,
                args: h_args,
                env,
                enabled,
            }))
        }
        Some("set") => {
            if args.len() < 3 {
                return Err("harnesses set needs an instance ID and at least one option".to_string());
            }
            let id = args[1].clone();
            if id.trim().is_empty() || id.starts_with('-') {
                return Err("harnesses set needs an instance ID".to_string());
            }
            let mut name = None;
            let mut accent = None;
            let mut enabled = None;
            let mut program = None;
            let mut config_dir = None;
            let mut h_args: Option<Vec<String>> = None;
            let mut env_set = BTreeMap::new();
            let mut env_unset = Vec::new();
            let mut iter = args[2..].iter();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--name" => name = Some(iter.next().ok_or("--name needs a value")?.clone()),
                    "--accent" => accent = Some(iter.next().ok_or("--accent needs a color")?.clone()),
                    "--on" => enabled = Some(true),
                    "--off" => enabled = Some(false),
                    "--program" => program = Some(iter.next().ok_or("--program needs a path")?.clone()),
                    "--config-dir" => {
                        config_dir = Some(Some(iter.next().ok_or("--config-dir needs a path")?.clone()));
                    }
                    "--clear-config-dir" => config_dir = Some(None),
                    "--arg" => {
                        let v = iter.next().ok_or("--arg needs a value")?.clone();
                        h_args.get_or_insert_with(Vec::new).push(v);
                    }
                    "--env" => {
                        let v = iter.next().ok_or("--env needs KEY=VALUE")?;
                        let (k, val) = v.split_once('=').ok_or("--env needs KEY=VALUE")?;
                        if k.is_empty() {
                            return Err("--env needs a non-empty variable name".to_string());
                        }
                        env_set.insert(k.to_string(), val.to_string());
                    }
                    "--unset-env" => {
                        let k = iter.next().ok_or("--unset-env needs a variable name")?;
                        env_unset.push(k.clone());
                    }
                    other => return Err(format!("unknown option `{other}` for harnesses set")),
                }
            }
            Ok(Command::HarnessesSet(SetHarnessArgs {
                id,
                name,
                accent,
                enabled,
                program,
                config_dir,
                args: h_args,
                env_set,
                env_unset,
            }))
        }
        Some(other) => Err(format!("unknown harnesses subcommand `{other}`")),
    }
}

fn parse_default_start(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Ok(Command::DefaultStart { update: None });
    }
    let mut start = NewThreadStart::default();
    let mut clear = false;
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--clear" => clear = true,
            "--harness" => {
                let v = iter.next().ok_or("--harness needs an instance ID")?;
                start.instance = Some(v.clone());
            }
            "--model" => {
                let v = iter.next().ok_or("--model needs a Model ID")?;
                start.model = Some(v.clone());
            }
            "--effort" => {
                let v = iter.next().ok_or("--effort needs an effort level")?;
                start.effort = Some(v.clone());
            }
            "--mode" => {
                let v = iter.next().ok_or("--mode needs ask-first or full-access")?;
                start.mode = Some(v.clone());
            }
            other => return Err(format!("unknown option `{other}` for default-start")),
        }
    }
    if clear && (start.instance.is_some() || start.model.is_some() || start.effort.is_some() || start.mode.is_some()) {
        return Err("--clear cannot be combined with other default-start options".to_string());
    }
    Ok(Command::DefaultStart {
        update: Some(if clear { NewThreadStart::default() } else { start }),
    })
}

/// Reads the command line, without the program's name. `status`, `models`,
/// `efforts`, `commands`, `waits`, `end-wait`, `free-models`, and `login` are commands only as the
/// first word: a request
/// that starts with one goes in quotes with the rest of it, or after `--`.
fn command(args: &[String]) -> Result<Command, String> {
    if let Some(first) = args.first().map(String::as_str) {
        if matches!(first, "--archive" | "--delete") {
            return if args.len() == 2 && !args[1].trim().is_empty() && !args[1].starts_with('-') {
                Ok(Command::Lifecycle {
                    op: first.trim_start_matches('-').into(),
                    thread: args[1].clone(),
                })
            } else {
                Err(format!("{first} needs exactly one thread ID"))
            };
        }
        if first == "harnesses" {
            return parse_harnesses_subcommand(&args[1..]);
        }
        if first == "default-start" {
            return parse_default_start(&args[1..]);
        }
        if first == "models" {
            return match args.len() {
                1 => Ok(Command::Models { instance: None }),
                3 if args[1] == "--harness" && !args[2].trim().is_empty() => Ok(Command::Models {
                    instance: Some(args[2].clone()),
                }),
                _ => Err("models takes at most `--harness ID`".to_string()),
            };
        }
        if first == "commands" {
            return match args.len() {
                1 => Ok(Command::Commands { instance: None }),
                3 if args[1] == "--harness" && !args[2].trim().is_empty() => Ok(Command::Commands {
                    instance: Some(args[2].clone()),
                }),
                _ => Err("commands takes at most `--harness ID`".to_string()),
            };
        }
        if first == "efforts" {
            return match args.len() {
                2 if !args[1].starts_with('-') => Ok(Command::Efforts {
                    instance: None,
                    model: args[1].clone(),
                }),
                4 if args[1] == "--harness" && !args[2].trim().is_empty() => Ok(Command::Efforts {
                    instance: Some(args[2].clone()),
                    model: args[3].clone(),
                }),
                4 if args[2] == "--harness" && !args[3].trim().is_empty() => Ok(Command::Efforts {
                    instance: Some(args[3].clone()),
                    model: args[1].clone(),
                }),
                _ => Err("efforts takes `[--harness ID]` and a Model ID".to_string()),
            };
        }
        if first == "login" {
            return match args.len() {
                1 => Ok(Command::Login { instance: None }),
                2 => {
                    if let Some(raw) = args[1].strip_prefix("crowbar-agent-signin://") {
                        let id = raw.trim().trim_matches('/');
                        if !id.is_empty() && !id.contains('/') {
                            return Ok(Command::Login {
                                instance: Some(id.to_string()),
                            });
                        }
                    }
                    Err("login takes at most `--harness ID`".to_string())
                }
                3 if args[1] == "--harness" && !args[2].trim().is_empty() => Ok(Command::Login {
                    instance: Some(args[2].clone()),
                }),
                _ => Err("login takes at most `--harness ID`".to_string()),
            };
        }
        if first == "free-models" {
            let mut instance = None;
            let mut toggle = None;
            let mut iter = args[1..].iter();
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--harness" if instance.is_none() => {
                        let v = iter.next().ok_or("--harness needs an instance ID")?;
                        if v.trim().is_empty() {
                            return Err("--harness needs a non-empty instance ID".to_string());
                        }
                        instance = Some(v.clone());
                    }
                    "on" if toggle.is_none() => toggle = Some(true),
                    "off" if toggle.is_none() => toggle = Some(false),
                    other => {
                        return Err(format!(
                            "free-models takes `[--harness ID]` and `on` or `off`, not `{other}`"
                        ));
                    }
                }
            }
            return Ok(Command::FreeModels {
                instance,
                enabled: toggle,
            });
        }
    }
    let (mut resumed, mut instance, mut model, mut stop, mut list, mut words) =
        (None, None, None, None, false, Vec::new());
    let (mut mode, mut answer): (Option<String>, Option<(String, String)>) = (None, None);
    let mut effort: Option<String> = None;
    let mut unqueue: Option<String> = None;
    let mut project: Option<String> = None;
    let mut place: Option<String> = None;
    let mut path: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        // An option comes before the request. A dash inside a request is the request's.
        if !words.is_empty() {
            words.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--version" => return Ok(Command::Version),
            "--list" if !list => list = true,
            "--resume" if resumed.is_none() => {
                resumed = Some(
                    rest.next()
                        .ok_or("--resume needs a thread's ID, as --list shows it")?
                        .clone(),
                );
            }
            "--harness" if instance.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--harness needs an instance ID, as `crowbar-agent harnesses` shows it")?;
                if value.trim().is_empty() {
                    return Err("--harness needs a non-empty instance ID".to_string());
                }
                instance = Some(value.clone());
            }
            "--model" if model.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--model needs a Model ID, as `crowbar-agent models` shows it")?;
                if value.trim().is_empty() {
                    return Err("--model needs a non-empty Model ID".to_string());
                }
                model = Some(value.clone());
            }
            "--mode" if mode.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--mode needs a mode: ask-first, accept-edits, auto, plan, or full-access")?;
                if value.trim().is_empty() {
                    return Err("--mode needs a non-empty mode".to_string());
                }
                mode = Some(value.clone());
            }
            "--effort" if effort.is_none() => {
                let value = rest
                    .next()
                    .ok_or("--effort needs an effort, as `crowbar-agent efforts` shows them")?;
                if value.trim().is_empty() {
                    return Err("--effort needs a non-empty effort".to_string());
                }
                effort = Some(value.clone());
            }
            "--answer" if answer.is_none() => {
                let request = rest
                    .next()
                    .ok_or("--answer needs a request's ID and an answer, as the request shows them")?;
                let chosen = rest.next().ok_or("--answer needs an answer after the request's ID")?;
                answer = Some((request.clone(), chosen.clone()));
            }
            "--unqueue" if unqueue.is_none() => {
                unqueue = Some(
                    rest.next()
                        .ok_or("--unqueue needs a waiting message's ID, as `[waiting]` shows it")?
                        .clone(),
                );
            }
            "--project" if project.is_none() => {
                let value = rest.next().ok_or("--project needs a project name")?;
                if value.trim().is_empty() {
                    return Err("--project needs a non-empty project name".to_string());
                }
                project = Some(value.clone());
            }
            "--place" if place.is_none() => {
                let value = rest.next().ok_or("--place needs a parent folder path")?;
                if value.trim().is_empty() {
                    return Err("--place needs a non-empty folder path".to_string());
                }
                place = Some(value.clone());
            }
            "--path" if path.is_none() => {
                let value = rest.next().ok_or("--path needs a folder path")?;
                if value.trim().is_empty() {
                    return Err("--path needs a non-empty folder path".to_string());
                }
                path = Some(value.clone());
            }
            "--stop" if stop.is_none() => {
                stop = Some(
                    rest.next()
                        .ok_or("--stop needs a thread's ID, as --list shows it")?
                        .clone(),
                );
            }
            "--" => {
                if effort.is_some() {
                    return Err("--effort takes nothing but --resume".to_string());
                }
                if list
                    || stop.is_some()
                    || answer.is_some()
                    || unqueue.is_some()
                    || project.is_some()
                    || place.is_some()
                    || path.is_some()
                {
                    return Err(
                        "-- cannot be combined with --list, --stop, --answer, --unqueue, --project, --place, or --path"
                            .to_string(),
                    );
                }
                if instance.is_some() && resumed.is_some() {
                    return Err("--harness cannot be combined with --resume".to_string());
                }
                words.extend(rest.by_ref().cloned());
                if words.iter().all(|word| word.trim().is_empty()) {
                    return Err("-- needs a request after it".to_string());
                }
                return Ok(Command::Once {
                    resumed,
                    instance,
                    model,
                    mode,
                    message: words.join(" "),
                });
            }
            "--list" | "--resume" | "--harness" | "--model" | "--mode" | "--effort" | "--answer" | "--unqueue"
            | "--project" | "--place" | "--path" | "--stop" => {
                return Err(format!("{arg} is given twice"));
            }
            option if option.starts_with('-') => return Err(format!("no option {option}")),
            _ => words.push(arg.clone()),
        }
    }
    if list
        || stop.is_some()
        || resumed.is_some()
        || instance.is_some()
        || model.is_some()
        || mode.is_some()
        || effort.is_some()
        || answer.is_some()
        || unqueue.is_some()
        || project.is_some()
        || place.is_some()
        || path.is_some()
    {
        let alone = |what: &str| -> Result<(), String> {
            if resumed.is_none()
                && instance.is_none()
                && model.is_none()
                && mode.is_none()
                && effort.is_none()
                && answer.is_none()
                && unqueue.is_none()
                && project.is_none()
                && place.is_none()
                && path.is_none()
                && words.is_empty()
            {
                Ok(())
            } else {
                Err(format!("{what} takes nothing else"))
            }
        };
        if list {
            alone("--list")?;
            return if stop.is_none() {
                Ok(Command::List)
            } else {
                Err("--list takes nothing else".to_string())
            };
        }
        if let Some(thread) = stop {
            alone("--stop")?;
            return Ok(Command::Stop { thread });
        }
        if project.is_some() || place.is_some() || path.is_some() {
            let Some(thread) = resumed else {
                return Err("--project needs --resume ID, the thread to make a project".to_string());
            };
            if path.is_some() && (project.is_some() || place.is_some()) {
                return Err("use either --path or --project [--place], not both".to_string());
            }
            if project.is_none() && path.is_none() {
                return Err("--place needs --project NAME".to_string());
            }
            if model.is_some()
                || mode.is_some()
                || effort.is_some()
                || answer.is_some()
                || unqueue.is_some()
                || !words.is_empty()
            {
                return Err("--project takes nothing but --resume and an optional --place".to_string());
            }
            return Ok(Command::MakeProject {
                thread,
                name: project,
                place,
                path,
            });
        }
        if let Some(level) = effort {
            let Some(thread) = resumed else {
                return Err("--effort needs --resume ID, the thread to set".to_string());
            };
            return if model.is_none() && mode.is_none() && answer.is_none() && words.is_empty() {
                Ok(Command::SetEffort { thread, effort: level })
            } else {
                Err("--effort takes nothing but --resume".to_string())
            };
        }
        if let Some(queued) = unqueue {
            let Some(thread) = resumed else {
                return Err("--unqueue needs --resume ID, the message's thread".to_string());
            };
            return if model.is_none() && mode.is_none() && effort.is_none() && answer.is_none() && words.is_empty() {
                Ok(Command::Unqueue { thread, queued })
            } else {
                Err("--unqueue takes nothing but --resume".to_string())
            };
        }
        if let Some((request, chosen)) = answer {
            let Some(thread) = resumed else {
                return Err("--answer needs --resume ID, the request's thread".to_string());
            };
            return if model.is_none() && mode.is_none() && words.is_empty() {
                Ok(Command::Answer {
                    thread,
                    request,
                    answer: chosen,
                })
            } else {
                Err("--answer takes nothing but --resume".to_string())
            };
        }
        if instance.is_some() && resumed.is_some() {
            return Err("--harness cannot be combined with --resume".to_string());
        }
        if let Some(thread) = &resumed
            && words.is_empty()
        {
            match (&model, &mode) {
                (Some(_), Some(_)) => return Err("--model and --mode are set one at a time".to_string()),
                (Some(chosen), None) => {
                    return Ok(Command::SetModel {
                        thread: thread.clone(),
                        model: chosen.clone(),
                    });
                }
                (None, Some(chosen)) => {
                    return Ok(Command::SetMode {
                        thread: thread.clone(),
                        mode: chosen.clone(),
                    });
                }
                (None, None) => {}
            }
        }
        return if words.is_empty() {
            Ok(Command::Talk {
                resumed,
                instance,
                model,
                mode,
            })
        } else {
            Ok(Command::Once {
                resumed,
                instance,
                model,
                mode,
                message: words.join(" "),
            })
        };
    }
    match words.first().map(String::as_str) {
        None => Ok(Command::Talk {
            resumed: None,
            instance: None,
            model: None,
            mode: None,
        }),
        Some("status") if words.len() == 1 => Ok(Command::Status),
        Some("status") => Err("status takes nothing else".to_string()),
        Some("waits") if words.len() == 1 => Ok(Command::Waits),
        Some("waits") => Err("waits takes nothing else".to_string()),
        Some("end-wait") if words.len() == 2 => Ok(Command::EndWait { wait: words[1].clone() }),
        Some("end-wait") => Err("end-wait takes a wait's ID, as `crowbar-agent waits` shows it".to_string()),
        Some("default-mode") if words.len() == 1 => Ok(Command::DefaultMode { mode: None }),
        Some("default-mode") if words.len() == 2 => Ok(Command::DefaultMode {
            mode: Some(words[1].clone()),
        }),
        Some("default-mode") => Err("default-mode takes at most a mode".to_string()),
        Some(_) => Ok(Command::Once {
            resumed: None,
            instance: None,
            model: None,
            mode: None,
            message: words.join(" "),
        }),
    }
}

fn main() -> ExitCode {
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
        Command::SetModel { thread, model } => commands::set_model(&mut lever, thread, model),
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
    match ended {
        Ok(Ended::Done) => ExitCode::SUCCESS,
        Ok(Ended::Failed | Ended::Refused) => ExitCode::FAILURE,
        // As a program that Ctrl-C ended.
        Ok(Ended::Stopped) => ExitCode::from(130),
        // Ctrl-C while Lever was waited for.
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => ExitCode::from(130),
        Err(error) => {
            // A turn the Agent was working on goes on without this client.
            eprintln!("crowbar-agent: Lever went away: {error}.");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &[&str]) -> Result<Command, String> {
        command(&line.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn archive_and_delete_take_exactly_one_thread() {
        for op in ["archive", "delete"] {
            let flag = format!("--{op}");
            assert_eq!(
                read(&[&flag, "t-example"]),
                Ok(Command::Lifecycle {
                    op: op.into(),
                    thread: "t-example".into()
                })
            );
            assert!(read(&[&flag]).is_err());
            assert!(read(&[&flag, "t-example", "extra"]).is_err());
            assert!(read(&[&flag, "--list"]).is_err());
        }
    }

    #[test]
    fn the_command_line_is_read_as_the_usage_has_it() {
        let id = || Some("t-k3f9q2xz".to_string());
        assert_eq!(
            read(&[]),
            Ok(Command::Talk {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
            })
        );
        assert_eq!(
            read(&["what is my hostname?"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "what is my hostname?".into()
            })
        );
        // Words that were not put in quotes are one request all the same.
        assert_eq!(
            read(&["what", "time", "is", "it"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "what time is it".into()
            })
        );
        assert_eq!(
            read(&["--harness", "work-oc", "hello"]),
            Ok(Command::Once {
                resumed: None,
                instance: Some("work-oc".into()),
                model: None,
                mode: None,
                message: "hello".into(),
            })
        );
        assert_eq!(
            read(&["--harness", "work-oc"]),
            Ok(Command::Talk {
                resumed: None,
                instance: Some("work-oc".into()),
                model: None,
                mode: None,
            })
        );
        assert_eq!(read(&["--list"]), Ok(Command::List));
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz"]),
            Ok(Command::Talk {
                resumed: id(),
                instance: None,
                model: None,
                mode: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "and then?"]),
            Ok(Command::Once {
                resumed: id(),
                instance: None,
                model: None,
                mode: None,
                message: "and then?".into()
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--model", "stub/stub-2"]),
            Ok(Command::SetModel {
                thread: "t-k3f9q2xz".into(),
                model: "stub/stub-2".into(),
            })
        );
        assert_eq!(
            read(&["--model", "stub/stub-2", "hello"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: Some("stub/stub-2".into()),
                mode: None,
                message: "hello".into(),
            })
        );
        assert_eq!(
            read(&["--stop", "t-k3f9q2xz"]),
            Ok(Command::Stop {
                thread: "t-k3f9q2xz".into()
            })
        );
        assert_eq!(read(&["models"]), Ok(Command::Models { instance: None }));
        assert_eq!(
            read(&["models", "--harness", "work"]),
            Ok(Command::Models {
                instance: Some("work".into())
            })
        );
        assert_eq!(
            read(&["efforts", "stub/stub-1"]),
            Ok(Command::Efforts {
                instance: None,
                model: "stub/stub-1".into()
            })
        );
        assert_eq!(
            read(&["efforts", "--harness", "work", "stub/stub-1"]),
            Ok(Command::Efforts {
                instance: Some("work".into()),
                model: "stub/stub-1".into()
            })
        );
        assert_eq!(read(&["commands"]), Ok(Command::Commands { instance: None }));
        assert_eq!(
            read(&["commands", "--harness", "work"]),
            Ok(Command::Commands {
                instance: Some("work".into())
            })
        );
        assert_eq!(read(&["harnesses"]), Ok(Command::Harnesses));
        assert_eq!(
            read(&["harnesses", "check"]),
            Ok(Command::HarnessesCheck { instance: None })
        );
        assert_eq!(
            read(&["harnesses", "check", "opencode"]),
            Ok(Command::HarnessesCheck {
                instance: Some("opencode".into())
            })
        );
        assert_eq!(
            read(&["harnesses", "remove", "custom"]),
            Ok(Command::HarnessesRemove { id: "custom".into() })
        );
        assert_eq!(
            read(&["harnesses", "reset", "opencode"]),
            Ok(Command::HarnessesReset { id: "opencode".into() })
        );
        assert_eq!(
            read(&[
                "harnesses",
                "add",
                "my-acp",
                "acp",
                "/usr/local/bin/my-acp",
                "--name",
                "My ACP",
                "--arg",
                "--stdio",
                "--env",
                "FOO=bar",
                "--off",
            ]),
            Ok(Command::HarnessesAdd(AddHarnessArgs {
                id: "my-acp".into(),
                kind: HarnessKind::Acp,
                program: "/usr/local/bin/my-acp".into(),
                name: Some("My ACP".into()),
                accent: None,
                config_dir: None,
                args: vec!["--stdio".into()],
                env: BTreeMap::from([("FOO".into(), "bar".into())]),
                enabled: false,
            }))
        );
        assert_eq!(read(&["default-start"]), Ok(Command::DefaultStart { update: None }));
        assert_eq!(
            read(&["default-start", "--harness", "work", "--model", "m/1"]),
            Ok(Command::DefaultStart {
                update: Some(NewThreadStart {
                    instance: Some("work".into()),
                    model: Some("m/1".into()),
                    effort: None,
                    mode: None,
                })
            })
        );
        assert_eq!(read(&["waits"]), Ok(Command::Waits));
        assert_eq!(read(&["end-wait", "w-1"]), Ok(Command::EndWait { wait: "w-1".into() }));
        assert!(read(&["end-wait"]).is_err());
        assert!(read(&["waits", "now"]).is_err());
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--effort", "high"]),
            Ok(Command::SetEffort {
                thread: "t-k3f9q2xz".into(),
                effort: "high".into()
            })
        );
        assert!(read(&["--effort", "high"]).is_err());
        assert!(read(&["--resume", "t-k3f9q2xz", "--effort", "high", "and a request"]).is_err());
        assert!(read(&["efforts"]).is_err());
        assert_eq!(
            read(&["free-models"]),
            Ok(Command::FreeModels {
                instance: None,
                enabled: None
            })
        );
        assert_eq!(
            read(&["free-models", "on"]),
            Ok(Command::FreeModels {
                instance: None,
                enabled: Some(true)
            })
        );
        assert_eq!(
            read(&["free-models", "off"]),
            Ok(Command::FreeModels {
                instance: None,
                enabled: Some(false)
            })
        );
        assert_eq!(
            read(&["free-models", "--harness", "work", "on"]),
            Ok(Command::FreeModels {
                instance: Some("work".into()),
                enabled: Some(true)
            })
        );
        assert_eq!(read(&["login"]), Ok(Command::Login { instance: None }));
        assert_eq!(
            read(&["login", "--harness", "work"]),
            Ok(Command::Login {
                instance: Some("work".into())
            })
        );
        assert_eq!(
            read(&["login", "crowbar-agent-signin://claude-work"]),
            Ok(Command::Login {
                instance: Some("claude-work".into())
            })
        );
        assert_eq!(read(&["status"]), Ok(Command::Status));
        assert_eq!(read(&["--help"]), Ok(Command::Help));
        assert_eq!(read(&["--version"]), Ok(Command::Version));
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--mode", "full-access"]),
            Ok(Command::SetMode {
                thread: "t-k3f9q2xz".into(),
                mode: "full-access".into(),
            })
        );
        assert_eq!(
            read(&["--mode", "plan", "look around"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: Some("plan".into()),
                message: "look around".into(),
            })
        );
        assert_eq!(
            read(&["--mode", "full-access"]),
            Ok(Command::Talk {
                resumed: None,
                instance: None,
                model: None,
                mode: Some("full-access".into()),
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--answer", "r-1a2b3c4d5e6f", "once"]),
            Ok(Command::Answer {
                thread: "t-k3f9q2xz".into(),
                request: "r-1a2b3c4d5e6f".into(),
                answer: "once".into(),
            })
        );
        assert_eq!(read(&["default-mode"]), Ok(Command::DefaultMode { mode: None }));
        assert_eq!(
            read(&["default-mode", "full-access"]),
            Ok(Command::DefaultMode {
                mode: Some("full-access".into())
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--project", "alpha"]),
            Ok(Command::MakeProject {
                thread: "t-k3f9q2xz".into(),
                name: Some("alpha".into()),
                place: None,
                path: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--project", "beta", "--place", "~/Code"]),
            Ok(Command::MakeProject {
                thread: "t-k3f9q2xz".into(),
                name: Some("beta".into()),
                place: Some("~/Code".into()),
                path: None,
            })
        );
        assert_eq!(
            read(&["--resume", "t-k3f9q2xz", "--path", "~/Work/existing"]),
            Ok(Command::MakeProject {
                thread: "t-k3f9q2xz".into(),
                name: None,
                place: None,
                path: Some("~/Work/existing".into()),
            })
        );
    }

    #[test]
    fn a_request_that_starts_with_a_commands_name_goes_after_two_dashes_or_in_quotes() {
        assert_eq!(
            read(&["--", "status", "of", "my", "disk"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "status of my disk".into()
            })
        );
        assert_eq!(
            read(&["status of my disk"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "status of my disk".into()
            })
        );
        assert_eq!(
            read(&["--", "login", "to", "what"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "login to what".into()
            })
        );
        assert_eq!(
            read(&["--", "--list"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "--list".into()
            })
        );
        // A dash inside a request is the request's.
        assert_eq!(
            read(&["what", "does", "-h", "do"]),
            Ok(Command::Once {
                resumed: None,
                instance: None,
                model: None,
                mode: None,
                message: "what does -h do".into()
            })
        );
    }

    #[test]
    fn a_command_line_that_asks_for_nothing_the_client_does_is_refused() {
        for line in [
            &["--resume"][..],
            &["--harness"][..],
            &["--harness", " "][..],
            &["--harness", "a", "--harness", "b"][..],
            &["--harness", "a", "--resume", "t-k3f9q2xz"][..],
            &["--model"][..],
            &["--model", " "][..],
            &["--stop"][..],
            &["--list", "now"],
            &["--list", "--resume", "t-k3f9q2xz"],
            &["--list", "--model", "stub/stub-1"],
            &["--stop", "t-k3f9q2xz", "extra"],
            &["--stop", "t-k3f9q2xz", "--resume", "t-k3f9q2xz"],
            &["--stop", "t-k3f9q2xz", "--model", "stub/stub-1"],
            &["--frobnicate"],
            &["status", "now"],
            &["models", "now"],
            &["login", "now"],
            &["free-models", "maybe"],
            &["harnesses", "bogus"],
            &["harnesses", "remove"],
            &["harnesses", "reset"],
            &["harnesses", "add", "only-one"],
            &["--mode"][..],
            &["--answer", "r-1"][..],
            &["--answer", "r-1", "once"][..],
            &["--resume", "t-k3f9q2xz", "--answer", "r-1", "once", "extra"][..],
            &["--resume", "t-k3f9q2xz", "--model", "m", "--mode", "plan"][..],
            &["--list", "--mode", "plan"][..],
            &["default-mode", "plan", "now"][..],
            &["default-start", "--clear", "--harness", "work"][..],
            &["free-models", "on", "extra"],
            &["--"],
            &["--resume", "t-k3f9q2xz", "--"],
            &["--", " "],
            &["--resume", "t-k3f9q2xz", "--resume", "t-other"],
            &["--model", "a", "--model", "b"],
            &["--stop", "t-k3f9q2xz", "--stop", "t-other"],
            &["--list", "--list"],
            &["--project", "alpha"],
            &["--resume", "t-k3f9q2xz", "--project"],
            &["--resume", "t-k3f9q2xz", "--project", " "],
            &["--resume", "t-k3f9q2xz", "--place", "~/Code"],
            &["--resume", "t-k3f9q2xz", "--project", "a", "--path", "~/x"],
            &[
                "--resume",
                "t-k3f9q2xz",
                "--project",
                "a",
                "--place",
                "~/Code",
                "--path",
                "~/x",
            ],
            &["--resume", "t-k3f9q2xz", "--project", "a", "hello"],
        ] {
            assert!(read(line).is_err(), "{line:?}");
        }
    }
}
