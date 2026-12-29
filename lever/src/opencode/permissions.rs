//! OpenCode Ask-first agent rules, config merging, and MCP server registration.

use super::environment::{configured_var, env_var};
use super::jsonc::parse_jsonc;
use crate::mcp::{self, McpServerSpec};
use crowbar_protocol::lever::{OPENCODE_CONFIG_DIR_ENV, prefixed_tool_name};
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// OpenCode MCP request timeout (5 minutes) so inline Share ask cards and
/// paced Agent input ops never trip OpenCode's 5-second default timeout.
pub(super) const OPENCODE_MCP_TIMEOUT_MS: u64 = 300_000;
/// OpenCode's `_meta` key on MCP `tools/call` carrying the caller's native
/// session ID, which tells the sessions that share one MCP server apart.
pub(super) const OPENCODE_MCP_META_SESSION_KEY: &str = "ai.opencode/sessionID";

/// The OpenCode agent that is Lever's Ask first mode.
pub(crate) const ASK_FIRST_AGENT: &str = "crowbar-ask-first";
/// Subagents Lever adds to OpenCode so Ask first subagents ask before commands,
/// edits, or Lever tools instead of inheriting OpenCode's unrestricted built-in
/// `general` and `explore` subagents.
pub(super) const ASK_FIRST_GENERAL_SUBAGENT: &str = "crowbar-ask-first-general";
pub(super) const ASK_FIRST_EXPLORE_SUBAGENT: &str = "crowbar-ask-first-explore";

/// What a rule does.
const ASK: &str = "ask";
pub(super) const ALLOW: &str = "allow";
const DENY: &str = "deny";

/// The settings documents OpenCode reads for every directory, in its order,
/// with the environment the harness is given (`env`, where a key is set
/// there) over Lever's own.
pub(crate) fn person_settings(env: &[(String, String)]) -> Vec<Value> {
    settings_files(env)
        .map(|(path, doc)| ask_first_settings(doc, env, path.parent()))
        .collect()
}

pub(super) fn config_folder(env: &[(String, String)]) -> Option<PathBuf> {
    let var = |key: &str| env_var(env, key);
    var(OPENCODE_CONFIG_DIR_ENV)
        .map(PathBuf::from)
        .or_else(|| var("XDG_CONFIG_HOME").map(|x| PathBuf::from(x).join("opencode")))
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".config/opencode")))
}

pub(super) fn settings_paths(env: &[(String, String)]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(dir) = config_folder(env) {
        files.push(dir.join("opencode.json"));
        files.push(dir.join("opencode.jsonc"));
    }
    files.extend(env_var(env, "OPENCODE_CONFIG").map(PathBuf::from));
    files
}

pub(super) fn settings_files(env: &[(String, String)]) -> impl Iterator<Item = (PathBuf, Value)> {
    settings_paths(env).into_iter().filter_map(|path| {
        let text = std::fs::read_to_string(&path).ok()?;
        Some((path, parse_jsonc(&text)?))
    })
}

/// Ask first's rules for one of OpenCode's permissions: ask before all,
/// then the person's own rules for it, in their order. `action` is its name
/// as OpenCode has it now (`shell`, `edit`), and a rule whose action is a
/// pattern that matches it (`*`, `sh*`) is one for it too. Settings give
/// rules as `permission` (a rule for everything, or a rule or rules by
/// pattern for each action by its name, older names renamed as OpenCode
/// renames them) or as `permissions` (a list of action, resource, and
/// effect). A rule of the person's that allows
/// everything is the one Ask first takes the place of, and asks.
fn rules_for(documents: &[Value], agent_name: &str, action: &str) -> Value {
    rules_for_with_default(documents, agent_name, action, ASK)
}

/// Rules for a read-only or Fulcrum-guarded Lever tool that Ask first allows
/// by default while still honoring any explicit rule in the person's OpenCode
/// configuration.
fn rules_for_default_allow(documents: &[Value], agent_name: &str, action: &str) -> Value {
    rules_for_with_default(documents, agent_name, action, ALLOW)
}

