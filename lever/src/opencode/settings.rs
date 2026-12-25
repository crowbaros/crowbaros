use super::environment::env_var;
use super::jsonc::parse_jsonc;
use super::permissions::{ALLOW, settings_paths};
use crate::harness::{HarnessConfig, SettingsAbove, SettingsFiles};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const OWN_FOLDER: &str = ".opencode";
const AGENTS: [&str; 4] = ["agent", "agents", "mode", "modes"];

pub(super) const FILES: SettingsFiles = SettingsFiles {
    names: &[
        "opencode.json",
        "opencode.jsonc",
        ".opencode/opencode.json",
        ".opencode/opencode.jsonc",
        ".opencode/agent",
        ".opencode/agents",
        ".opencode/mode",
        ".opencode/modes",
    ],
    loads: &[OWN_FOLDER],
    above: SettingsAbove::RepositoryOrRoot,
    limits: Some(limits),
};

pub(super) fn of_person(config: &HarnessConfig) -> Vec<PathBuf> {
    let mut files = settings_paths(&config.env);
    let mut folders: Vec<_> = files
        .first()
        .and_then(|file| file.parent())
        .map(Path::to_owned)
        .into_iter()
        .collect();
    if let Some(home) = env_var(&config.env, "HOME") {
        let own = Path::new(&home).join(OWN_FOLDER);
        files.extend(["opencode.json", "opencode.jsonc"].map(|name| own.join(name)));
        folders.push(own);
    }
    files.extend(folders.iter().flat_map(|folder| AGENTS.map(|name| folder.join(name))));
    files
}

fn limits(path: &Path, text: &str) -> Option<Vec<String>> {
    let kind = path.extension().and_then(OsStr::to_str);
    if kind == Some("md") {
        return Some(agent_rules(text));
    }
    let mut rules = Vec::new();
    match parse_jsonc(text) {
        Some(settings) => limiting(&settings, &mut rules),
        None if matches!(kind, Some("json" | "jsonc")) && !text.trim().is_empty() => return None,
        None => {}
    }
    Some(rules)
}

fn limiting(settings: &Value, rules: &mut Vec<String>) {
    match settings {
        Value::Object(fields) => {
            let field = |name: &str| fields.get(name).and_then(Value::as_str);
            if let Some(resource) = field("resource")
                && field("effect") != Some(ALLOW)
            {
                rules.push(resource.to_owned());
            }
            for (name, value) in fields {
                if value.as_str().is_some_and(|effect| effect != ALLOW) {
                    rules.push(name.clone());
                }
                limiting(value, rules);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| limiting(item, rules)),
        _ => {}
    }
}

fn agent_rules(text: &str) -> Vec<String> {
    let header = text.strip_prefix("---").and_then(|rest| rest.split("\n---").next());
    let allows = |line: &&str| line.trim_end().trim_end_matches(['"', '\'']).ends_with(ALLOW);
    let lines = header.unwrap_or_default().lines();
    lines.filter(|line| !allows(line)).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::OPENCODE_CONFIG_DIR_ENV;

    #[test]
    fn the_persons_settings_are_where_opencode_reads_them() {
        let mut config = crate::settings::to_harness_config(&super::super::builtin_instance());
        config.env.extend(
            [("HOME", "/home/book"), ("OPENCODE_CONFIG", "/work/own.conf")]
                .map(|(name, value)| (name.into(), value.into())),
        );
        for (name, value, folder) in [
            ("XDG_CONFIG_HOME", "/home/book/xdg", "/home/book/xdg/opencode"),
            (OPENCODE_CONFIG_DIR_ENV, "/home/book/work", "/home/book/work"),
        ] {
            config.env.push((name.into(), value.into()));
            let person = super::super::HARNESS_SPEC.person_settings(&config);
            assert_eq!(person.home, Path::new("/home/book"));
            let mut expected = vec![PathBuf::from("/work/own.conf")];
            for folder in [folder, "/home/book/.opencode"] {
                for name in ["opencode.json", "opencode.jsonc", "agent", "agents", "mode", "modes"] {
                    expected.push(Path::new(folder).join(name));
                }
            }
            let mut files = person.files;
            files.sort();
            expected.sort();
            assert_eq!(files, expected);
        }
    }
}
