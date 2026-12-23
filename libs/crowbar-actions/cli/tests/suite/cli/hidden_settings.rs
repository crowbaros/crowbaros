// SPDX-License-Identifier: MIT

use super::TempHome;
use crowbar_actions::ActionId;
use crowbar_protocol::lever::action_tool_name;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BWRAP: &str = "bwrap";

fn namespaces() -> bool {
    let started = Command::new(BWRAP)
        .args(["--unshare-user", "--bind", "/", "/", "true"])
        .output();
    let works = started.is_ok_and(|ended| ended.status.success());
    if !works {
        let why = "bwrap cannot start a user and mount namespace for this account";
        assert!(std::env::var_os("CROWBAR_ISOLATION_TESTS").is_none(), "{why}");
        let said = format!("SKIPPED hidden settings: {why}\n");
        std::io::stderr().write_all(said.as_bytes()).unwrap();
    }
    works
}

struct Account {
    home: TempHome,
    empty: PathBuf,
}

impl Account {
    fn new(label: &str) -> Self {
        let home = TempHome::new(label);
        let empty = home.root.join("empty");
        fs::create_dir(&empty).unwrap();
        fs::create_dir(home.root.join("person")).unwrap();
        Self { home, empty }
    }

    fn person(&self) -> PathBuf {
        self.home.root.join("person")
    }