fn rules_for_with_default(documents: &[Value], agent_name: &str, action: &str, default_effect: &str) -> Value {
    let named = |name: &str| matches_wildcard(action, name);
    let mut rules: Vec<(String, String)> = Vec::new();
    let mut collect_rules = |obj: &Value| {
        match obj.get("permission") {
            Some(Value::String(all)) => rules.push(("*".to_string(), all.clone())),
            Some(Value::Object(by_name)) => {
                for (_, rule) in by_name.iter().filter(|(name, _)| named(legacy_action(name))) {
                    match rule {
                        Value::String(effect) => rules.push(("*".to_string(), effect.clone())),
                        Value::Object(patterns) => rules.extend(
                            patterns
                                .iter()
                                .filter_map(|(pattern, effect)| Some((pattern.clone(), effect.as_str()?.to_string()))),
                        ),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        for rule in obj.get("permissions").and_then(Value::as_array).into_iter().flatten() {
            let field = |key: &str| rule.get(key).and_then(Value::as_str);
            if let (Some(action), Some(effect)) = (field("action"), field("effect"))
                && named(action)
            {
                rules.push((field("resource").unwrap_or("*").to_string(), effect.to_string()));
            }
        }
    };
    for document in documents {
        collect_rules(document);
    }
    // Apply per-agent overrides after top-level rules without leaking primary-agent rules into subagents.
    for document in documents {
        if let Some(agent_cfg) = document.get("agent").and_then(|a| a.get(agent_name)) {
            collect_rules(agent_cfg);
        }
    }
    // Keep only the final occurrence of each pattern so last-match-wins holds after JSON key ordering.
    let mut last: Vec<(String, String)> = Vec::new();
    for (pattern, effect) in rules {
        last.retain(|(p, _)| *p != pattern);
        last.push((pattern, effect));
    }
    let mut out = Map::new();
    if !last.iter().any(|(pattern, _)| pattern == "*") {
        out.insert("*".to_string(), Value::from(default_effect));
    }
    for (pattern, effect) in last {
        let effect = if default_effect == ASK && pattern == "*" && effect == ALLOW {
            ASK.to_string()
        } else {
            effect
        };
        out.insert(pattern, Value::from(effect));
    }
    Value::Object(out)
}

/// The action a key of `permission` names, as OpenCode 2.4.1 renames its
/// older names before it matches: only these names, and only whole.
fn legacy_action(key: &str) -> &str {
    match key {
        "bash" => "shell",
        "write" | "patch" | "apply_patch" => "edit",
        other => other,
    }
}

/// Whether `input` matches `pattern`, in which `*` stands for any run of
/// characters and `?` for any one character, and nothing else is special.
pub(super) fn matches_wildcard(input: &str, pattern: &str) -> bool {
    let (text, pat): (Vec<char>, Vec<char>) = (input.chars().collect(), pattern.chars().collect());
    let (mut t, mut p, mut star, mut from) = (0, 0, None, 0);
    while t < text.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == text[t]) {
            t += 1;
            p += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some(p);
            from = t;
            p += 1;
        } else if let Some(at) = star {
            p = at + 1;
            from += 1;
            t = from;
        } else {
            return false;
        }
    }
    pat[p..].iter().all(|c| *c == '*')
}

/// The Ask first agent's `permission`: it asks before a command, an edit, or
/// non-root mutating Lever MCP tools (`crowbar_*`, `crowbar_make_project`, and
/// generated OS actions with `mutates && !needs_root`), and allows read-only
/// tools, Fulcrum-guarded share/input tools, and `needs_root` OS actions
/// (which Fulcrum guards via the root helper) by default, except
/// where the person's own rules say otherwise. Concrete tool keys are emitted
/// after `crowbar_*` so explicit rules and per-tool defaults take precedence
/// over `crowbar_*`.
#[cfg(test)]
pub(crate) fn ask_first_permission(documents: &[Value]) -> Value {
    ask_first_permission_for_with_actions(documents, ASK_FIRST_AGENT, &[])
}

fn ask_first_permission_for_with_actions(
    documents: &[Value],
    agent_name: &str,
    actions: &[crate::actions::ActionPermission],
) -> Value {
    let mut permission = Map::new();
    permission.insert("bash".to_string(), rules_for(documents, agent_name, "shell"));
    permission.insert("edit".to_string(), rules_for(documents, agent_name, "edit"));
    let every_tool = prefixed_tool_name("*");
    permission.insert(every_tool.clone(), rules_for(documents, agent_name, &every_tool));
    for tool in [
        crate::mcp::TOOL_MAKE_PROJECT,
        crate::mcp::TOOL_LAUNCH_THREAD,
        crate::mcp::TOOL_UPDATE_PROJECT,
        crate::mcp::TOOL_RUN_PROJECT_SCRIPT,
        crate::mcp::TOOL_GENERATE_IMAGE,
        crate::mcp::TOOL_CANCEL_TASK,
        crate::mcp::TOOL_INTEGRATE_TASK,
        crate::mcp::TOOL_TASK_WORKSPACE,
        crate::mcp::TOOL_SEND_THREAD,
        crate::mcp::TOOL_STOP_THREAD,
    ] {
        let key = prefixed_tool_name(tool);
        permission.insert(key.clone(), rules_for(documents, agent_name, &key));
    }
    // Durable waits let the Agent schedule future work, so the thread mode gates them.
    let set_wait = prefixed_tool_name(crate::mcp::TOOL_SET_WAIT);
    permission.insert(set_wait.clone(), rules_for(documents, agent_name, &set_wait));
    for &tool in crate::mcp::AUTO_ALLOWED_BUILTIN_TOOLS {
        let key = prefixed_tool_name(tool);
        permission.insert(key.clone(), rules_for_default_allow(documents, agent_name, &key));
    }
    for action in actions {
        let key = prefixed_tool_name(&action.tool_name);
        // Root actions auto-allow (Fulcrum asks); non-root mutating actions follow thread mode.
        let rules = if action.mutates && !action.needs_root {
            rules_for(documents, agent_name, &key)
        } else {
            rules_for_default_allow(documents, agent_name, &key)
        };
        permission.insert(key, rules);
    }
    Value::Object(permission)
}

/// Builds OpenCode's spawn environment with self-update disabled, the Ask first
/// agent injected via `OPENCODE_CONFIG_CONTENT`, and free hosted Models gated
/// behind `free_hosted_models`.
#[cfg(test)]
pub(crate) fn build_harness_env(
    extra: &[(String, String)],
    existing_config_content: Option<&str>,
    person: &[Value],
    free_hosted_models: bool,
) -> (Vec<(String, String)>, Vec<&'static str>) {
    build_harness_env_with_mcp(
        extra,
        existing_config_content,
        person,
        free_hosted_models,
        None,
        None,
        None,
    )
    .unwrap()
}

/// Like `build_harness_env`, also registering Lever's `crowbar` MCP server
/// directly in `OPENCODE_CONFIG_CONTENT` with `codemode: false` so OpenCode
/// exposes all `crowbar_*` tools as direct native tool calls (never truncated
/// out of OpenCode's Code Mode catalog) with a generous timeout.
pub(crate) fn build_harness_env_with_mcp<'a>(
    extra: &[(String, String)],
    existing_config_content: Option<&str>,
    person: &[Value],
    free_hosted_models: bool,
    background_compaction: Option<bool>,
    mcp_servers: impl IntoIterator<Item = &'a McpServerSpec>,
    instructions: Option<&Path>,
) -> crate::acp::SpawnEnvResult {
    let mut env_set: Vec<(String, String)> = extra
        .iter()
        .filter(|(k, _)| {
            k != "OPENCODE_CONFIG_CONTENT"
                && k != "OPENCODE_DISABLE_FREE_MODELS"
                && (free_hosted_models || k != "OPENCODE_DISABLE_MODELS_FETCH")
        })
        .cloned()
        .collect();
    let servers = mcp_servers.into_iter().collect::<Vec<_>>();
    let mut config = opencode_config(
        existing_config_content,
        person,
        extra,
        servers.iter().copied(),
        background_compaction,
    );
    if let Some(path) = instructions {
        let mut files = config["instructions"].as_array().cloned().unwrap_or_default();
        files.push(json!(path));
        config["instructions"] = files.into();
    }
    let content = config_for_spawn(config, &mut env_set, &servers)?;
    env_set.push(("OPENCODE_CONFIG_CONTENT".to_string(), content));
    let mut env_remove = Vec::new();
    if free_hosted_models {
        env_remove.push("OPENCODE_DISABLE_FREE_MODELS");
    } else {
        env_set.push(("OPENCODE_DISABLE_FREE_MODELS".to_string(), "1".to_string()));
        env_set.push(("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "1".to_string()));
    }
    Ok((env_set, env_remove))
}

const MAX_ENV_ENTRY: usize = 128 * 1024;
const MAX_CONFIG_BYTES: usize = MAX_ENV_ENTRY - "OPENCODE_CONFIG_CONTENT=\0".len();

pub(super) fn config_for_spawn(
    mut config: Value,
    env: &mut Vec<(String, String)>,
    registrations: &[&McpServerSpec],
) -> Result<String, crate::harness::HarnessSpawnError> {
    let content = config.to_string();
    if content.len() <= MAX_CONFIG_BYTES {
        return Ok(content);
    }
    resolve_permission_effects(&mut config, &|effect| {
        environment_reference(effect, env).filter(|value| matches!(value.as_str(), ALLOW | ASK | DENY))
    });
    let mut replacements = Vec::new();
    let mut split = |rules: &mut Value| {
        let references = permission_references(&rules.to_string(), env);
        *rules = Value::String(crate::sys::random_hex(16));
        replacements.push((rules.to_string(), references));
    };
    for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
        if let Some(rules) = config
            .get_mut("agent")
            .and_then(|a| a.get_mut(agent))
            .and_then(|a| a.get_mut("permission"))
        {
            split(rules);
        }
    }
    for key in ["permission", "permissions"] {
        if let Some(rules) = config.get_mut(key) {
            split(rules);
        }
    }
    for spec in registrations {
        if spec.name != mcp::MCP_SERVER_NAME
            && let Some(setup) = config
                .get_mut("mcp")
                .and_then(|servers| servers.get_mut(&spec.name))
                .and_then(|entry| entry.get_mut("environment"))
                .and_then(|env| env.get_mut(crate::shared_mcp::ENV_SETUP))
        {
            split(setup);
        }
    }
    let mut content = config.to_string();
    for (marker, references) in replacements {
        content = content.replacen(&marker, &references, 1);
    }
    if content.len() > MAX_CONFIG_BYTES {
        return Err(crate::harness::HarnessSpawnError::Harness(
            "OpenCode settings still exceed 128 KiB after splitting permissions. Shorten the inline configuration or repeated references.".into(),
        ));
    }
    Ok(content)
}

fn permission_references(rules: &str, env: &mut Vec<(String, String)>) -> String {
    let mut references = String::new();
    let mut start = 0;
    for (at, _) in rules.match_indices('{') {
        if at < start {
            continue;
        }
        let rest = &rules[at..];
        if !rest.starts_with("{env:") && !rest.starts_with("{file:") {
            continue;
        }
        let bounded = &rest[..rest.floor_char_boundary(MAX_ENV_ENTRY.min(rest.len()))];
        let Some(end) = bounded.find(['}', '"']).filter(|&i| bounded.as_bytes()[i] == b'}') else {
            continue;
        };
        append_permission_chunks(&mut references, &rules[start..at], env);
        references.push_str(&rest[..=end]);
        start = at + end + 1;
    }
    append_permission_chunks(&mut references, &rules[start..], env);
    references
}

fn append_permission_chunks(references: &mut String, mut text: &str, env: &mut Vec<(String, String)>) {
    while !text.is_empty() {
        let key = format!("CROWBAR_OPENCODE_RULES_{}", crate::sys::random_hex(8));
        let limit = MAX_ENV_ENTRY - key.len() - 2;
        let end = text.floor_char_boundary(text.len().min(limit));
        let _ = write!(references, "{{env:{key}}}");
        env.push((key, text[..end].to_owned()));
        text = &text[end..];
    }
}

fn ask_first_primary_permission(person: &[Value], actions: &[crate::actions::ActionPermission]) -> Value {
    let mut permission = ask_first_permission_for_with_actions(person, ASK_FIRST_AGENT, actions)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut subagent = rules_for(person, ASK_FIRST_AGENT, "subagent")
        .as_object()
        .cloned()
        .unwrap_or_default();
    // Route Ask first subagents through Lever's gated subagents unless all subagents are denied.
    let denies_all_subagents = subagent.get("*").and_then(Value::as_str) == Some(DENY)
        && subagent
            .iter()
            .next_back()
            .is_some_and(|(k, v)| k == "*" && v.as_str() == Some(DENY));
    if !denies_all_subagents {
        subagent.insert("general".to_string(), Value::from(DENY));
        subagent.insert("explore".to_string(), Value::from(DENY));
        subagent.insert(ASK_FIRST_GENERAL_SUBAGENT.to_string(), Value::from(ALLOW));
        subagent.insert(ASK_FIRST_EXPLORE_SUBAGENT.to_string(), Value::from(ALLOW));
    }
    permission.insert("subagent".to_string(), Value::Object(subagent));
    Value::Object(permission)
}

fn ask_first_general_subagent_permission(person: &[Value], actions: &[crate::actions::ActionPermission]) -> Value {
    let mut permission = ask_first_permission_for_with_actions(person, ASK_FIRST_GENERAL_SUBAGENT, actions)
        .as_object()
        .cloned()
        .unwrap_or_default();
    permission.insert("question".to_string(), Value::from(DENY));
    permission.insert("subagent".to_string(), Value::from(DENY));
    Value::Object(permission)
}

fn ask_first_explore_subagent_permission(person: &[Value]) -> Value {
    let mut permission = Map::new();
    permission.insert("*".to_string(), Value::from(DENY));
    permission.insert(
        "bash".to_string(),
        rules_for(person, ASK_FIRST_EXPLORE_SUBAGENT, "shell"),
    );
    permission.insert("grep".to_string(), Value::from(ALLOW));
    permission.insert("glob".to_string(), Value::from(ALLOW));
    permission.insert("webfetch".to_string(), Value::from(ALLOW));
    permission.insert("websearch".to_string(), Value::from(ALLOW));
    permission.insert(
        "read".to_string(),
        json!({
            "*": "allow",
            "*.env": "ask",
            "*.env.*": "ask",
            "*.env.example": "allow"
        }),
    );
    permission.insert("external_directory".to_string(), Value::from(ALLOW));
    permission.insert("subagent".to_string(), Value::from(DENY));
    Value::Object(permission)
}

fn deny_ask_first_subagents(agents: &mut Map<String, Value>, name: &str) {
    let mut agent = agents.get(name).and_then(Value::as_object).cloned().unwrap_or_default();
    let mut permission = agent
        .get("permission")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut subagent = match permission.get("subagent") {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::String(effect)) => {
            let mut map = Map::new();
            map.insert("*".to_string(), Value::from(effect.as_str()));
            map
        }
        _ => Map::new(),
    };
    subagent.insert(format!("{ASK_FIRST_AGENT}-*"), Value::from(DENY));
    permission.insert("subagent".to_string(), Value::Object(subagent));
    agent.insert("permission".to_string(), Value::Object(permission));
    agents.insert(name.to_string(), Value::Object(agent));
}

/// Produces the `OPENCODE_CONFIG_CONTENT` JSON string: OpenCode's
/// self-update switched off, and the Ask first agent, built from OpenCode's
/// own permission settings, added and made the agent a session starts with.
/// Ask first keeps the person's own rules for commands and edits (`person`,
/// their settings documents). It merges into any existing JSON object from
/// the environment, keeping the other agents there, and touches no file in
/// the person's home.
#[cfg(test)]
pub(crate) fn opencode_config_content(existing: Option<&str>, person: &[Value]) -> String {
    opencode_config_content_with_mcp(existing, person, None, None)
}

#[cfg(test)]
pub(crate) fn opencode_config_content_with_mcp(
    existing: Option<&str>,
    person: &[Value],
    mcp_server: Option<&McpServerSpec>,
    background_compaction: Option<bool>,
) -> String {
    opencode_config(existing, person, &[], mcp_server, background_compaction).to_string()
}

fn environment_reference(reference: &str, env: &[(String, String)]) -> Option<String> {
    let name = reference.strip_prefix("{env:")?.strip_suffix('}')?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    configured_var(env, name)
}

fn permission_reference(
    reference: &str,
    env: &[(String, String)],
    directory: Option<&Path>,
) -> Option<(String, String)> {
    if let Some(value) = environment_reference(reference, env) {
        return Some((reference.to_owned(), value));
    }
    let file = reference.strip_prefix("{file:")?.strip_suffix('}')?;
    if file.contains(['{', '}']) {
        return None;
    }
    let (path, inline) = if let Some(relative) = file.strip_prefix("~/") {
        (
            PathBuf::from(env_var(env, "HOME")?).join(relative),
            reference.to_owned(),
        )
    } else if Path::new(file).is_absolute() {
        (PathBuf::from(file), reference.to_owned())
    } else {
        let path = std::path::absolute(directory?.join(file)).ok()?;
        let name = path.to_str()?;
        if name.contains(['{', '}']) {
            return None;
        }
        let inline = format!("{{file:{name}}}");
        (path, inline)
    };
    let bytes = crowbar_fs::read_regular_bounded(&path, 4096).ok()?;
    Some((inline, std::str::from_utf8(&bytes).ok()?.trim().to_owned()))
}

fn resolve_permission_effects(section: &mut Value, lookup: &impl Fn(&str) -> Option<String>) {
    fn resolve(rule: &mut Value, lookup: &impl Fn(&str) -> Option<String>) {
        match rule {
            Value::Object(patterns) => {
                for effect in patterns.values_mut() {
                    resolve(effect, lookup);
                }
            }
            Value::String(effect) => {
                if let Some(value) = lookup(effect) {
                    *effect = value;
                }
            }
            _ => {}
        }
    }
    if let Some(rules) = section.get_mut("permission") {
        resolve(rules, lookup);
    }
    if let Some(rules) = section.get_mut("permissions").and_then(Value::as_array_mut) {
        for rule in rules {
            if let Some(effect) = rule.get_mut("effect") {
                resolve(effect, lookup);
            }
        }
    }
}

fn resource_pattern(mut rest: &str, lookup: &impl Fn(&str) -> Option<(String, String)>) -> Option<String> {
    let mut pattern = String::with_capacity(rest.len());
    let mut pending = String::new();
    let mut wildcard = true;
    let mut nonempty = false;
    let mut append = |inline: &str, value: &str| {
        pending.push_str(value);
        if pending.contains("{env:") || pending.contains("{file:") {
            return None;
        }
        if let Some(start) = pending.rfind('{')
            && ("{env:".starts_with(&pending[start..]) || "{file:".starts_with(&pending[start..]))
        {
            pending.drain(..start);
        } else {
            pending.clear();
        }
        wildcard &= value.trim_matches('*').is_empty();
        nonempty |= !value.is_empty();
        pattern.push_str(inline);
        Some(())
    };
    while let Some(start) = rest.find('{') {
        let (literal, reference) = rest.split_at(start);
        append(literal, literal)?;
        if !reference.starts_with("{env:") && !reference.starts_with("{file:") {
            append("{", "{")?;
            rest = &reference[1..];
            continue;
        }
        let (token, tail) = reference.split_at(reference.find('}')? + 1);
        let (inline, value) = lookup(token)?;
        append(&inline, &value)?;
        rest = tail;
    }
    append(rest, rest)?;
    Some(if wildcard && nonempty { "*".into() } else { pattern })
}

fn resolve_ask_first_rules(section: &mut Value, lookup: &impl Fn(&str) -> Option<(String, String)>) {
    resolve_permission_effects(section, &|effect| {
        if !effect.contains("{env:") && !effect.contains("{file:") {
            return None;
        }
        Some(
            lookup(effect)
                .map(|(_, value)| value)
                .filter(|value| matches!(value.as_str(), ALLOW | ASK | DENY))
                .unwrap_or_else(|| DENY.to_owned()),
        )
    });
    let resource = |pattern: String, effect: &mut Value| {
        resource_pattern(&pattern, lookup).unwrap_or_else(|| {
            *effect = Value::from(DENY);
            pattern
        })
    };
    if let Some(actions) = section.get_mut("permission").and_then(Value::as_object_mut) {
        for rules in actions.values_mut().filter_map(Value::as_object_mut) {
            for (pattern, mut effect) in std::mem::take(rules) {
                let pattern = resource(pattern, &mut effect);
                rules.shift_remove(&pattern);
                rules.insert(pattern, effect);
            }
        }
    }
    if let Some(rules) = section.get_mut("permissions").and_then(Value::as_array_mut) {
        for rule in rules {
            if let Some(pattern) = rule.get("resource").and_then(Value::as_str).map(str::to_owned)
                && let Some(effect) = rule.get_mut("effect")
            {
                rule["resource"] = Value::from(resource(pattern, effect));
            }
        }
    }
}

fn ask_first_settings(mut doc: Value, env: &[(String, String)], directory: Option<&Path>) -> Value {
    let lookup = |reference: &str| permission_reference(reference, env, directory);
    resolve_ask_first_rules(&mut doc, &lookup);
    for name in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT, ASK_FIRST_EXPLORE_SUBAGENT] {
        if let Some(agent) = doc.get_mut("agent").and_then(|a| a.get_mut(name)) {
            resolve_ask_first_rules(agent, &lookup);
        }
    }
    doc
}

