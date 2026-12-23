use crate::mcp::MCP_SERVER_NAME;
use crowbar_fs::ReadError;
use serde_json::Value;
use std::path::Path;

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

pub(super) fn restricts(folder: &Path, tool: &str) -> bool {
    let bytes =
        match crowbar_fs::read_regular_bounded(&folder.join("antigravity-cli/settings.json"), MAX_SETTINGS_BYTES) {
            Ok(bytes) => bytes,
            Err(ReadError::NotFound(_)) => return false,
            Err(_) => return true,
        };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(settings) = serde_json::from_slice::<Value>(bytes) else {
        return true;
    };
    ["deny", "ask"]
        .into_iter()
        .filter_map(|list| settings["permissions"][list].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .any(|rule| names(rule, tool))
}

fn names(rule: &str, tool: &str) -> bool {
    let Some(target) = rule.trim().strip_prefix("mcp(").and_then(|rule| rule.strip_suffix(')')) else {
        return false;
    };
    let (server, named) = target.split_once('/').unwrap_or((target, "*"));
    let exact = !named.is_empty() && named.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    matches!(server.trim(), MCP_SERVER_NAME | "*") && (!exact || named == tool)
}

#[cfg(test)]
mod tests {
    use super::restricts;
    use serde_json::json;

    #[test]
    fn a_rule_for_crowbar_restricts_the_tools_it_names() {
        let folder = std::env::temp_dir().join(format!("crowbar-rules-{}", crate::sys::random_hex(8)));
        let settings = folder.join("antigravity-cli/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        assert!(!restricts(&folder, "theme_edit"));
        for (rule, edit, waits) in [
            ("mcp(crowbar/theme_edit)", true, false),
            (" mcp(crowbar/theme_edit) ", true, false),
            ("mcp(crowbar/*)", true, true),
            ("mcp(crowbar/theme_*)", true, true),
            ("mcp(crowbar/)", true, true),
            ("mcp(crowbar)", true, true),
            ("mcp(*)", true, true),
            ("mcp(*/theme_edit)", true, false),
            ("mcp(*/*)", true, true),
            ("mcp( * )", true, true),
            ("mcp(crowbar_notes/theme_edit)", false, false),
            ("mcp(pictures/theme_edit)", false, false),
            ("command(crowbar/theme_edit)", false, false),
        ] {
            for (list, restricted) in [("deny", true), ("ask", true), ("allow", false)] {
                let mut text = b"\xef\xbb\xbf".to_vec();
                text.extend(serde_json::to_vec(&json!({"permissions":{list:[7, rule]}})).unwrap());
                for bytes in [&text[..], &text[3..]] {
                    std::fs::write(&settings, bytes).unwrap();
                    assert_eq!(restricts(&folder, "theme_edit"), edit && restricted, "{list} {rule}");
                    assert_eq!(restricts(&folder, "list_waits"), waits && restricted, "{list} {rule}");
                }
            }
        }
        std::fs::write(&settings, "{").unwrap();
        assert!(restricts(&folder, "theme_edit"));
        std::fs::remove_file(&settings).unwrap();
        std::fs::create_dir(&settings).unwrap();
        assert!(restricts(&folder, "list_waits"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
