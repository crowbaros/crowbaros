use super::configured_dir;
use crate::harness::{HarnessConfig, SettingsAbove, SettingsFiles};
use serde_json::Value;
use std::path::{Path, PathBuf};

const MANAGED: &str = "/etc/claude-code";
const LIMITS: [&str; 4] = [
    "/permissions/deny",
    "/permissions/ask",
    "/sandbox/filesystem/denyRead",
    "/sandbox/filesystem/denyWrite",
];

pub(super) const FILES: SettingsFiles = SettingsFiles {
    names: &[".claude/settings.json", ".claude/settings.local.json"],
    loads: &[".claude", ".mcp.json"],
    above: SettingsAbove::Never,
    limits: Some(limits),
};

pub(super) fn of_person(config: &HarnessConfig) -> Vec<PathBuf> {
    let (own, managed) = (configured_dir(config), Path::new(MANAGED));
    vec![
        own.join("settings.json"),
        own.join("remote-settings.json"),
        managed.join("managed-settings.json"),
        managed.join("managed-settings.d"),
    ]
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
    use crowbar_protocol::lever::CLAUDE_CONFIG_DIR_ENV;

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
            let own = ["settings.json", "remote-settings.json"].map(|name| Path::new(folder).join(name));
            assert_eq!(person.files[..2], own);
            assert_eq!(
                person.files[2..],
                ["managed-settings.json", "managed-settings.d"].map(|name| Path::new(MANAGED).join(name))
            );
        }
    }
}
