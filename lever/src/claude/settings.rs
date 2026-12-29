use super::{configured_dir, given_dir};
use crate::harness::{HarnessConfig, PersonSettings, SettingsAbove, SettingsFiles, texts_in};
use crate::project::checkouts::{places_of, shared_places_of};
use crate::shared_mcp::import::{Definition, Source};
use crowbar_protocol::lever::CLAUDE_CONFIG_DIR_ENV;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(super) const VARIABLES: [&str; 2] = ["HOME", CLAUDE_CONFIG_DIR_ENV];
const MANAGED: &str = "/etc/claude-code";
const SETTINGS: &str = "--settings";
const OFF: [&str; 2] = ["disabledMcpServers", "disabledMcpjsonServers"];
const LIMITS: [&str; 4] = [
    "/permissions/deny",
    "/permissions/ask",
    "/sandbox/filesystem/denyRead",
    "/sandbox/filesystem/denyWrite",
];

pub(super) const FILES: SettingsFiles = SettingsFiles {
    names: &[".claude/settings.json", ".claude/settings.local.json"],
    loads: &[".claude", ".mcp.json"],
    code: &[],
    above: SettingsAbove::Never,
    adds: &[
        (".mcp.json", SettingsAbove::Root),
        (".claude/agents", SettingsAbove::RepositoryOrRoot),
        (".claude/commands", SettingsAbove::RepositoryOrRoot),
        (".claude/skills", SettingsAbove::RepositoryOrRoot),
    ],
    limits: Some(limits),
    uses: hooks,
};

fn state_files(config: &HarnessConfig) -> [PathBuf; 2] {
    let state = given_dir(config)
        .unwrap_or_else(|| config.home_dir())
        .join(".claude.json");
    [state, configured_dir(config).join(".config.json")]
}

pub(crate) fn import_mcp(config: &HarnessConfig, source: &mut Source<'_>) {
    for (file, label) in state_files(config).into_iter().zip([".claude.json", ".config.json"]) {
        let mut source = source.scope(label);
        let Some(document) = source.file(&file, |text| serde_json::from_str(text).ok()) else {
            continue;
        };
        source.servers(&document, "mcpServers", |entry| {
            let transport = match entry.get("type") {
                Some(Value::String(kind)) => Some(kind.as_str()),
                Some(_) => return Err("Check the Claude Code server type."),
                None => None,
            };
            let definition = match transport {
                Some("stdio") | None if entry.get("command").is_some() => {
                    Definition::only(entry, &["type", "command", "args", "env", "disabled"])?;
                    Definition::command(&entry["command"], entry.get("args"), entry.get("env"))?
                }
                Some("http") | None if entry.get("url").is_some() => {
                    Definition::only(entry, &["type", "url", "headers", "disabled"])?;
                    Definition::http(&entry["url"], entry.get("headers"))?
                }
                _ => {
                    return Err(
                        "Use a stdio command or Streamable HTTP. Other Claude Code transports cannot be shared.",
                    );
                }
            };
            definition.switch(entry, "disabled", true)
        });
        if let Some(projects) = document.get("projects").and_then(Value::as_object) {
            for project in projects.values() {
                source.servers(project, "mcpServers", |_| {
                    Err("This server is specific to a project. Set it up manually to share it outside that project.")
                });
            }
        }
    }
}

pub(super) fn servers_off(config: &HarnessConfig, folders: &[&Path]) -> Result<BTreeSet<String>, String> {
    let places: Vec<_> = folders
        .iter()
        .flat_map(|folder| places_of(folder).chain(shared_places_of(folder)))
        .collect();
    let mut off = BTreeSet::new();
    if places.is_empty() {
        return Ok(off);
    }
    for file in state_files(config) {
        let text = match std::fs::read_to_string(&file) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            text => text.ok(),
        };
        let state = text.and_then(|text| match text.trim() {
            "" => Some(Value::Null),
            text => serde_json::from_str(text).ok(),
        });
        let state = state.ok_or_else(|| {
            format!(
                "Lever can’t read {}, so it can’t tell which servers are turned off for this project. Check the file and try again.",
                file.display()
            )
        })?;
        for place in places.iter().filter_map(|place| place.to_str()) {
            for list in OFF {
                off.extend(texts_in(&state["projects"][place][list]));
            }
        }
    }
    Ok(off)
}

