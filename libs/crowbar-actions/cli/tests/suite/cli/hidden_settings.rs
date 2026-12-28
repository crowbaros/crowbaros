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
const SPELLING_OFF: &str = r#"{"schema_version":1,"enabled":false,"words":[]}"#;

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
        fs::create_dir_all(home.root.join("home/person")).unwrap();
        Self { home, empty }
    }

    fn person(&self) -> PathBuf {
        self.home.root.join("home/person")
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

fn own(page: &Value) -> Vec<&str> {
    let themes = page["themes"].as_array().unwrap().iter();
    themes
        .filter(|theme| theme["origin"] == "personal")
        .filter_map(|theme| theme["id"].as_str())
        .collect()
}

fn refusal(tool: &str) -> String {
    format!("This command cannot see the person's settings here, so use the Crowbar tool {tool} instead.")
}

fn read_only(folder: &str) -> Vec<String> {
    words(&["--ro-bind", folder, folder])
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
            "appearance" | "default-apps" | "idle-art" | "input" | "spelling" | "time-format" | "vendor-apps"
            | "wallpaper" | "zone-suggestions" => true,
            "theme" => *id != ActionId::ThemeValidate,
            "power" => matches!(id, ActionId::PowerGet | ActionId::PowerSet),
            "windows" => id.act().starts_with("placement-"),
            "apps" | "bluetooth" | "clock" | "diagnostics" | "displays" | "fonts" | "git" | "icon-packs"
            | "network" | "record" | "remote" | "services" | "snapshots" | "software" | "sound" | "system-copy"
            | "time-zone" | "transfer" | "viewer" | "workspaces" => false,
            thing => panic!("say here whether the actions on {thing} keep settings"),
        })
        .map(|id| {
            let args = match id {
                ActionId::VendorAppsShow
                | ActionId::VendorAppsInstall
                | ActionId::VendorAppsRemove
                | ActionId::VendorAppsNext
                | ActionId::VendorAppsDiscard => {
                    json!({"name": "example"})
                }
                ActionId::VendorAppsAddWebsite => json!({"address": "example.org"}),
                ActionId::VendorAppsSave => json!({"name": "example", "toml": ""}),
                _ => json!({}),
            };
            (id, args)
        })
        .collect()
}