    fn at(&self, place: &str) -> String {
        self.person().join(place).to_str().unwrap().to_owned()
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.person())
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("CROWBAR_THREAD_ID", "t-1")
            .env("CROWBAR_DISPLAY_SOCKET", "")
            .env("XDG_RUNTIME_DIR", self.home.root.join("no-runtime-folder"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_crowbar")).args(args).output().unwrap()
    }

    fn sandboxed(&self, mounts: &[String], args: &[&str]) -> Output {
        self.sandbox(mounts)
            .arg(env!("CARGO_BIN_EXE_crowbar"))
            .args(args)
            .output()
            .unwrap()
    }

    fn sandbox(&self, mounts: &[String]) -> Command {
        let mut command = self.command(BWRAP);
        command.args(["--unshare-user", "--die-with-parent", "--dev-bind", "/", "/"]);
        if Path::new("/run/user").is_dir() {
            command.arg("--ro-bind").arg(&self.empty).arg("/run/user");
        }
        command.args(mounts).arg("--");
        command
    }

    fn cover(&self, folder: &str) -> Vec<String> {
        words(&["--ro-bind", self.empty.to_str().unwrap(), &self.at(folder)])
    }

    fn files(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        fn walk(folder: &Path, found: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() && !path.is_symlink() {
                    walk(&path, found);
                }
                found.insert(path.clone(), fs::read(&path).ok());
            }
        }
        let mut found = BTreeMap::new();
        walk(&self.home.root, &mut found);
        found
    }
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn answer(output: &Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refusal(tool: &str) -> String {
    format!("This command cannot see the person's settings here, so use the Crowbar tool {tool} instead.")
}

fn assert_refused(output: &Output, tool: &str, about: &str) {
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "{about}: {said}");
    assert!(output.stdout.is_empty(), "{about}");
    let error: Value = serde_json::from_slice(&output.stderr).unwrap_or_else(|_| panic!("{about}: {said}"));
    let expected = json!({"error": {"kind": "unavailable", "message": refusal(tool)}});
    assert_eq!(error, expected, "{about}");
}

fn settings_actions() -> Vec<(ActionId, Value)> {
    ActionId::ALL
        .iter()
        .copied()
        .filter(|id| match id.thing() {
            "appearance" | "default-apps" | "idle-art" | "input" | "profile" | "spelling" | "time-format"
            | "vendor-apps" | "wallpaper" | "windows placement" | "zone-suggestions" => true,
            "theme" => *id != ActionId::ThemeValidate,
            "power" => matches!(id, ActionId::PowerGet | ActionId::PowerSet),
            "apps" | "bluetooth" | "clock" | "diagnostics" | "displays" | "git" | "network" | "record" | "services"
            | "snapshots" | "software" | "sound" | "system-copy" | "time-zone" | "transfer" | "viewer" | "windows"
            | "workspaces" => false,
            thing => panic!("say here whether the actions on {thing} keep settings"),
        })
        .map(|id| {
            let args = match id {
                ActionId::VendorAppsShow | ActionId::VendorAppsInstall | ActionId::VendorAppsRemove => {
                    json!({"name": "example"})
                }
                ActionId::VendorAppsSave => json!({"name": "example", "toml": ""}),
                _ => json!({}),
            };
            (id, args)
        })
        .collect()
}

#[test]
fn drafts_a_sandbox_hides_are_refused_and_never_listed_as_none() {
    if !namespaces() {
        return;
    }
    let account = Account::new("hidden-drafts");
    answer(&account.run(&["theme", "create", "Night Ferry", "--json"]));
    fs::create_dir(account.at(".config/git")).unwrap();
    fs::write(account.at(".config/git/config"), "[user]\n").unwrap();
    let drafts = answer(&account.run(&["theme", "drafts", "--json"]));
    assert_eq!(drafts["drafts"].as_array().unwrap().len(), 1);

    let config = account.at(".config");
    let git = account.at(".config/git");
    let git_file = account.at(".config/git/config");
    let read_only = |granted: &[&str]| {
        let mut mounts = words(&["--tmpfs", &config]);
        mounts.extend(words(granted));
        mounts.extend(words(&["--remount-ro", &config]));
        mounts
    };
    for (cover, mounts) in [
        ("an empty folder", account.cover(".config")),
        ("the settings folder alone", account.cover(".config/crowbaros")),
        ("an empty filesystem", read_only(&[])),
        ("one with Git's settings", read_only(&["--ro-bind", &git, &git])),
        ("one with a Git file", read_only(&["--ro-bind", &git_file, &git_file])),
        (
            "one with a link",
            read_only(&["--symlink", "/nowhere", &account.at(".config/npm")]),
        ),
        ("a writable filesystem", words(&["--tmpfs", &config])),
        ("one with a folder of its own", read_only(&["--dir", &git])),
        (
            "a writable one with a folder of its own",
            words(&["--tmpfs", &config, "--dir", &git]),
        ),
        (
            "one that cannot be listed",
            words(&["--perms", "0111", "--tmpfs", &config, "--remount-ro", &config]),
        ),
        (
            "one that cannot be entered",
            words(&["--perms", "0000", "--tmpfs", &config, "--remount-ro", &config]),
        ),
        ("the whole home", account.cover("")),
    ] {
        let hidden = account.sandboxed(&mounts, &["theme", "drafts", "--json"]);
        assert_refused(&hidden, "theme_drafts", cover);
    }

    let told = account.sandboxed(&account.cover(".config"), &["theme", "drafts"]);
    assert_eq!(told.status.code(), Some(4));
    assert_eq!(
        String::from_utf8(told.stderr).unwrap(),
        format!("crowbar: unavailable: {}\n", refusal("theme_drafts"))
    );
    let settings = account.at(".config/crowbaros");
    let copied = account.at("copied");
    let copy = Command::new("cp").args(["-r", &settings, &copied]).status().unwrap();
    assert!(copy.success());
    let on_the_filesystem = r#"cp -r "$1" "$2" && shift 2 && exec "$@""#;
    let crowbar = env!("CARGO_BIN_EXE_crowbar");
    let mut kept = account.sandbox(&words(&["--tmpfs", &config]));
    kept.args(["sh", "-c", on_the_filesystem, "sh", &copied, &settings]);
    kept.args([crowbar, "theme", "drafts", "--json"]);
    for (seen, about) in [
        (account.sandboxed(&[], &["theme", "drafts", "--json"]), "no cover"),
        (kept.output().unwrap(), "settings on the filesystem itself"),
        (
            account.sandboxed(
                &words(&["--perms", "0111", "--tmpfs", &config, "--bind", &settings, &settings]),
                &["theme", "drafts", "--json"],
            ),
            "settings left readable in a folder that cannot be listed",
        ),
    ] {
        assert_eq!(answer(&seen), drafts, "{about}");
    }
}

#[test]
fn a_folder_of_the_persons_own_that_refuses_them_is_not_called_hidden() {
    let account = Account::new("refused");
    let config = account.at(".config");
    fs::create_dir(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o000)).unwrap();
    let refused = account.run(&["spelling", "get", "--json"]);
    fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!String::from_utf8_lossy(&refused.stderr).contains("Crowbar tool"));
}

#[test]
fn a_cover_is_found_through_a_link_and_through_xdg_config_home() {
    if !namespaces() {
        return;
    }
    let account = Account::new("hidden-elsewhere");
    fs::create_dir_all(account.at("dotfiles/config")).unwrap();
    symlink("dotfiles/config", account.at(".config")).unwrap();
    let args = ["spelling", "set", "--enabled", "false", "--json"];
    let hidden = account.sandboxed(&account.cover("dotfiles/config"), &args);
    assert_refused(&hidden, "spelling_set", "a linked folder");

    let elsewhere = account.home.xdg_config.clone();
    fs::create_dir(&elsewhere).unwrap();
    let elsewhere = elsewhere.to_str().unwrap();
    let cover = words(&["--ro-bind", account.empty.to_str().unwrap(), elsewhere]);
    let hidden = account
        .sandbox(&cover)
        .arg(env!("CARGO_BIN_EXE_crowbar"))
        .args(args)
        .env("XDG_CONFIG_HOME", elsewhere)
        .output()
        .unwrap();
    assert_refused(&hidden, "spelling_set", "XDG_CONFIG_HOME");
}