fn denied(settings: &Value) -> Option<Vec<Value>> {
    match settings.as_object()?.get("deniedMcpServers") {
        None => Some(Vec::new()),
        Some(denied) => denied.as_array().cloned(),
    }
}

pub(super) fn turn_off(args: &mut Vec<String>, servers: &BTreeSet<String>) -> Result<(), String> {
    if servers.is_empty() {
        return Ok(());
    }
    let given = args.iter().enumerate().rev().find_map(|(at, arg)| {
        let follows = at > 0 && args[at - 1] == SETTINGS;
        arg.strip_prefix("--settings=").or_else(|| follows.then_some(arg))
    });
    let settings = given.map_or_else(|| Ok(json!({})), serde_json::from_str).ok();
    let (mut settings, mut denied) = settings
        .and_then(|settings| denied(&settings).map(|denied| (settings, denied)))
        .ok_or("Lever can’t add to the settings in this harness’s arguments, so it can’t keep the servers off that are off for the project. Give --settings as JSON, not as a file, or work in the folder.")?;
    denied.extend(servers.iter().map(|name| json!({"serverName":name})));
    settings["deniedMcpServers"] = denied.into();
    args.extend([SETTINGS.to_owned(), settings.to_string()]);
    Ok(())
}

pub(super) fn of_person(config: &HarnessConfig) -> PersonSettings {
    let (own, managed) = (configured_dir(config), Path::new(MANAGED));
    let [state, earlier_state] = state_files(config);
    let files = vec![
        state,
        earlier_state,
        own.join("settings.json"),
        own.join("remote-settings.json"),
        managed.join("managed-settings.json"),
        managed.join("managed-settings.d"),
    ];
    PersonSettings {
        home: config.home_dir(),
        folders: vec![own],
        files,
        variables: Vec::new(),
    }
}

fn hooks(_: &Path, text: &str) -> Vec<String> {
    let settings: Value = serde_json::from_str(text).unwrap_or_default();
    texts_in(&settings["hooks"])
}

