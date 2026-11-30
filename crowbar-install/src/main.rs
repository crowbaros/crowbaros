//! `crowbar-install`: installs a vendor app from its vendor's own release,
//! as the person, from a recipe (ADR 0040). See README.md.

mod beneath;
mod checksum;
mod desktop_entry;
mod exec;
mod fetch;
mod format;
mod install;
mod journal;
mod launcher;
mod machine;
mod origin;
mod recipe;
mod step;
mod store;
#[cfg(test)]
mod testdir;
mod version;
mod void;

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
            Command::Update(names.iter().map(|n| n.to_string()).collect())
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
    let cx = install::Context::from_env()?;
    match command {
        Command::Help => Ok(()),
        Command::Install(name) => install::install(&cx, &name),
        Command::List => install::list(&cx),
        Command::Update(names) => install::update(&cx, &names),
        Command::Remove(name) => install::remove(&cx, &name),
    }
}

/// Whether this process is the system's root: user ID 0, which is 0 outside
/// any user namespace too. Root inside a namespace of its own, as Base's
/// build root runs its tests, is an ordinary account outside it and can
/// change nothing root owns. A mapping that cannot be read counts as root.
fn is_systems_root() -> bool {
    // SAFETY: geteuid(2) takes nothing and cannot fail.
    let uid = unsafe { libc::geteuid() };
    uid == 0
        && std::fs::read_to_string("/proc/self/uid_map")
            .map(|map| outside_id(&map, uid) == Some(0))
            .unwrap_or(true)
}

/// The user ID outside this namespace that `uid` inside it is, from the
/// lines of `/proc/self/uid_map`: `<inside> <outside> <count>`. None when
/// no line maps it.
fn outside_id(map: &str, uid: u32) -> Option<u32> {
    map.lines().find_map(|line| {
        let mut words = line.split_whitespace().map(|w| w.parse::<u64>().ok());
        let (inside, outside, count) = (words.next()??, words.next()??, words.next()??);
        let uid = u64::from(uid);
        (inside <= uid && uid < inside + count).then(|| (outside + uid - inside) as u32)
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = parse(&args).and_then(run);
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
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn root_is_the_system_s_only_where_it_maps_to_root_outside() {
        // The system's own namespace, and a container that shares its IDs.
        assert_eq!(outside_id("         0          0 4294967295\n", 0), Some(0));
        // `unshare -r`, as Base's build root runs its tests, and a namespace
        // with subordinate IDs besides.
        assert_eq!(outside_id("         0       1000          1\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 0), Some(1000));
        assert_eq!(outside_id("0 1000 1\n1 100000 65536\n", 5), Some(100004));
        assert_eq!(outside_id("1 100000 65536\n", 0), None);
        assert_eq!(outside_id("garbage\n", 0), None);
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
