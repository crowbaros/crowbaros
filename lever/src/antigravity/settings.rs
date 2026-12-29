use super::session_folder;
use crate::harness::{HarnessConfig, PersonSettings, SettingsAbove, SettingsFiles, texts_in};
use crate::shared_mcp::import::{Definition, Source};
use crowbar_fs::percent_decode_lenient;
use serde_json::Value;
use std::path::Path;

pub(super) const VARIABLES: [&str; 1] = ["HOME"];
const MANAGED: &str = "/etc/antigravity/admin_settings.json";
const PROJECTS: &str = "projects";

pub(crate) fn import_mcp(config: &HarnessConfig, source: &mut Source<'_>) {
    let file = session_folder(config, &config.home_dir()).join("config/mcp_config.json");
    let mut source = source.scope("mcp_config.json");
    let Some(document) = source.file(&file, |text| serde_json::from_str(text).ok()) else {
        return;
    };
    source.servers(&document, "mcpServers", |entry| {
        let definition = if let Some(command) = entry.get("command") {
            Definition::only(entry, &["command", "args", "env", "disabled"])?;
            Definition::command(command, entry.get("args"), entry.get("env"))?
        } else if let Some(url) = entry.get("serverUrl") {
            Definition::only(entry, &["serverUrl", "headers", "disabled"])?;
            Definition::http(url, entry.get("headers"))?
        } else {
            return Err("This Antigravity entry needs a command or a Streamable HTTP server URL.");
        };
        definition.switch(entry, "disabled", true)
    });
}

pub(super) const FILES: SettingsFiles = SettingsFiles {
    names: &[
        ".agents/hooks.json",
        ".agents/plugins",
        ".agents/plugins.json",
        ".agent/hooks.json",
        ".agent/plugins",
        ".agent/plugins.json",
        "_agents/hooks.json",
        "_agents/plugins",
        "_agents/plugins.json",
        "_agent/hooks.json",
        "_agent/plugins",
        "_agent/plugins.json",
        ".gemini/config.json",
    ],
    loads: &[".agents", ".agent", "_agents", "_agent"],
    code: &[],
    above: SettingsAbove::Repository,
    adds: &[
        (".agents", SettingsAbove::Repository),
        (".agent", SettingsAbove::Repository),
        ("_agents", SettingsAbove::Repository),
        ("_agent", SettingsAbove::Repository),
    ],
    limits: Some(limits),
    uses,
};

pub(super) fn of_person(config: &HarnessConfig) -> PersonSettings {
    let home = config.home_dir();
    let own = session_folder(config, &home);
    let shared = own.join("config");
    PersonSettings {
        files: vec![
            own.join("antigravity-cli/settings.json"),
            shared.join("config.json"),
            shared.join(PROJECTS),
            MANAGED.into(),
        ],
        folders: Vec::new(),
        home,
        variables: Vec::new(),
    }
}

fn uses(path: &Path, text: &str) -> Vec<String> {
    let names_files = ["hooks.json", "plugins.json", ".gemini/config.json"];
    if !names_files.iter().any(|name| path.ends_with(name)) {
        return Vec::new();
    }
    serde_json::from_str(text).map_or_else(|_| vec![text.into()], |settings| texts_in(&settings))
}

fn limits(path: &Path, text: &str) -> Option<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rules = Vec::new();
    let is_other = path.extension().is_none_or(|kind| kind != "json");
    if path.is_relative() || is_other || text.trim().is_empty() {
        return Some(rules);
    }
    let settings: Value = serde_json::from_str(text).ok()?;
    limiting(&settings, &mut rules);
    let is_project = path.parent().is_some_and(|folder| folder.ends_with(PROJECTS));
    if is_project && !rules.is_empty() {
        let folders = texts_in(&settings)
            .into_iter()
            .filter(|text| text.starts_with("file://"));
        rules.extend(folders.map(|folder| String::from_utf8_lossy(&percent_decode_lenient(&folder)).into_owned()));
    }
    Some(rules)
}

fn limiting(settings: &Value, rules: &mut Vec<String>) {
    match settings {
        Value::Object(fields) => {
            for (name, value) in fields {
                if matches!(name.as_str(), "deny" | "ask") {
                    rules.extend(texts_in(value));
                } else {
                    limiting(value, rules);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| limiting(item, rules)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_persons_settings_are_where_this_instance_reads_them() {
        let mut config = crate::settings::to_harness_config(&super::super::builtin_instance());
        config.env.push(("HOME".into(), "/home/book".into()));
        for (folder, args) in [
            ("/home/book/.gemini", vec![]),
            ("/work/agy", vec!["--gemini-dir".to_owned(), "/work/agy".to_owned()]),
        ] {
            let mut config = config.clone();
            config.args.extend(args);
            let person = super::super::HARNESS_SPEC.person_settings(&config);
            assert_eq!(person.home, Path::new("/home/book"));
            let own = ["antigravity-cli/settings.json", "config/config.json", "config/projects"];
            assert_eq!(person.files[..3], own.map(|name| Path::new(folder).join(name)));
            assert_eq!(person.files[3..], [Path::new(MANAGED)]);
        }
    }

    #[test]
    fn a_projects_folder_is_a_rule_only_when_its_own_file_denies_something() {
        let read = |place: &str, list: &str| {
            let text = format!(
                r#"{{"projectResources":{{"resources":[{{"folderUri":"file:///work/my%20book"}}]}},
                    "permissionGrants":{{"permissionGrants":{{"{list}":["command(rm)"]}}}}}}"#
            );
            limits(Path::new(place), &text).unwrap()
        };
        let project = "/home/book/.gemini/config/projects/p-1.json";
        for list in ["deny", "ask"] {
            assert_eq!(read(project, list), ["command(rm)", "file:///work/my book"]);
            assert_eq!(read("/home/book/.gemini/config/config.json", list), ["command(rm)"]);
        }
        assert!(read(project, "allow").is_empty());
        assert_eq!(limits(Path::new(project), "{"), None);
    }
}