fn opencode_config<'a>(
    existing: Option<&str>,
    person: &[Value],
    env: &[(String, String)],
    mcp_servers: impl IntoIterator<Item = &'a McpServerSpec>,
    background_compaction: Option<bool>,
) -> Value {
    let mut documents = person.to_vec();
    let mut map = Map::new();
    if let Some(doc) = existing.and_then(parse_jsonc) {
        map = doc.as_object().cloned().unwrap_or_default();
        documents.push(ask_first_settings(doc, env, None));
    }
    let person_docs = documents.as_slice();
    if let Some(enabled) = background_compaction
        && let Some(compaction) = map.entry("compaction").or_insert_with(|| json!({})).as_object_mut()
    {
        compaction.insert("background".into(), json!(enabled));
    }
    let mut plugins = match map.remove("plugins") {
        Some(Value::Array(plugins)) => plugins,
        _ => Vec::new(),
    };
    plugins.push(json!("-opencode.tool.automation"));
    map.insert("plugins".to_string(), Value::Array(plugins));
    map.insert("update".to_string(), json!("disable"));
    map.insert("default_agent".to_string(), json!(ASK_FIRST_AGENT));
    let mut servers = mcp_servers.into_iter().peekable();
    let action_permissions = servers
        .peek()
        .filter(|s| s.name == mcp::MCP_SERVER_NAME)
        .map_or_default(|s| s.action_permissions.as_slice());
    let mut agents = map.get("agent").and_then(Value::as_object).cloned().unwrap_or_default();
    agents.insert(
        ASK_FIRST_AGENT.to_string(),
        json!({
            "mode": "primary",
            "description": "Asks before it runs a command or edits a file.",
            "permission": ask_first_primary_permission(person_docs, action_permissions),
        }),
    );
    agents.insert(
        ASK_FIRST_GENERAL_SUBAGENT.to_string(),
        json!({
            "mode": "subagent",
            "description": "General-purpose agent for researching complex questions and executing multi-step tasks.",
            "permission": ask_first_general_subagent_permission(person_docs, action_permissions),
        }),
    );
    agents.insert(
        ASK_FIRST_EXPLORE_SUBAGENT.to_string(),
        json!({
            "mode": "subagent",
            "description": "Fast agent specialized for exploring codebases.",
            "permission": ask_first_explore_subagent_permission(person_docs),
        }),
    );
    deny_ask_first_subagents(&mut agents, "build");
    deny_ask_first_subagents(&mut agents, "plan");
    map.insert("agent".to_string(), Value::Object(agents));
    if servers.peek().is_some() {
        let mut mcp_map = map
            .remove("mcp")
            .and_then(|mcp| match mcp {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default();
        for spec in servers {
            let mut command = Vec::with_capacity(1 + spec.args.len());
            command.push(spec.command.display().to_string());
            command.extend(spec.args.iter().cloned());
            let mut environment = Map::new();
            for (k, v) in &spec.env {
                if !v.is_empty() {
                    environment.insert(k.clone(), Value::String(v.clone()));
                }
            }
            if spec.name == mcp::MCP_SERVER_NAME {
                environment
                    .entry(mcp::ENV_MCP_META_SESSION_KEY.to_string())
                    .or_insert_with(|| Value::String(OPENCODE_MCP_META_SESSION_KEY.to_string()));
            }
            mcp_map.insert(
                spec.name.clone(),
                json!({
                    "type": "local",
                    "command": command,
                    "environment": Value::Object(environment),
                    "codemode": false,
                    "timeout": OPENCODE_MCP_TIMEOUT_MS,
                }),
            );
        }
        map.insert("mcp".to_string(), Value::Object(mcp_map));
    }
    Value::Object(map)
}