fn limits(path: &Path, text: &str) -> Option<Vec<String>> {
    if path.extension().is_none_or(|kind| kind != "json") || text.trim().is_empty() {
        return Some(Vec::new());
    }
    let settings: Value = serde_json::from_str(text).ok()?;
    let rules = LIMITS.iter().filter_map(|at| settings.pointer(at)?.as_array());
    let rules = rules.flatten().filter_map(Value::as_str);
    Some(rules.map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(args: &[String]) -> Value {
        let at = args.iter().rposition(|arg| arg == SETTINGS).unwrap();
        serde_json::from_str(&args[at + 1]).unwrap()
    }

    #[test]
    fn servers_turned_off_are_denied_beside_the_settings_the_instance_is_started_with() {
        let names = ["danger", "claude.ai Sla\"ck", "é"].map(str::to_owned);
        let off = BTreeSet::from(names.clone());
        let ours: Vec<_> = off.iter().map(|name| json!({"serverName":name})).collect();
        let mut args = vec!["--verbose".to_owned()];
        turn_off(&mut args, &BTreeSet::new()).unwrap();
        assert_eq!(args, ["--verbose"]);
        turn_off(&mut args, &off).unwrap();
        assert_eq!(listed(&args), json!({"deniedMcpServers":ours}));
        let given = json!({"permissions":{"deny":["Bash"]},"deniedMcpServers":[{"serverName":"other"}]}).to_string();
        for given in [
            vec![SETTINGS.to_owned(), given.clone()],
            vec![format!("--settings={given}")],
        ] {
            let mut args = [vec![SETTINGS.to_owned(), "{}".to_owned()], given].concat();
            turn_off(&mut args, &off).unwrap();
            let mut both = vec![json!({"serverName":"other"})];
            both.extend(ours.clone());
            let expected = json!({"permissions":{"deny":["Bash"]},"deniedMcpServers":both});
            assert_eq!(listed(&args), expected);
        }
        for unknown in ["own.json", "[]", "{", r#"{"deniedMcpServers":{}}"#] {
            let mut args = vec![SETTINGS.to_owned(), unknown.to_owned()];
            assert!(turn_off(&mut args, &off).is_err(), "{unknown}");
        }
    }

    #[test]
    fn a_server_is_off_when_it_is_off_for_the_project_or_a_folder_the_work_was_given_from() {
        let root = std::env::temp_dir().join(format!("lever-servers-{}", crate::sys::random_hex(8)));
        let [main, beside, plain, home] = ["main", "beside", "plain", "home"].map(|name| root.join(name));
        let (bare, tree) = (root.join("repo.git"), root.join("tree"));
        for folder in [
            &bare.join("worktrees/tree"),
            &tree,
            &main.join(".git/worktrees/beside"),
            &main.join("part"),
            &beside,
            &plain,
            &home.join(".claude"),
        ] {
            std::fs::create_dir_all(folder).unwrap();
        }
        for (tree, own) in [
            (&beside, main.join(".git/worktrees/beside")),
            (&tree, bare.join("worktrees/tree")),
        ] {
            std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        }
        let mut config = crate::settings::to_harness_config(&super::super::builtin_instance());
        config.env.push(("HOME".into(), home.to_str().unwrap().into()));
        let off = |folders: &[&PathBuf]| {
            let folders: Vec<_> = folders.iter().map(|folder| folder.as_path()).collect();
            servers_off(&config, &folders).map(|off| off.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(off(&[&main]), Ok(Vec::new()));
        let state = json!({"projects":{
            main.to_str().unwrap():{"disabledMcpServers":["one"],"disabledMcpjsonServers":["two"],"enabledMcpjsonServers":["three"]},
            bare.to_str().unwrap():{"disabledMcpServers":["five"]},
            plain.to_str().unwrap():{"disabledMcpServers":["four"]}}});
        for file in [".claude.json", ".claude/.config.json"] {
            let file = home.join(file);
            std::fs::write(&file, state.to_string()).unwrap();
            for folder in [&main, &main.join("part"), &beside] {
                assert_eq!(off(&[folder]), Ok(vec!["one".into(), "two".into()]), "{folder:?}");
            }
            assert_eq!(off(&[&tree]), Ok(vec!["five".into()]));
            assert_eq!(off(&[&plain.join("part")]), Ok(Vec::new()));
            assert_eq!(
                off(&[&beside, &plain]),
                Ok(vec!["four".into(), "one".into(), "two".into()])
            );
            std::fs::write(&file, "{").unwrap();
            assert!(off(&[&main]).unwrap_err().contains(file.to_str().unwrap()));
            assert_eq!(off(&[]), Ok(Vec::new()));
            std::fs::remove_file(&file).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_persons_settings_are_where_this_instance_reads_them() {
        let mut config = crate::settings::to_harness_config(&super::super::builtin_instance());
        for (name, value, folder) in [
            ("HOME", "/home/book", "/home/book/.claude"),
            (CLAUDE_CONFIG_DIR_ENV, "~/work", "/home/book/work"),
        ] {
            config.env.push((name.into(), value.into()));
            let person = super::super::HARNESS_SPEC.person_settings(&config);
            assert_eq!(person.home, Path::new("/home/book"));
            assert_eq!(person.folders, [Path::new(folder)]);
            let own = ["settings.json", "remote-settings.json"].map(|name| Path::new(folder).join(name));
            assert_eq!(person.files[2..4], own);
            assert_eq!(
                person.files[4..],
                ["managed-settings.json", "managed-settings.d"].map(|name| Path::new(MANAGED).join(name))
            );
        }
    }
}