#[test]
fn themes_a_sandbox_hides_are_refused_and_never_listed_as_none() {
    if !namespaces() {
        return;
    }
    let account = Account::new("hidden-themes");
    answer(&account.run(&["theme", "create", "Night Ferry", "--json"]));
    fs::create_dir(account.at(".config/git")).unwrap();
    fs::write(account.at(".config/git/config"), "[user]\n").unwrap();
    let themes = answer(&account.run(&["theme", "list", "--json"]));
    assert_eq!(own(&themes), ["night-ferry"]);

    let config = account.at(".config");
    let git = account.at(".config/git");
    let git_file = account.at(".config/git/config");
    let recipes = account.at(".config/crowbaros/recipes");
    let empty = account.empty.to_str().unwrap();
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
        (
            "one that cannot be listed, with recipes mounted back",
            words(&[
                "--perms",
                "0111",
                "--tmpfs",
                &config,
                "--ro-bind",
                empty,
                &recipes,
                "--remount-ro",
                &config,
            ]),
        ),
        (
            "a writable one with recipes mounted back",
            words(&["--tmpfs", &config, "--ro-bind", empty, &recipes]),
        ),
    ] {
        let hidden = account.sandboxed(&mounts, &["theme", "list", "--json"]);
        assert_refused(&hidden, "theme_list", cover);
    }

    let told = account.sandboxed(&account.cover(".config"), &["theme", "list"]);
    assert_eq!(told.status.code(), Some(4));
    assert_eq!(
        String::from_utf8(told.stderr).unwrap(),
        format!("crowbar: unavailable: {}\n", refusal("theme_list"))
    );
    let settings = account.at(".config/crowbaros");
    let copied = account.at("copied");
    let copy = Command::new("cp").args(["-r", &settings, &copied]).status().unwrap();
    assert!(copy.success());
    let on_the_filesystem = r#"cp -r "$1" "$2" && shift 2 && exec "$@""#;
    let crowbar = env!("CARGO_BIN_EXE_crowbar");
    let mut kept = account.sandbox(&words(&["--tmpfs", &config]));
    kept.args(["sh", "-c", on_the_filesystem, "sh", &copied, &settings]);
    kept.args([crowbar, "theme", "list", "--json"]);
    for (seen, about) in [
        (account.sandboxed(&[], &["theme", "list", "--json"]), "no cover"),
        (kept.output().unwrap(), "settings on the filesystem itself"),
        (
            account.sandboxed(
                &words(&["--perms", "0111", "--tmpfs", &config, "--bind", &settings, &settings]),
                &["theme", "list", "--json"],
            ),
            "settings left readable in a folder that cannot be listed",
        ),
    ] {
        assert_eq!(own(&answer(&seen)), own(&themes), "{about}");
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
fn a_cover_over_the_place_a_link_leads_to_is_found_though_the_link_leads_nowhere() {
    if !namespaces() {
        return;
    }
    let account = Account::new("broken-link");
    let settings = account.at("dotfiles/config/crowbaros");
    fs::create_dir_all(&settings).unwrap();
    fs::write(format!("{settings}/spelling.json"), SPELLING_OFF).unwrap();
    let dotfiles = account.at("dotfiles");
    let get = ["spelling", "get", "--json"];
    let set = ["spelling", "set", "--enabled", "false", "--json"];
    let covers = [
        account.cover("dotfiles"),
        words(&["--tmpfs", &dotfiles, "--remount-ro", &dotfiles]),
    ];
    symlink("dotfiles/config", account.at("chain")).unwrap();
    for target in ["dotfiles/config", &account.at("dotfiles/config"), "chain"] {
        symlink(target, account.at(".config")).unwrap();
        assert_eq!(answer(&account.sandboxed(&[], &get))["enabled"], false, "{target}");
        for cover in &covers {
            assert_refused(&account.sandboxed(cover, &get), "spelling_get", target);
            assert_refused(&account.sandboxed(cover, &set), "spelling_set", target);
        }
        fs::remove_file(account.at(".config")).unwrap();
    }
    symlink("dotfiles/none", account.at(".config")).unwrap();
    assert_eq!(answer(&account.sandboxed(&[], &get))["enabled"], true);
}

#[test]
fn settings_that_are_links_are_read_from_a_read_only_mount_of_their_own() {
    if !namespaces() {
        return;
    }
    let account = Account::new("linked-settings");
    let settings = account.at(".config/crowbaros");
    fs::create_dir_all(&settings).unwrap();
    fs::create_dir(account.at("dotfiles")).unwrap();
    fs::write(account.at("dotfiles/spelling.json"), SPELLING_OFF).unwrap();
    symlink("../../dotfiles/spelling.json", format!("{settings}/spelling.json")).unwrap();
    let config = account.at(".config");
    let get = ["spelling", "get", "--json"];
    let own_mount = read_only(&settings);
    let mut mounted_back = words(&["--tmpfs", &config]);
    mounted_back.extend(own_mount.clone());
    mounted_back.extend(words(&["--remount-ro", &config]));
    for mut mounts in [own_mount, mounted_back] {
        assert_eq!(answer(&account.sandboxed(&mounts, &get))["enabled"], false);
        mounts.extend(account.cover("dotfiles"));
        assert_refused(&account.sandboxed(&mounts, &get), "spelling_get", "broken links");
    }
}

#[test]
fn a_cover_with_other_folders_mounted_back_into_it_is_found_through_any_link() {
    if !namespaces() {
        return;
    }
    let account = Account::new("mounted-back");
    let config = account.at("dotfiles/config");
    fs::create_dir_all(&config).unwrap();
    symlink("dotfiles/config", account.at(".config")).unwrap();
    let linked_home = account.home.root.join("linked");
    symlink(account.person(), &linked_home).unwrap();

    let private = TempHome::within(Path::new("/dev/shm"), "mounted-back");
    let cover = private.root.join("setup/deny2");
    let mut mounts = words(&["--ro-bind", cover.to_str().unwrap(), &config]);
    for folder in ["containers", "fontconfig", "go/telemetry", "matplotlib"] {
        let other = cover.join(folder);
        fs::create_dir_all(&other).unwrap();
        mounts.extend(words(&[
            "--ro-bind",
            other.to_str().unwrap(),
            &format!("{config}/{folder}"),
        ]));
    }
    fs::create_dir(cover.join("git")).unwrap();
    let git = cover.join("git/config");
    fs::write(&git, "[user]\n").unwrap();
    mounts.extend(words(&[
        "--ro-bind",
        git.to_str().unwrap(),
        &format!("{config}/git/config"),
    ]));

    for (home, xdg, about) in [
        (account.person(), None, "a linked ~/.config"),
        (linked_home.clone(), None, "a linked home"),
        (account.person(), Some(linked_home.join(".config")), "XDG_CONFIG_HOME"),
        (account.person(), Some(PathBuf::from(&config)), "no link"),
    ] {
        let mut command = account.sandbox(&mounts);
        command.args([env!("CARGO_BIN_EXE_crowbar"), "spelling", "get", "--json"]);
        command.env("HOME", home);
        if let Some(xdg) = xdg {
            command.env("XDG_CONFIG_HOME", xdg);
        }
        assert_refused(&command.output().unwrap(), "spelling_get", about);
    }
}

#[test]
fn a_temporary_filesystem_without_the_settings_is_a_cover_where_they_belong_or_when_read_only() {
    if !namespaces() {
        return;
    }
    let account = Account::new("temporary");
    let home = account.at("");
    let elsewhere = account.home.root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let place = elsewhere.to_str().unwrap();
    let run = |mounts: &[String], xdg: Option<&Path>, args: &[&str]| {
        let mut command = account.sandbox(mounts);
        command.arg(env!("CARGO_BIN_EXE_crowbar")).args(args);
        if let Some(xdg) = xdg {
            command.env("XDG_CONFIG_HOME", xdg);
        }
        command.output().unwrap()
    };
    let list = ["theme", "list", "--json"];
    let set = ["spelling", "set", "--enabled", "false", "--json"];

    let whole_home = words(&["--tmpfs", &home, "--dir", &account.at(".config"), "--remount-ro", &home]);
    assert_refused(&run(&whole_home, None, &list), "theme_list", "a read-only home");
    let writable = words(&["--tmpfs", place]);
    assert_refused(&run(&writable, Some(&elsewhere), &list), "theme_list", "themes");
    assert_refused(&run(&writable, Some(&elsewhere), &set), "spelling_set", "a lost change");
    let read_only = words(&["--tmpfs", place, "--remount-ro", place]);
    let inside = elsewhere.join("program/config");
    assert_refused(&run(&read_only, Some(&inside), &list), "theme_list", "read-only");

    for xdg in [elsewhere.join("config"), inside] {
        assert!(own(&answer(&run(&writable, Some(&xdg), &list))).is_empty());
        assert_eq!(answer(&run(&writable, Some(&xdg), &set))["enabled"], false);
    }
}

#[test]
fn settings_kept_on_a_temporary_filesystem_are_seen_once_each_has_its_place() {
    if !namespaces() {
        return;
    }
    let account = Account::new("kept-temporary");
    let config = account.at(".config");
    fs::create_dir(&config).unwrap();
    let make = r#"cd "$1" && mkdir crowbaros murmuration && touch mimeapps.list && shift && exec "$@""#;
    for thing in ["spelling", "default-apps", "idle-art"] {
        let mounts = words(&["--tmpfs", &config]);
        let get = [thing, "get", "--json"];
        let tool = action_tool_name(thing, "get");
        assert_refused(&account.sandboxed(&mounts, &get), &tool, thing);
        let mut made = account.sandbox(&mounts);
        made.args(["sh", "-c", make, "sh", &config, env!("CARGO_BIN_EXE_crowbar")]);
        assert!(answer(&made.args(get).output().unwrap()).is_object(), "{thing}");
    }
}

#[test]
fn everything_read_only_but_a_project_hides_nothing() {
    if !namespaces() {
        return;
    }
    for mode in [0o755, 0o311] {
        let account = Account::new("read-only");
        let homes = account.home.root.join("home");
        let project = account.at("project");
        fs::create_dir(&project).unwrap();
        fs::write(account.at(".profile"), "").unwrap();
        fs::set_permissions(&homes, fs::Permissions::from_mode(mode)).unwrap();
        let all = read_only(homes.to_str().unwrap());
        let mut but_a_project = all.clone();
        but_a_project.extend(words(&["--bind", &project, &project]));
        let run = |args: &[&str]| [&all, &but_a_project].map(|mounts| answer(&account.sandboxed(mounts, args)));
        let get = ["spelling", "get", "--json"];
        let assert_defaults = || {
            for themes in run(&["theme", "list", "--json"]) {
                assert!(own(&themes).is_empty(), "{mode:o}");
            }
            for spelling in run(&get) {
                assert_eq!(spelling["enabled"], true, "{mode:o}");
            }
        };
        assert_defaults();
        fs::create_dir(account.at(".config")).unwrap();
        assert_defaults();
        symlink("/nowhere", account.at(".config/npm")).unwrap();
        assert_defaults();
        fs::create_dir(account.at(".config/crowbaros")).unwrap();
        assert_defaults();

        fs::create_dir(account.at("dotfiles")).unwrap();
        fs::write(account.at("dotfiles/spelling.json"), SPELLING_OFF).unwrap();
        symlink(
            "../../dotfiles/spelling.json",
            account.at(".config/crowbaros/spelling.json"),
        )
        .unwrap();
        for spelling in run(&get) {
            assert_eq!(spelling["enabled"], false, "{mode:o}");
        }
        fs::set_permissions(&homes, fs::Permissions::from_mode(0o755)).unwrap();
    }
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
    for id in [
        ActionId::ThemeShow,
        ActionId::WindowsPlacementGet,
        ActionId::WindowsPlacementSet,
        ActionId::WindowsPlacementCapture,
        ActionId::WindowsPlacementReset,
    ] {
        assert!(actions.iter().any(|(kept, _)| *kept == id), "{id:?}");
    }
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
fn a_new_account_has_no_themes_of_its_own_and_the_defaults() {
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
    assert!(own(&run(&["theme", "list", "--json"])).is_empty(), "{about}");
    assert_eq!(run(&["spelling", "get", "--json"])["enabled"], true, "{about}");
    assert_eq!(run(&["zone-suggestions", "get", "--json"])["enabled"], true, "{about}");
    assert!(run(&["default-apps", "get", "--json"]).is_object(), "{about}");
    assert!(run(&["idle-art", "get", "--json"]).is_object(), "{about}");
    assert!(run(&["vendor-apps", "list", "--json"]).is_object(), "{about}");
}
