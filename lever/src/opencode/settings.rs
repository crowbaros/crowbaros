use super::environment::env_var;
use super::jsonc::parse_jsonc;
use super::permissions::{ALLOW, config_folder, settings_paths};
use crate::harness::{HarnessConfig, PersonSettings, SettingsAbove, SettingsFiles, texts_in};
use crate::shared_mcp::import::{Definition, Source};
use crowbar_protocol::lever::OPENCODE_CONFIG_DIR_ENV;
use serde_json::Value;
use std::path::Path;

const CONTENT: &str = "OPENCODE_CONFIG_CONTENT";

pub(crate) fn import_mcp(config: &HarnessConfig, source: &mut Source<'_>) {
    for (index, file) in settings_paths(&config.env).into_iter().enumerate() {
        let label = match index {
            0 if file.ends_with("opencode.json") => "opencode.json",
            1 if file.ends_with("opencode.jsonc") => "opencode.jsonc",
            _ => "OPENCODE_CONFIG",
        };
        let mut source = source.scope(label);
        if let Some(document) = source.file(&file, parse_jsonc) {
            source.servers(&document, "mcp", server);
        }
    }
    if let Some(text) = env_var(&config.env, CONTENT) {
        let mut inline = source.scope(CONTENT);
        if let Some(document) = inline.inline(&text, parse_jsonc) {
            inline.servers(&document, "mcp", server);
        }
    }
}

fn server(entry: &Value) -> Result<Definition, &'static str> {
    let definition = match entry.get("type").and_then(Value::as_str) {
        Some("local") => {
            Definition::only(entry, &["type", "command", "environment", "enabled"])?;
            Definition::argv(&entry["command"], entry.get("environment"))?
        }
        Some("remote") => {
            Definition::only(entry, &["type", "url", "headers", "enabled", "oauth"])?;
            if entry.get("oauth").is_some_and(|value| value != false) {
                return Err("This server needs OpenCode’s sign-in. Keep it in OpenCode.");
            }
            Definition::http(&entry["url"], entry.get("headers"))?
        }
        _ => return Err("Only local commands and remote HTTP entries can be copied from OpenCode."),
    };
    definition.switch(entry, "enabled", false)
}

pub(super) const VARIABLES: [&str; 5] = [
    "HOME",
    "XDG_CONFIG_HOME",
    OPENCODE_CONFIG_DIR_ENV,
    "OPENCODE_CONFIG",
    CONTENT,
];
const MANAGED: &str = "/etc/opencode";
const SETTINGS: [&str; 2] = ["opencode.json", "opencode.jsonc"];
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
    loads: &[".opencode"],
    code: &[
        ".opencode/plugin",
        ".opencode/plugins",
        ".opencode/tool",
        ".opencode/tools",
    ],
    above: SettingsAbove::Root,
    adds: &[
        (".opencode/command", SettingsAbove::Root),
        (".opencode/commands", SettingsAbove::Root),
        (".opencode/skill", SettingsAbove::Root),
        (".opencode/skills", SettingsAbove::Root),
    ],
    limits: Some(limits),
    uses,
};

pub(super) fn of_person(config: &HarnessConfig) -> PersonSettings {
    let managed = Path::new(MANAGED);
    let mut files = settings_paths(&config.env);
    files.extend(SETTINGS.map(|name| managed.join(name)));
    let folders: Vec<_> = config_folder(&config.env)
        .into_iter()
        .chain([managed.to_owned()])
        .collect();
    files.extend(folders.iter().flat_map(|folder| AGENTS.map(|name| folder.join(name))));
    PersonSettings {
        home: config.home_dir(),
        folders,
        files,
        variables: env_var(&config.env, CONTENT)
            .into_iter()
            .map(|settings| (CONTENT, settings))
            .collect(),
    }
}

fn uses(_: &Path, text: &str) -> Vec<String> {
    let settings = parse_jsonc(text).unwrap_or_default();
    let mut used: Vec<_> = ["plugin", "plugins"]
        .iter()
        .flat_map(|name| texts_in(&settings[*name]))
        .collect();
    used.extend(
        text.split("{file:")
            .skip(1)
            .filter_map(|rest| Some(rest.split_once('}')?.0.to_owned())),
    );
    used
}

fn limits(path: &Path, text: &str) -> Option<Vec<String>> {
    let mut rules = Vec::new();
    match parse_jsonc(text) {
        Some(settings) => limiting(&settings, &mut rules),
        None if path.extension().is_some_and(|kind| kind == "md") => rules = agent_rules(text),
        None if text.trim().is_empty() => {}
        None => return None,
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
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let header = text.strip_prefix("---").and_then(|rest| rest.split("\n---").next());
    let lines = header.unwrap_or_default().lines();
    lines.filter(|line| !only_allows(line)).map(str::to_owned).collect()
}

fn only_allows(line: &str) -> bool {
    let Some((key, effect)) = line.trim().rsplit_once(':') else {
        return false;
    };
    let quoted = |text: &str, quote: char| {
        let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
        (!inner.contains(quote)).then(|| inner.to_owned())
    };
    let unquoted = |text: &str| quoted(text, '"').or_else(|| quoted(text, '\''));
    let is_plain = !key.contains(['"', '\'', '{', '}', '[', ']', ',', '#']) && !key.contains(": ");
    let effect = effect.trim();
    let allows = effect == ALLOW || unquoted(effect).as_deref() == Some(ALLOW);
    allows && (is_plain || unquoted(key.trim_end()).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
            let given = format!("{{\"permission\":\"{name}\"}}");
            config.env.push((CONTENT.into(), given.clone()));
            let person = super::super::HARNESS_SPEC.person_settings(&config);
            assert_eq!(person.variables, [(CONTENT, given)]);
            assert_eq!(person.home, Path::new("/home/book"));
            assert_eq!(person.folders, [folder, "/etc/opencode"].map(Path::new));
            let mut expected = vec![PathBuf::from("/work/own.conf")];
            for folder in [folder, "/etc/opencode"] {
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

    #[test]
    fn a_line_of_an_agent_that_does_more_than_allow_one_thing_counts() {
        let counted = |line: &str| {
            let rules = agent_rules(&format!("---\n{line}\n---\nHelp."));
            rules.iter().any(|rule| !rule.is_empty())
        };
        for line in [
            "  \"/x/*\": allow",
            "'/x/*' : 'allow'",
            "/x/*: \"allow\" ",
            "edit: allow\r",
        ] {
            assert!(!counted(line), "{line:?}");
        }
        for line in [
            "\"/x/*\": deny",
            "\"/x/*\": deny # never allow",
            "\"/x/*\": deny # not: allow",
            "read: {\"/x/*\": deny, \"*\": allow",
            "\"/x/*\": deny, \"*\": allow",
            "/x/*: deny, y: allow",
            "\"/x/*\":",
            "- /x/*",
            "allow",
            "read: disallow",
        ] {
            assert!(counted(line), "{line:?}");
        }
    }
}