#[test]
fn every_action_on_hidden_settings_names_its_tool_and_changes_nothing() {
    if !namespaces() {
        return;
    }
    let account = Account::new("hidden-actions");
    fs::create_dir(account.at(".config")).unwrap();
    let before = account.files();
    let actions = settings_actions();
    for mounts in [account.cover(".config"), words(&["--tmpfs", &account.at(".config")])] {
        for (id, args) in &actions {
            let mut command: Vec<&str> = id.thing().split(' ').collect();
            let input = args.to_string();
            command.extend([id.act(), "--json", "--input", &input]);
            let tool = action_tool_name(id.thing(), id.act());
            assert_refused(&account.sandboxed(&mounts, &command), &tool, &tool);
        }
    }
    assert_eq!(account.files(), before);
}

#[test]
fn a_terminal_for_a_thread_is_not_opened_with_a_default_that_may_not_be_the_persons() {
    if !namespaces() {
        return;
    }
    let account = Account::new("hidden-terminal");
    fs::create_dir(account.at(".config")).unwrap();
    let folder = account.at("");
    let opened = account
        .sandbox(&account.cover(".config"))
        .arg(env!("CARGO_BIN_EXE_crowbar"))
        .args(["apps", "open-folder", "terminal", &folder, "--json"])
        .env("WAYLAND_DISPLAY", "/nonexistent/thread-display")
        .output()
        .unwrap();
    assert_refused(&opened, "apps_open_folder", "apps open-folder");
}

#[test]
fn a_new_account_has_no_drafts_and_the_defaults() {
    let account = Account::new("new-account");
    assert_new(&account, None, "no sandbox");
}

#[test]
fn a_sandbox_that_hides_nothing_leaves_a_new_account_its_defaults() {
    if !namespaces() {
        return;
    }
    let account = Account::new("visible");
    let config = account.at(".config");
    let other = account.home.root.join("other");
    fs::create_dir_all(other.join("fontconfig")).unwrap();
    let other = other.to_str().unwrap();
    let empty = account.empty.to_str().unwrap();
    assert_new(&account, Some(&[]), "only a namespace");
    assert_new(
        &account,
        Some(&words(&["--tmpfs", &account.at("")])),
        "a home on a mount of its own",
    );
    fs::create_dir(&config).unwrap();
    for (mounts, about) in [
        (words(&["--ro-bind", other, &config]), "settings of other programs"),
        (words(&["--bind", other, &config]), "a bind mount"),
        (
            words(&["--bind", empty, &config]),
            "an empty folder that keeps what is written",
        ),
    ] {
        assert_new(&account, Some(&mounts), about);
    }
    let set = |args: &[&str]| account.sandboxed(&words(&["--bind", other, &config]), args);
    answer(&set(&["spelling", "set", "--enabled", "false", "--json"]));
    let read_only = words(&["--ro-bind", other, &config]);
    let spelling = answer(&account.sandboxed(&read_only, &["spelling", "get", "--json"]));
    assert_eq!(spelling["enabled"], false);
    fs::remove_dir(&config).unwrap();
    symlink(other, &config).unwrap();
    let spelling = answer(&account.sandboxed(&[], &["spelling", "get", "--json"]));
    assert_eq!(spelling["enabled"], false);
}

fn assert_new(account: &Account, mounts: Option<&[String]>, about: &str) {
    let run = |args: &[&str]| {
        let output = mounts.map_or_else(|| account.run(args), |mounts| account.sandboxed(mounts, args));
        assert!(
            output.status.success(),
            "{about}, {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        answer(&output)
    };
    assert_eq!(run(&["theme", "drafts", "--json"])["drafts"], json!([]), "{about}");
    assert_eq!(run(&["spelling", "get", "--json"])["enabled"], true, "{about}");
    assert_eq!(run(&["zone-suggestions", "get", "--json"])["enabled"], true, "{about}");
    assert!(run(&["default-apps", "get", "--json"]).is_object(), "{about}");
    assert!(run(&["idle-art", "get", "--json"]).is_object(), "{about}");
    assert!(run(&["vendor-apps", "list", "--json"]).is_object(), "{about}");
}
