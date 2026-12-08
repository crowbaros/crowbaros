// SPDX-License-Identifier: MIT
//! `crowbar-install`: thin CLI face on `crowbar_vendor_apps` (ADR 0040,
//! ADR 0049).

#![deny(unsafe_code)]

use crowbar_actions::root_helper;
use crowbar_actions::terminal;
use crowbar_vendor_apps::{install, is_systems_root};
use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  crowbar-install <name>             install the app this recipe names
  crowbar-install --list             show each installed app and its version
  crowbar-install --update [<name>]  install a newer release of each app that does not update itself
  crowbar-install --remove <name>    remove the app, and keep its settings and data

Recipes are read from ~/.config/crowbaros/recipes/<name>.toml, then from
/usr/share/crowbaros/recipes/<name>.toml. Apps go in
~/.local/share/crowbaros/apps/, and their programs are linked into ~/.local/bin.";

enum Command {
    Help,
    Install(String),
    List,
    Update(Vec<String>),
    Remove(String),
}

fn parse(args: &[String]) -> Result<Command, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Ok(match args.as_slice() {
        ["--help" | "-h"] => Command::Help,
        ["--list"] => Command::List,
        ["--update", names @ ..] if names.iter().all(|n| !n.starts_with('-')) => {
            Command::Update(names.iter().map(ToString::to_string).collect())
        }
        ["--remove", name] if !name.starts_with('-') => Command::Remove(name.to_string()),
        [name] if !name.starts_with('-') => Command::Install(name.to_string()),
        _ => return Err(USAGE.into()),
    })
}

fn run(command: Command) -> Result<(), String> {
    if let Command::Help = command {
        println!("{USAGE}");
        return Ok(());
    }
    if is_systems_root() {
        return Err(
            "crowbar-install runs as the person, never as root: nothing a vendor ships is installed as root".into(),
        );
    }
    root_helper::take_password_at_terminal();
    let cx = install::Context::from_env()?;
    match command {
        Command::Help => Ok(()),
        Command::Install(name) => install::install(&cx, &name),
        Command::List => install::list(&cx),
        Command::Update(names) => install::update(&cx, &names),
        Command::Remove(name) => install::remove(&cx, &name),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = parse(&args).and_then(run);
    terminal::reraise_caught_signal();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("crowbar-install: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn each_command_reads_as_it_should() {
        assert!(matches!(parse(&strings(&["codex"])), Ok(Command::Install(n)) if n == "codex"));
        assert!(matches!(parse(&strings(&["--list"])), Ok(Command::List)));
        assert!(matches!(parse(&strings(&["--update"])), Ok(Command::Update(n)) if n.is_empty()));
        assert!(matches!(parse(&strings(&["--update", "codex"])), Ok(Command::Update(n)) if n == ["codex"]));
        assert!(matches!(parse(&strings(&["--remove", "codex"])), Ok(Command::Remove(n)) if n == "codex"));
        for bad in [&[][..], &["--remove"], &["--frob"], &["a", "b"], &["--list", "x"]] {
            assert!(parse(&strings(bad)).is_err(), "{bad:?}");
        }
    }
}
