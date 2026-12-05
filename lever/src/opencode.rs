//! What Lever reads of the person's own OpenCode settings: their rules for
//! commands and edits, so the Ask first agent Lever adds keeps them.
//!
//! OpenCode gives an agent's own rules after every rule in the person's
//! settings, and the last rule that matches wins. Ask first's own rule asks
//! before every command and every edit, so it would outrank a rule of the
//! person's that refuses one. Ask first carries the person's rules again,
//! after its own, so theirs still decide what they name.
//!
//! The settings read are those OpenCode reads for every directory, in its
//! order: `opencode.json` and `opencode.jsonc` in its config directory, the
//! file `OPENCODE_CONFIG` names, then `OPENCODE_CONFIG_CONTENT`. A project's
//! own settings, which OpenCode reads for a session in that project, are not.

use crate::discovery::{Classified, KnownSessions, Listing, SessionDiscoverer, spec_has_data, watch_specs_from_paths};
use crate::harness::{ExternalSession, HarnessConfig};
use crate::mcp::{self, McpServerSpec};
use crate::sys;
use crate::watcher::WatchSpec;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// OpenCode MCP request timeout (5 minutes) so inline Share ask cards and
/// paced Agent input ops never trip OpenCode's 5-second default timeout.
const OPENCODE_MCP_TIMEOUT_MS: u64 = 300_000;
/// OpenCode `_meta` key identifying the calling native session on shared MCP servers.
const OPENCODE_MCP_META_SESSION_KEY: &str = "ai.opencode/sessionID";

/// The OpenCode agent that is Lever's Ask first mode.
pub const ASK_FIRST_AGENT: &str = "crowbar-ask-first";
/// Subagents Lever adds to OpenCode so Ask first subagents ask before commands,
/// edits, or Lever tools instead of inheriting OpenCode's unrestricted built-in
/// `general` and `explore` subagents.
pub const ASK_FIRST_GENERAL_SUBAGENT: &str = "crowbar-ask-first-general";
pub const ASK_FIRST_EXPLORE_SUBAGENT: &str = "crowbar-ask-first-explore";

/// What a rule does.
const ASK: &str = "ask";
const ALLOW: &str = "allow";
const DENY: &str = "deny";

/// The settings documents OpenCode reads for every directory, in its order,
/// with the environment the harness is given (`env`, where a key is set
/// there) over Lever's own. `content` is `OPENCODE_CONFIG_CONTENT` as the
/// harness would have it before Lever adds to it.
pub fn person_settings(env: &[(String, String)], content: Option<&str>) -> Vec<Value> {
    let var = |key: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(key).ok())
            .filter(|v| !v.is_empty())
    };
    let config_dir = var("OPENCODE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| var("XDG_CONFIG_HOME").map(|x| PathBuf::from(x).join("opencode")))
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".config/opencode")));
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(dir) = config_dir {
        files.push(dir.join("opencode.json"));
        files.push(dir.join("opencode.jsonc"));
    }
    files.extend(var("OPENCODE_CONFIG").map(PathBuf::from));
    let mut documents: Vec<Value> = files
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|text| parse_jsonc(&text))
        .collect();
    documents.extend(content.and_then(parse_jsonc));
    documents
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
    // An action is matched as OpenCode matches it: `*` is any run of
    // characters and `?` any one.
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
    // Preserve any explicit rules the person set directly on `agent_name`
    // (for example in `opencode.json` or `OPENCODE_CONFIG_CONTENT`), applying
    // them after top-level rules without leaking primary-agent rules into
    // subagents.
    for document in documents {
        if let Some(agent_cfg) = document.get("agent").and_then(|a| a.get(agent_name)) {
            collect_rules(agent_cfg);
        }
    }
    // A pattern given again is where it was given last: that is the one
    // that counts.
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
fn matches_wildcard(input: &str, pattern: &str) -> bool {
    let (text, pat): (Vec<char>, Vec<char>) = (input.chars().collect(), pattern.chars().collect());
    // The last `*` seen, and where in the input it began to match.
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
/// (which Fulcrum guards via the root helper per ADR 0054) by default, except
/// where the person's own rules say otherwise. Concrete tool keys are emitted
/// after `crowbar_*` so explicit rules and per-tool defaults take precedence
/// over `crowbar_*`.
#[cfg(test)]
pub fn ask_first_permission(documents: &[Value]) -> Value {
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
    permission.insert("crowbar_*".to_string(), rules_for(documents, agent_name, "crowbar_*"));
    let make_project = format!("{}_{}", crate::mcp::MCP_SERVER_NAME, crate::mcp::TOOL_MAKE_PROJECT);
    permission.insert(make_project.clone(), rules_for(documents, agent_name, &make_project));
    // A wait that outlasts its turn is the Agent setting itself to work
    // later, so the thread's mode judges it (ADR 0052).
    let set_wait = format!("{}_{}", crate::mcp::MCP_SERVER_NAME, crate::mcp::TOOL_SET_WAIT);
    permission.insert(set_wait.clone(), rules_for(documents, agent_name, &set_wait));
    let desktop_context = format!("{}_{}", crate::mcp::MCP_SERVER_NAME, crate::mcp::TOOL_DESKTOP_CONTEXT);
    permission.insert(
        desktop_context.clone(),
        rules_for_default_allow(documents, agent_name, &desktop_context),
    );
    for tool in [
        crate::mcp::TOOL_READ_CLIPBOARD,
        crate::mcp::TOOL_READ_SELECTION,
        crate::mcp::TOOL_CAPTURE_WINDOW,
        crate::mcp::TOOL_CAPTURE_DISPLAY,
        crate::mcp::TOOL_CAPTURE,
        crate::mcp::TOOL_CLICK,
        crate::mcp::TOOL_DOUBLE_CLICK,
        crate::mcp::TOOL_DRAG,
        crate::mcp::TOOL_SCROLL,
        crate::mcp::TOOL_TYPE,
        crate::mcp::TOOL_KEY,
        crate::mcp::TOOL_WAIT,
        crate::mcp::TOOL_ZOOM,
        crate::mcp::TOOL_READ_TERMINAL,
        crate::mcp::TOOL_READ_TREE,
        crate::mcp::TOOL_LIST_WAITS,
        crate::mcp::TOOL_END_WAIT,
        // Fulcrum asks the person before any act as root runs (ADR 0054):
        // the harness does not ask a second time.
        crate::mcp::TOOL_RUN_AS_ROOT,
        crate::mcp::TOOL_RUN_AS_ROOT_IN_ORDER,
    ] {
        let key = format!("{}_{tool}", crate::mcp::MCP_SERVER_NAME);
        permission.insert(key.clone(), rules_for_default_allow(documents, agent_name, &key));
    }
    for action in actions {
        let key = format!("{}_{}", crate::mcp::MCP_SERVER_NAME, action.tool_name);
        // Per ADR 0049 and ADR 0054, root actions are gated by Fulcrum's ask
        // through the root helper in every mode (so the harness does not ask a
        // second time), while non-root mutating actions follow the thread's mode.
        let rules = if action.mutates && !action.needs_root {
            rules_for(documents, agent_name, &key)
        } else {
            rules_for_default_allow(documents, agent_name, &key)
        };
        permission.insert(key, rules);
    }
    Value::Object(permission)
}

/// The person's name for a provider OpenCode has Models from, which it gives
/// only an ID: the provider's own spelling for those known here, and the ID
/// as it is for any other.
pub fn provider_name(id: &str) -> String {
    const NAMES: [(&str, &str); 12] = [
        ("opencode", "OpenCode"),
        ("anthropic", "Anthropic"),
        ("openai", "OpenAI"),
        ("google", "Google"),
        ("github-copilot", "GitHub Copilot"),
        ("openrouter", "OpenRouter"),
        ("amazon-bedrock", "Amazon Bedrock"),
        ("azure", "Azure"),
        ("xai", "xAI"),
        ("ollama", "Ollama"),
        ("lmstudio", "LM Studio"),
        ("mistral", "Mistral"),
    ];
    NAMES
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Whether `config` invokes OpenCode.
pub fn is_opencode_config(config: &HarnessConfig) -> bool {
    let program_name = Path::new(&config.program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    program_name.eq_ignore_ascii_case("opencode") || config.name.eq_ignore_ascii_case("opencode")
}

/// OpenCode's data directory (`$XDG_DATA_HOME/opencode`, or
/// `$HOME/.local/share/opencode`), respecting `env` overrides over Lever's own.
pub fn data_dir(env: &[(String, String)]) -> Option<PathBuf> {
    let var = |key: &str| env_var(env, key);
    var("XDG_DATA_HOME")
        .map(|x| PathBuf::from(x).join("opencode"))
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".local/share/opencode")))
}

/// A variable from the harness's environment, over Lever's own.
fn env_var(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(key).ok())
        .filter(|v| !v.is_empty())
}

/// OpenCode's database, as a release build of OpenCode finds it:
/// `OPENCODE_DB` when set, or `opencode.db`, taken from its data directory
/// unless absolute. `None` for one kept in memory, which has no file to
/// watch.
pub fn database_path(env: &[(String, String)]) -> Option<PathBuf> {
    let name = env_var(env, "OPENCODE_DB").unwrap_or_else(|| "opencode.db".to_string());
    if name == ":memory:" {
        return None;
    }
    let path = PathBuf::from(&name);
    let path = if path.is_absolute() {
        path
    } else {
        data_dir(env)?.join(path)
    };
    Some(lexical(&path))
}

/// A path with `.` and `..` taken out by the path alone, whether or not
/// what they name is there, as OpenCode resolves its database's.
fn lexical(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            other => resolved.push(other),
        }
    }
    resolved
}

/// Where a database that is a link leads, even when the file it leads to is
/// not there yet: SQLite makes it there, and its sidecars beside it. Each
/// link on the way is followed from the folder it is really in, as the
/// system follows it.
fn link_target(db: &Path) -> Option<PathBuf> {
    if let Ok(target) = std::fs::canonicalize(db) {
        return Some(target);
    }
    // As many links as the system follows before it gives up.
    const MAX_LINKS: usize = 40;
    let mut current = db.to_path_buf();
    for _ in 0..MAX_LINKS {
        let Ok(link) = std::fs::read_link(&current) else {
            break;
        };
        let joined = if link.is_absolute() {
            link
        } else {
            let dir = current.parent()?;
            std::fs::canonicalize(dir)
                .unwrap_or_else(|_| dir.to_path_buf())
                .join(link)
        };
        // The folder it names, where it is there, is taken as it really is.
        current = match (
            joined.parent().and_then(|dir| std::fs::canonicalize(dir).ok()),
            joined.file_name(),
        ) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => lexical(&joined),
        };
    }
    (current != db).then_some(current)
}

/// Watches a SQLite database and the files beside it its writes change.
fn database_watch(db: &Path) -> Option<WatchSpec> {
    let (dir, name) = (db.parent()?, db.file_name()?.to_str()?);
    let mut filenames = vec![name.to_string()];
    filenames.extend(SQLITE_SIDECARS.iter().map(|side| format!("{name}{side}")));
    Some(WatchSpec::files(dir.to_path_buf(), filenames))
}

/// OpenCode's [`SessionDiscoverer`]: watches OpenCode's own database
/// ([`database_path`] and its WAL/journal sidecars), lists sessions across all
/// folders via short-lived ACP `session/list`, and classifies each brand-new
/// unseen session with OpenCode's own `opencode session export` so subagents
/// and empty sessions are never listed as threads. OpenCode is never kept
/// running for this.
///
/// A session becomes a thread only on positive evidence that it is a
/// top-level session with a message: its export has messages and no parent. A
/// session whose export fails is left for a later pass, tried again after a
/// wait that grows each time, and only an export that names a parent marks it
/// a subagent for good.
/// Builds OpenCode's spawn environment with self-update disabled, the Ask first
/// agent injected via `OPENCODE_CONFIG_CONTENT`, and free hosted Models gated
/// behind `free_hosted_models`.
#[cfg(test)]
pub fn build_harness_env(
    extra: &[(String, String)],
    existing_config_content: Option<&str>,
    person: &[Value],
    free_hosted_models: bool,
) -> (Vec<(String, String)>, Vec<&'static str>) {
    build_harness_env_with_mcp(extra, existing_config_content, person, free_hosted_models, None)
}

/// Like [`build_harness_env`], also registering Lever's `crowbar` MCP server
/// directly in `OPENCODE_CONFIG_CONTENT` with `codemode: false` so OpenCode
/// exposes all `crowbar_*` tools as direct native tool calls (never truncated
/// out of OpenCode's Code Mode catalog) with a generous timeout.
pub fn build_harness_env_with_mcp(
    extra: &[(String, String)],
    existing_config_content: Option<&str>,
    person: &[Value],
    free_hosted_models: bool,
    mcp_server: Option<&McpServerSpec>,
) -> (Vec<(String, String)>, Vec<&'static str>) {
    let mut env_set: Vec<(String, String)> = extra
        .iter()
        .filter(|(k, _)| {
            k != "OPENCODE_CONFIG_CONTENT"
                && k != "OPENCODE_DISABLE_FREE_MODELS"
                && (free_hosted_models || k != "OPENCODE_DISABLE_MODELS_FETCH")
        })
        .cloned()
        .collect();
    env_set.push((
        "OPENCODE_CONFIG_CONTENT".to_string(),
        opencode_config_content_with_mcp(existing_config_content, person, mcp_server),
    ));
    let mut env_remove = Vec::new();
    if free_hosted_models {
        env_remove.push("OPENCODE_DISABLE_FREE_MODELS");
    } else {
        env_set.push(("OPENCODE_DISABLE_FREE_MODELS".to_string(), "1".to_string()));
        env_set.push(("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "1".to_string()));
    }
    (env_set, env_remove)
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
    // Unless the person explicitly refused all subagents, route Ask first to
    // Lever's Ask-first subagents instead of OpenCode's unrestricted built-in
    // `general` and `explore` subagents.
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
pub fn opencode_config_content(existing: Option<&str>, person: &[Value]) -> String {
    opencode_config_content_with_mcp(existing, person, None)
}

/// Like [`opencode_config_content`], also configuring `mcp_server` (when
/// provided) under `"mcp"` with `"codemode": false` so all Lever tools stay
/// directly callable rather than hidden behind OpenCode's Code Mode catalog.
pub fn opencode_config_content_with_mcp(
    existing: Option<&str>,
    person: &[Value],
    mcp_server: Option<&McpServerSpec>,
) -> String {
    let existing_doc = existing.and_then(parse_jsonc);
    let mut map = existing_doc
        .as_ref()
        .and_then(|val| val.as_object().cloned())
        .unwrap_or_default();
    let effective_person: Vec<Value>;
    let person_docs: &[Value] = match &existing_doc {
        Some(doc) if person.last() != Some(doc) => {
            effective_person = person.iter().cloned().chain(std::iter::once(doc.clone())).collect();
            &effective_person
        }
        _ => person,
    };
    map.insert("update".to_string(), json!("disable"));
    map.insert("default_agent".to_string(), json!(ASK_FIRST_AGENT));
    let action_permissions = mcp_server.map(|s| s.action_permissions.as_slice()).unwrap_or(&[]);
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
    if let Some(spec) = mcp_server {
        let mut mcp_map = map.get("mcp").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut command = Vec::with_capacity(1 + spec.args.len());
        command.push(spec.command.display().to_string());
        command.extend(spec.args.iter().cloned());
        let mut environment = Map::new();
        for (k, v) in &spec.env {
            if !v.is_empty() {
                environment.insert(k.clone(), Value::String(v.clone()));
            }
        }
        environment
            .entry(mcp::ENV_MCP_META_SESSION_KEY.to_string())
            .or_insert_with(|| Value::String(OPENCODE_MCP_META_SESSION_KEY.to_string()));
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
        map.insert("mcp".to_string(), Value::Object(mcp_map));
    }
    Value::Object(map).to_string()
}

/// Builds a sanitized environment for one-shot OpenCode discovery/export
/// commands: never enables free hosted Models, never contacts
/// `models.opencode.ai`, disables self-update, strips `CROWBAR_THREAD_ID`, and
/// removes `PWD` so `.current_dir(...)` is honored.
pub fn build_discovery_env(config: &HarnessConfig) -> (Vec<(String, String)>, Vec<&'static str>) {
    let existing_config = config
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok());
    let mut env_set: Vec<(String, String)> = config
        .env
        .iter()
        .filter(|(k, _)| {
            k != "OPENCODE_CONFIG_CONTENT"
                && k != "OPENCODE_DISABLE_FREE_MODELS"
                && k != "OPENCODE_DISABLE_MODELS_FETCH"
                && k != "PWD"
                && k != crate::actions::ENV_THREAD_ID
        })
        .cloned()
        .collect();
    let mut cfg_map = existing_config
        .as_deref()
        .and_then(parse_jsonc)
        .and_then(|val| val.as_object().cloned())
        .unwrap_or_default();
    cfg_map.insert("update".to_string(), json!("disable"));
    env_set.push((
        "OPENCODE_CONFIG_CONTENT".to_string(),
        Value::Object(cfg_map).to_string(),
    ));
    env_set.push(("OPENCODE_DISABLE_FREE_MODELS".to_string(), "1".to_string()));
    env_set.push(("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "1".to_string()));
    (env_set, vec!["PWD", crate::actions::ENV_THREAD_ID])
}

/// Computes the watch specs for OpenCode's database and configured extra watch paths.
pub fn watch_specs_for(config: &HarnessConfig) -> Vec<WatchSpec> {
    let mut watch_specs = watch_specs_from_paths(&config.watch_paths);
    if let Some(db) = database_path(&config.env) {
        watch_specs.extend(database_watch(&db));
        // A database that is a link is written where it leads, and its
        // sidecars are kept there.
        if let Some(target) = link_target(&db)
            && target != db
        {
            watch_specs.extend(database_watch(&target));
        }
    }
    watch_specs
}

pub struct OpenCodeSessionDiscoverer {
    config: HarnessConfig,
    lister: Box<dyn SessionDiscoverer>,
    watch_specs: Vec<WatchSpec>,
    cli_timeout: Duration,
    /// Sessions whose export failed.
    failures: Mutex<HashMap<String, Failures>>,
}

/// The files beside an SQLite database that its writes also change.
const SQLITE_SIDECARS: [&str; 3] = ["-wal", "-journal", "-shm"];
/// How long one `opencode session` command may run before it is ended.
const CLI_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a pass starts exports for; what is left goes to the next pass.
const CLASSIFY_BUDGET: Duration = Duration::from_secs(2);
/// The least time left of a pass's budget that a later export starts with.
const EXPORT_FLOOR: Duration = Duration::from_millis(500);
/// How long a session whose export failed waits before it is tried again,
/// doubling each time it fails, up to [`EXPORT_RETRY_MAX`].
const EXPORT_RETRY: Duration = Duration::from_secs(5);
const EXPORT_RETRY_MAX: Duration = Duration::from_secs(300);
/// The most a `session export` may print.
const CLI_MAX_STDOUT: usize = 64 * 1024 * 1024;

impl OpenCodeSessionDiscoverer {
    pub fn new(config: HarnessConfig, watch_specs: Vec<WatchSpec>, lister: Box<dyn SessionDiscoverer>) -> Self {
        Self::with_cli_timeout(config, watch_specs, lister, CLI_TIMEOUT)
    }

    fn with_cli_timeout(
        config: HarnessConfig,
        watch_specs: Vec<WatchSpec>,
        lister: Box<dyn SessionDiscoverer>,
        cli_timeout: Duration,
    ) -> Self {
        Self {
            config,
            lister,
            watch_specs,
            cli_timeout,
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Runs `opencode session <args>`, bounded in time and output.
    fn run_cli(&self, args: &[&str], timeout: Duration) -> Ran {
        let (env_set, env_remove) = build_discovery_env(&self.config);
        let mut cmd = Command::new(&self.config.program);
        cmd.arg("session").args(args).env_remove("PWD");
        for key in &env_remove {
            cmd.env_remove(key);
        }
        for (key, value) in &env_set {
            cmd.env(key, value);
        }
        match sys::run_bounded(cmd, timeout, CLI_MAX_STDOUT) {
            Ok(out) if out.success => Ran::Printed(String::from_utf8_lossy(&out.stdout).into_owned()),
            Err(err) if err == sys::TIMED_OUT => Ran::TimedOut,
            _ => Ran::Failed,
        }
    }

    fn run_cli_export(&self, session_id: &str, timeout: Duration) -> Result<ExportSummary, Ran> {
        match self.run_cli(&["export", "--standalone", session_id], timeout) {
            Ran::Printed(out) => parse_cli_session_export(&out).ok_or(Ran::Failed),
            other => Err(other),
        }
    }

    fn failures(&self) -> std::sync::MutexGuard<'_, HashMap<String, Failures>> {
        self.failures.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// When a session whose export failed lately may be tried again, while
    /// it may not yet. One the harness has changed since may be at once.
    fn backing_off(&self, session: &ExternalSession) -> Option<Instant> {
        self.failures()
            .get(&session.harness_session_id)
            .filter(|failed| failed.stamp == session.stamp)
            .map(|failed| failed.retry)
            .filter(|retry| Instant::now() < *retry)
    }

    /// A session's export failed: it waits longer each time before the
    /// next. Returns when it may be tried again.
    fn failed(&self, session: &ExternalSession) -> Instant {
        let mut failures = self.failures();
        let failed = failures.entry(session.harness_session_id.clone()).or_insert(Failures {
            count: 0,
            retry: Instant::now(),
            stamp: None,
        });
        // A session the harness has changed since starts its count again.
        if failed.stamp != session.stamp {
            failed.count = 0;
        }
        failed.count = failed.count.saturating_add(1);
        let wait = EXPORT_RETRY
            .saturating_mul(1 << failed.count.clamp(1, 8).saturating_sub(1))
            .min(EXPORT_RETRY_MAX);
        failed.retry = Instant::now() + wait;
        failed.stamp = session.stamp.clone();
        failed.retry
    }
}

impl SessionDiscoverer for OpenCodeSessionDiscoverer {
    fn watch_specs(&self) -> Vec<WatchSpec> {
        self.watch_specs.clone()
    }

    fn has_store_data(&self) -> bool {
        self.watch_specs.iter().any(spec_has_data)
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        self.lister.list_sessions()
    }

    fn needs_classification(&self) -> bool {
        true
    }

    fn classify_sessions(&self, sessions: Vec<ExternalSession>, known: &KnownSessions) -> Classified {
        let started = Instant::now();
        let mut found = Classified::default();
        let (mut unseen, seen): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|s| known.unseen(s));
        // One found empty or archived, unchanged since, is no thread.
        found.sessions = seen.into_iter().filter(|s| !known.is_quiet(s)).collect();
        // The newest first, so a session started just now is not held back
        // behind older ones Lever has yet to look at.
        unseen.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.stamp.cmp(&a.stamp)));
        for mut session in unseen {
            let sid = session.harness_session_id.clone();
            if let Some(retry) = self.backing_off(&session) {
                found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry)));
                continue;
            }
            let left = CLASSIFY_BUDGET.saturating_sub(started.elapsed());
            // Too little left for an export to finish is left for the next pass.
            if found.changed_after && left < EXPORT_FLOOR {
                found.more = true;
                break;
            }
            // The first export has its full time; the rest only what is left
            // of the pass's, so a slow old one does not hold back the newest.
            let first = !found.changed_after;
            let timeout = if first {
                self.cli_timeout
            } else {
                left.min(self.cli_timeout)
            };
            found.changed_after = true;
            // Only the session's own export says it has a message and no
            // parent: a title and a later `updated` come from a rename too.
            let summary = match self.run_cli_export(&sid, timeout) {
                Ok(summary) => summary,
                Err(Ran::TimedOut) if !first => {
                    // Out of the pass's time: first in line on the next.
                    found.more = true;
                    break;
                }
                Err(_) => {
                    // Unknown: never published, and tried again after a wait.
                    let retry = self.failed(&session);
                    found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry)));
                    continue;
                }
            };
            self.failures().remove(&sid);
            if summary.has_parent {
                session.is_subagent = true;
                found.sessions.push(session);
            } else if summary.archived || !summary.has_messages {
                if let Some(stamp) = session.stamp.clone() {
                    found.quiet.push((sid, stamp));
                }
            } else {
                session.created = summary.created_secs.or(session.created);
                if session.title.is_none() {
                    session.title = summary.title;
                }
                found.sessions.push(session);
            }
        }
        found
    }
}

/// How a `session` command ran.
#[derive(Debug, PartialEq, Eq)]
enum Ran {
    Printed(String),
    TimedOut,
    Failed,
}

/// A session whose export failed: how often in a row, when it may be tried
/// again, and its stamp then.
#[derive(Debug)]
struct Failures {
    count: u32,
    retry: Instant,
    stamp: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ExportSummary {
    has_parent: bool,
    has_messages: bool,
    archived: bool,
    title: Option<String>,
    created_secs: Option<i64>,
}

fn parse_cli_session_export(stdout: &str) -> Option<ExportSummary> {
    let val: Value = serde_json::from_str(stdout.trim()).ok()?;
    let info = val.get("info")?;
    let has_parent = ["parentID", "parentId", "parent_id"].iter().any(|k| {
        info.get(*k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    });
    let has_messages = val
        .get("messages")
        .and_then(Value::as_array)
        .is_some_and(|m| !m.is_empty());
    let archived = info
        .get("time")
        .and_then(|t| t.get("archived"))
        .is_some_and(|a| !a.is_null());
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let created_secs = info
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(Value::as_i64)
        .filter(|ms| *ms > 0)
        .map(|ms| ms / 1000);
    Some(ExportSummary {
        has_parent,
        has_messages,
        archived,
        title,
        created_secs,
    })
}

/// Reads JSON with comments and trailing commas, as OpenCode's settings may
/// have them. What is not an object is not settings.
pub fn parse_jsonc(text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(&strip_jsonc(text)).ok()?;
    value.is_object().then_some(value)
}

/// JSON with its comments taken out, then any comma before a closing
/// bracket: a comment may come between the two.
fn strip_jsonc(text: &str) -> String {
    without_trailing_commas(&without_comments(text))
}

/// Calls `outside` for each character outside a string, and passes each one
/// inside a string, quotes and escapes too, to `out` as it is.
fn each_outside_strings(text: &str, mut outside: impl FnMut(&[char], &mut usize, &mut String)) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '"' {
            out.push('"');
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == '\\' && i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if chars[i - 1] == '"' {
                    break;
                }
            }
        } else {
            outside(&chars, &mut i, &mut out);
        }
    }
    out
}

/// The text with its `//` and `/* */` comments taken out.
fn without_comments(text: &str) -> String {
    each_outside_strings(text, |chars, i, out| {
        if chars[*i] == '/' && chars.get(*i + 1) == Some(&'/') {
            while *i < chars.len() && chars[*i] != '\n' {
                *i += 1;
            }
        } else if chars[*i] == '/' && chars.get(*i + 1) == Some(&'*') {
            *i += 2;
            while *i < chars.len() && !(chars[*i] == '*' && chars.get(*i + 1) == Some(&'/')) {
                *i += 1;
            }
            *i += 2;
            out.push(' ');
        } else {
            out.push(chars[*i]);
            *i += 1;
        }
    })
}

/// The text with no comma just before a closing bracket.
fn without_trailing_commas(text: &str) -> String {
    each_outside_strings(text, |chars, i, out| {
        let closes = chars[*i] == ',' && matches!(chars[*i + 1..].iter().find(|c| !c.is_whitespace()), Some('}' | ']'));
        if !closes {
            out.push(chars[*i]);
        }
        *i += 1;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_with_comments_and_trailing_commas_are_read() {
        let text = r#"{
            // the person's own
            "permission": { "bash": { "rm *": "deny", }, /* and edits */ "edit": "ask", },
            "url": "https://example.org/a//b",
            "quote": "a \" // not a comment",
        }"#;
        assert_eq!(
            parse_jsonc(text),
            Some(json!({
                "permission": { "bash": { "rm *": "deny" }, "edit": "ask" },
                "url": "https://example.org/a//b",
                "quote": "a \" // not a comment",
            }))
        );
        // A comment after a trailing comma, or in place of the last entry.
        let commented = "{ \"permission\": { \"bash\": {\n  \"rm *\": \"deny\", // keep\n  // \"ls\": \"allow\"\n} } }";
        assert_eq!(
            parse_jsonc(commented),
            Some(json!({ "permission": { "bash": { "rm *": "deny" } } }))
        );
        assert_eq!(parse_jsonc("{\"a\": [1, /* two */],}"), Some(json!({ "a": [1] })));
        assert_eq!(parse_jsonc("[1, 2]"), None);
        assert_eq!(parse_jsonc("not json"), None);
    }

    #[test]
    fn ask_first_asks_before_all_and_keeps_the_persons_own_rules_after_it() {
        // With no settings of the person's, it asks before every command, edit,
        // and CrowbarOS MCP tool.
        assert_eq!(
            ask_first_permission(&[]),
            json!({
                "bash": { "*": "ask" },
                "edit": { "*": "ask" },
                "crowbar_*": { "*": "ask" },
                "crowbar_make_project": { "*": "ask" },
                "crowbar_set_wait": { "*": "ask" },
                "crowbar_desktop_context": { "*": "allow" },
                "crowbar_read_clipboard": { "*": "allow" },
                "crowbar_read_selection": { "*": "allow" },
                "crowbar_capture_window": { "*": "allow" },
                "crowbar_capture_display": { "*": "allow" },
                "crowbar_capture": { "*": "allow" },
                "crowbar_click": { "*": "allow" },
                "crowbar_double_click": { "*": "allow" },
                "crowbar_drag": { "*": "allow" },
                "crowbar_scroll": { "*": "allow" },
                "crowbar_type": { "*": "allow" },
                "crowbar_key": { "*": "allow" },
                "crowbar_wait": { "*": "allow" },
                "crowbar_zoom": { "*": "allow" },
                "crowbar_read_terminal": { "*": "allow" },
                "crowbar_read_tree": { "*": "allow" },
                "crowbar_list_waits": { "*": "allow" },
                "crowbar_end_wait": { "*": "allow" },
                // Fulcrum asks before any act as root: no second ask here.
                "crowbar_run_as_root": { "*": "allow" },
                "crowbar_run_as_root_in_order": { "*": "allow" }
            })
        );

        // Their refusals and their own allowances still decide what they name.
        let theirs = json!({
            "permission": {
                "bash": { "*": "allow", "git status": "allow", "rm *": "deny" },
                "edit": { "secret/**": "deny" },
                "webfetch": "deny",
                "crowbar_capture_display": "deny"
            }
        });
        let permission = ask_first_permission(&[theirs]);
        assert_eq!(
            permission,
            json!({
                "bash": { "*": "ask", "git status": "allow", "rm *": "deny" },
                "edit": { "*": "ask", "secret/**": "deny" },
                "crowbar_*": { "*": "ask" },
                "crowbar_make_project": { "*": "ask" },
                "crowbar_set_wait": { "*": "ask" },
                "crowbar_desktop_context": { "*": "allow" },
                "crowbar_read_clipboard": { "*": "allow" },
                "crowbar_read_selection": { "*": "allow" },
                "crowbar_capture_window": { "*": "allow" },
                "crowbar_capture_display": { "*": "deny" },
                "crowbar_capture": { "*": "allow" },
                "crowbar_click": { "*": "allow" },
                "crowbar_double_click": { "*": "allow" },
                "crowbar_drag": { "*": "allow" },
                "crowbar_scroll": { "*": "allow" },
                "crowbar_type": { "*": "allow" },
                "crowbar_key": { "*": "allow" },
                "crowbar_wait": { "*": "allow" },
                "crowbar_zoom": { "*": "allow" },
                "crowbar_read_terminal": { "*": "allow" },
                "crowbar_read_tree": { "*": "allow" },
                "crowbar_list_waits": { "*": "allow" },
                "crowbar_end_wait": { "*": "allow" },
                "crowbar_run_as_root": { "*": "allow" },
                "crowbar_run_as_root_in_order": { "*": "allow" }
            })
        );
        // Order is what decides, so it is kept.
        let bash: Vec<&String> = permission["bash"].as_object().unwrap().keys().collect();
        assert_eq!(bash, ["*", "git status", "rm *"]);
        // Concrete CrowbarOS tool keys follow `crowbar_*` so last-match-wins picks them.
        let top_keys: Vec<&String> = permission.as_object().unwrap().keys().collect();
        let star_pos = top_keys.iter().position(|k| k.as_str() == "crowbar_*").unwrap();
        let make_pos = top_keys
            .iter()
            .position(|k| k.as_str() == "crowbar_make_project")
            .unwrap();
        let ctx_pos = top_keys
            .iter()
            .position(|k| k.as_str() == "crowbar_desktop_context")
            .unwrap();
        let clip_pos = top_keys
            .iter()
            .position(|k| k.as_str() == "crowbar_read_clipboard")
            .unwrap();
        let sel_pos = top_keys
            .iter()
            .position(|k| k.as_str() == "crowbar_read_selection")
            .unwrap();
        let cap_win_pos = top_keys
            .iter()
            .position(|k| k.as_str() == "crowbar_capture_window")
            .unwrap();
        let cap_disp_pos = top_keys
            .iter()
            .position(|k| k.as_str() == "crowbar_capture_display")
            .unwrap();
        assert!(
            make_pos > star_pos
                && ctx_pos > star_pos
                && clip_pos > star_pos
                && sel_pos > star_pos
                && cap_win_pos > star_pos
                && cap_disp_pos > star_pos
        );

        // A refusal of everything stays a refusal, where the person put it.
        let deny_all = json!({ "permission": { "bash": { "git *": "allow", "*": "deny" }, "edit": "deny" } });
        let permission = ask_first_permission(&[deny_all]);
        let bash: Vec<(&String, &Value)> = permission["bash"].as_object().unwrap().iter().collect();
        assert_eq!(
            bash,
            [
                (&"git *".to_string(), &json!("allow")),
                (&"*".to_string(), &json!("deny"))
            ]
        );
        assert_eq!(permission["edit"], json!({ "*": "deny" }));

        // A rule for every action is one for commands, edits, and CrowbarOS MCP
        // tools too, where the person put it, and the newer list of rules is
        // read as well.
        let every = json!({ "permission": { "*": "deny", "read": "allow", "bash": { "git status": "allow" } } });
        assert_eq!(
            ask_first_permission(&[every]),
            json!({
                "bash": { "*": "deny", "git status": "allow" },
                "edit": { "*": "deny" },
                "crowbar_*": { "*": "deny" },
                "crowbar_make_project": { "*": "deny" },
                "crowbar_set_wait": { "*": "deny" },
                "crowbar_desktop_context": { "*": "deny" },
                "crowbar_read_clipboard": { "*": "deny" },
                "crowbar_read_selection": { "*": "deny" },
                "crowbar_capture_window": { "*": "deny" },
                "crowbar_capture_display": { "*": "deny" },
                "crowbar_capture": { "*": "deny" },
                "crowbar_click": { "*": "deny" },
                "crowbar_double_click": { "*": "deny" },
                "crowbar_drag": { "*": "deny" },
                "crowbar_scroll": { "*": "deny" },
                "crowbar_type": { "*": "deny" },
                "crowbar_key": { "*": "deny" },
                "crowbar_wait": { "*": "deny" },
                "crowbar_zoom": { "*": "deny" },
                "crowbar_read_terminal": { "*": "deny" },
                "crowbar_read_tree": { "*": "deny" },
                "crowbar_list_waits": { "*": "deny" },
                "crowbar_end_wait": { "*": "deny" },
                "crowbar_run_as_root": { "*": "deny" },
                "crowbar_run_as_root_in_order": { "*": "deny" }
            })
        );
        let listed = json!({ "permissions": [
            { "action": "shell", "resource": "rm *", "effect": "deny" },
            { "action": "edit", "resource": "secret/**", "effect": "deny" },
            { "action": "read", "resource": "*", "effect": "deny" }
        ] });
        assert_eq!(
            ask_first_permission(&[listed]),
            json!({
                "bash": { "*": "ask", "rm *": "deny" },
                "edit": { "*": "ask", "secret/**": "deny" },
                "crowbar_*": { "*": "ask" },
                "crowbar_make_project": { "*": "ask" },
                "crowbar_set_wait": { "*": "ask" },
                "crowbar_desktop_context": { "*": "allow" },
                "crowbar_read_clipboard": { "*": "allow" },
                "crowbar_read_selection": { "*": "allow" },
                "crowbar_capture_window": { "*": "allow" },
                "crowbar_capture_display": { "*": "allow" },
                "crowbar_capture": { "*": "allow" },
                "crowbar_click": { "*": "allow" },
                "crowbar_double_click": { "*": "allow" },
                "crowbar_drag": { "*": "allow" },
                "crowbar_scroll": { "*": "allow" },
                "crowbar_type": { "*": "allow" },
                "crowbar_key": { "*": "allow" },
                "crowbar_wait": { "*": "allow" },
                "crowbar_zoom": { "*": "allow" },
                "crowbar_read_terminal": { "*": "allow" },
                "crowbar_read_tree": { "*": "allow" },
                "crowbar_list_waits": { "*": "allow" },
                "crowbar_end_wait": { "*": "allow" },
                "crowbar_run_as_root": { "*": "allow" },
                "crowbar_run_as_root_in_order": { "*": "allow" }
            })
        );

        // An explicit refusal or ask rule for `crowbar_make_project`,
        // `crowbar_desktop_context`, `crowbar_read_clipboard`, or
        // `crowbar_read_selection` (or a narrower pattern) wins over defaults.
        let deny_make = json!({ "permission": { "crowbar_make_project": "deny" } });
        let perm_deny_make = ask_first_permission(&[deny_make]);
        assert_eq!(perm_deny_make["crowbar_*"], json!({ "*": "ask" }));
        assert_eq!(perm_deny_make["crowbar_make_project"], json!({ "*": "deny" }));
        assert_eq!(perm_deny_make["crowbar_desktop_context"], json!({ "*": "allow" }));
        assert_eq!(perm_deny_make["crowbar_read_clipboard"], json!({ "*": "allow" }));
        assert_eq!(perm_deny_make["crowbar_read_selection"], json!({ "*": "allow" }));

        let ask_ctx = json!({ "permission": { "crowbar_desktop_context": "ask" } });
        assert_eq!(
            ask_first_permission(&[ask_ctx])["crowbar_desktop_context"],
            json!({ "*": "ask" })
        );
        let deny_ctx = json!({ "permission": { "crowbar_desktop_context": "deny" } });
        assert_eq!(
            ask_first_permission(&[deny_ctx])["crowbar_desktop_context"],
            json!({ "*": "deny" })
        );
        let ask_clip = json!({ "permission": { "crowbar_read_clipboard": "ask" } });
        assert_eq!(
            ask_first_permission(&[ask_clip])["crowbar_read_clipboard"],
            json!({ "*": "ask" })
        );
        let deny_sel = json!({ "permission": { "crowbar_read_selection": "deny" } });
        assert_eq!(
            ask_first_permission(&[deny_sel])["crowbar_read_selection"],
            json!({ "*": "deny" })
        );
        let deny_all_crowbar = json!({ "permission": { "crowbar_*": "deny" } });
        let perm_deny_all = ask_first_permission(&[deny_all_crowbar]);
        assert_eq!(perm_deny_all["crowbar_desktop_context"], json!({ "*": "deny" }));
        assert_eq!(perm_deny_all["crowbar_read_clipboard"], json!({ "*": "deny" }));
        assert_eq!(perm_deny_all["crowbar_read_selection"], json!({ "*": "deny" }));

        // Explicit rules placed directly under `agent["crowbar-ask-first"]` in
        // `OPENCODE_CONFIG_CONTENT` or user config survive Lever's defaults
        // for the primary agent without bleeding into Ask first subagents.
        let existing_agent_override = json!({
            "agent": {
                ASK_FIRST_AGENT: {
                    "permission": {
                        "crowbar_desktop_context": "deny",
                        "bash": { "git status": "allow" }
                    }
                }
            }
        })
        .to_string();
        let cfg_with_override: Value =
            serde_json::from_str(&opencode_config_content(Some(&existing_agent_override), &[])).unwrap();
        assert_eq!(
            cfg_with_override["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_desktop_context"],
            json!({ "*": "deny" })
        );
        assert_eq!(
            cfg_with_override["agent"][ASK_FIRST_AGENT]["permission"]["bash"],
            json!({ "*": "ask", "git status": "allow" })
        );
        assert_eq!(
            cfg_with_override["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"]["bash"],
            json!({ "*": "ask" })
        );
        assert_eq!(
            cfg_with_override["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"]["crowbar_desktop_context"],
            json!({ "*": "allow" })
        );
        assert_eq!(
            cfg_with_override["agent"][ASK_FIRST_EXPLORE_SUBAGENT]["permission"]["bash"],
            json!({ "*": "ask" })
        );
        // Re-running `opencode_config_content` on its own output is idempotent.
        let first_pass = opencode_config_content(None, &[]);
        let second_pass = opencode_config_content(Some(&first_pass), &[]);
        let second_cfg: Value = serde_json::from_str(&second_pass).unwrap();
        assert_eq!(
            second_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_desktop_context"],
            json!({ "*": "allow" })
        );
        assert_eq!(
            second_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_make_project"],
            json!({ "*": "ask" })
        );

        let deny_pattern = json!({ "permissions": [
            { "action": "crowbar_make_*", "resource": "*", "effect": "deny" }
        ] });
        assert_eq!(
            ask_first_permission(&[deny_pattern])["crowbar_make_project"],
            json!({ "*": "deny" })
        );

        // An action is a pattern, as OpenCode has it.
        let patterned = json!({
            "permission": { "sh*": { "rm *": "deny" } },
            "permissions": [{ "action": "ed?t", "resource": "secret/**", "effect": "deny" }]
        });
        assert_eq!(
            ask_first_permission(&[patterned]),
            json!({
                "bash": { "*": "ask", "rm *": "deny" },
                "edit": { "*": "ask", "secret/**": "deny" },
                "crowbar_*": { "*": "ask" },
                "crowbar_make_project": { "*": "ask" },
                "crowbar_set_wait": { "*": "ask" },
                "crowbar_desktop_context": { "*": "allow" },
                "crowbar_read_clipboard": { "*": "allow" },
                "crowbar_read_selection": { "*": "allow" },
                "crowbar_capture_window": { "*": "allow" },
                "crowbar_capture_display": { "*": "allow" },
                "crowbar_capture": { "*": "allow" },
                "crowbar_click": { "*": "allow" },
                "crowbar_double_click": { "*": "allow" },
                "crowbar_drag": { "*": "allow" },
                "crowbar_scroll": { "*": "allow" },
                "crowbar_type": { "*": "allow" },
                "crowbar_key": { "*": "allow" },
                "crowbar_wait": { "*": "allow" },
                "crowbar_zoom": { "*": "allow" },
                "crowbar_read_terminal": { "*": "allow" },
                "crowbar_read_tree": { "*": "allow" },
                "crowbar_list_waits": { "*": "allow" },
                "crowbar_end_wait": { "*": "allow" },
                "crowbar_run_as_root": { "*": "allow" },
                "crowbar_run_as_root_in_order": { "*": "allow" }
            })
        );
        // Older names are renamed whole before any pattern is matched: `ba*`
        // names no command, and `write` is an edit.
        let older = json!({
            "permission": { "ba*": { "ls": "allow" }, "write": { "secret/**": "deny" }, "bash": { "rm *": "deny" } }
        });
        assert_eq!(
            ask_first_permission(&[older]),
            json!({
                "bash": { "*": "ask", "rm *": "deny" },
                "edit": { "*": "ask", "secret/**": "deny" },
                "crowbar_*": { "*": "ask" },
                "crowbar_make_project": { "*": "ask" },
                "crowbar_set_wait": { "*": "ask" },
                "crowbar_desktop_context": { "*": "allow" },
                "crowbar_read_clipboard": { "*": "allow" },
                "crowbar_read_selection": { "*": "allow" },
                "crowbar_capture_window": { "*": "allow" },
                "crowbar_capture_display": { "*": "allow" },
                "crowbar_capture": { "*": "allow" },
                "crowbar_click": { "*": "allow" },
                "crowbar_double_click": { "*": "allow" },
                "crowbar_drag": { "*": "allow" },
                "crowbar_scroll": { "*": "allow" },
                "crowbar_type": { "*": "allow" },
                "crowbar_key": { "*": "allow" },
                "crowbar_wait": { "*": "allow" },
                "crowbar_zoom": { "*": "allow" },
                "crowbar_read_terminal": { "*": "allow" },
                "crowbar_read_tree": { "*": "allow" },
                "crowbar_list_waits": { "*": "allow" },
                "crowbar_end_wait": { "*": "allow" },
                "crowbar_run_as_root": { "*": "allow" },
                "crowbar_run_as_root_in_order": { "*": "allow" }
            })
        );
        assert!(matches_wildcard("shell", "*"));
        assert!(matches_wildcard("shell", "s*l"));
        assert!(!matches_wildcard("shell", "sh"));
        assert!(!matches_wildcard("bash", "edit"));

        // Later settings come after earlier ones, a pattern given again where
        // it was given last, and `shell` is `bash` by its newer name.
        let first = json!({ "permission": { "bash": { "rm *": "deny", "ls": "allow" } } });
        let second = json!({ "permission": { "shell": { "rm *": "ask" } } });
        assert_eq!(
            ask_first_permission(&[first, second])["bash"],
            json!({ "*": "ask", "ls": "allow", "rm *": "ask" })
        );
        let order: Vec<String> = ask_first_permission(&[
            json!({ "permission": { "bash": { "rm *": "deny", "ls": "allow" } } }),
            json!({ "permission": { "bash": { "rm *": "deny" } } }),
        ])["bash"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(order, ["*", "ls", "rm *"]);
    }

    #[test]
    fn the_database_watched_is_the_one_opencode_uses() {
        let env = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        let data = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "")];
        assert_eq!(
            database_path(&env(&data)),
            Some(PathBuf::from("/data/opencode/opencode.db"))
        );
        let named = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "profile.db")];
        assert_eq!(
            database_path(&env(&named)),
            Some(PathBuf::from("/data/opencode/profile.db"))
        );
        let absolute = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "/elsewhere/work.db")];
        assert_eq!(
            database_path(&env(&absolute)),
            Some(PathBuf::from("/elsewhere/work.db"))
        );
        assert_eq!(database_path(&env(&[("OPENCODE_DB", ":memory:")])), None);
        // `..` is taken out though the folder it climbs out of is not there.
        let climbing = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "retired/../profile.db")];
        assert_eq!(
            database_path(&env(&climbing)),
            Some(PathBuf::from("/data/opencode/profile.db"))
        );

        let config = HarnessConfig {
            id: "opencode".into(),
            name: "OpenCode".into(),
            program: "opencode".into(),
            args: vec!["acp".into()],
            env: env(&named),
            watch_paths: Vec::new(),
            dialect: None,
        };
        let specs = watch_specs_for(&config);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].dir, PathBuf::from("/data/opencode"));
        assert_eq!(
            specs[0].filenames,
            ["profile.db", "profile.db-wal", "profile.db-journal", "profile.db-shm"]
        );
    }

    #[test]
    fn a_database_that_is_a_link_is_watched_where_it_leads() {
        let root = std::env::temp_dir().join(format!("lever-db-link-{}", sys::random_hex(4)));
        let data = root.join("data").join("opencode");
        let moved = root.join("moved");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&moved).unwrap();
        let watched = |target_exists: bool| {
            let _ = std::fs::remove_file(data.join("opencode.db"));
            let _ = std::fs::remove_file(moved.join("real.db"));
            if target_exists {
                std::fs::write(moved.join("real.db"), "").unwrap();
            }
            std::os::unix::fs::symlink(moved.join("real.db"), data.join("opencode.db")).unwrap();
            let config = HarnessConfig {
                id: "opencode".into(),
                name: "OpenCode".into(),
                program: "opencode".into(),
                args: vec!["acp".into()],
                env: vec![
                    ("XDG_DATA_HOME".into(), root.join("data").to_string_lossy().into_owned()),
                    ("OPENCODE_DB".into(), String::new()),
                ],
                watch_paths: Vec::new(),
                dialect: None,
            };
            watch_specs_for(&config)
        };
        let target_dir = std::fs::canonicalize(&moved).unwrap();
        // The file it leads to is there, and when it is not yet: SQLite
        // makes it, and its sidecars, where the link leads.
        for target_exists in [true, false] {
            let specs = watched(target_exists);
            assert!(specs.iter().any(|spec| spec.dir == data), "{specs:?}");
            let target = specs
                .iter()
                .find(|spec| spec.dir == target_dir)
                .unwrap_or_else(|| panic!("the target is not watched: {specs:?}"));
            assert_eq!(
                target.filenames,
                ["real.db", "real.db-wal", "real.db-journal", "real.db-shm"]
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_database_link_is_followed_as_the_system_follows_it() {
        let root = std::env::temp_dir().join(format!("lever-db-links-{}", sys::random_hex(4)));
        let real = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(root.file_name().unwrap());
        let watched_dirs = |data_home: &Path| -> Vec<(PathBuf, Vec<String>)> {
            let config = HarnessConfig {
                id: "opencode".into(),
                name: "OpenCode".into(),
                program: "opencode".into(),
                args: vec!["acp".into()],
                env: vec![
                    ("XDG_DATA_HOME".into(), data_home.to_string_lossy().into_owned()),
                    ("OPENCODE_DB".into(), String::new()),
                ],
                watch_paths: Vec::new(),
                dialect: None,
            };
            watch_specs_for(&config)
                .into_iter()
                .map(|spec| (spec.dir, spec.filenames))
                .collect()
        };

        // The data folder is a link, and the database a relative link out of
        // it to a file not made yet: `..` is taken from where the link
        // really is.
        std::fs::create_dir_all(root.join("disk/oc")).unwrap();
        std::fs::create_dir_all(root.join("disk/shared")).unwrap();
        std::fs::create_dir_all(root.join("home/share")).unwrap();
        std::os::unix::fs::symlink(root.join("disk/oc"), root.join("home/share/opencode")).unwrap();
        std::os::unix::fs::symlink("../shared/real.db", root.join("disk/oc/opencode.db")).unwrap();
        let specs = watched_dirs(&root.join("home/share"));
        assert!(
            specs
                .iter()
                .any(|(dir, names)| *dir == real.join("disk/shared") && names[0] == "real.db"),
            "{specs:?}"
        );

        // A link to a link to a file not made yet is followed to the end.
        std::fs::create_dir_all(root.join("chain/opencode")).unwrap();
        std::fs::create_dir_all(root.join("chain/middle")).unwrap();
        std::fs::create_dir_all(root.join("chain/end")).unwrap();
        std::os::unix::fs::symlink(root.join("chain/end/last.db"), root.join("chain/middle/next.db")).unwrap();
        std::os::unix::fs::symlink(
            root.join("chain/middle/next.db"),
            root.join("chain/opencode/opencode.db"),
        )
        .unwrap();
        let specs = watched_dirs(&root.join("chain"));
        assert!(
            specs
                .iter()
                .any(|(dir, names)| *dir == real.join("chain/end") && names[0] == "last.db"),
            "{specs:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_persons_settings_are_read_where_opencode_reads_them() {
        let dir = std::env::temp_dir().join(format!("lever-opencode-{}", std::process::id()));
        let config = dir.join("xdg/opencode");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("opencode.json"), r#"{"permission":{"bash":{"a":"deny"}}}"#).unwrap();
        std::fs::write(
            config.join("opencode.jsonc"),
            "{ // c\n \"permission\": {\"bash\": {\"b\": \"deny\"}} }",
        )
        .unwrap();
        let named = dir.join("named.json");
        std::fs::write(&named, r#"{"permission":{"bash":{"c":"deny"}}}"#).unwrap();
        let env = vec![
            ("XDG_CONFIG_HOME".to_string(), dir.join("xdg").display().to_string()),
            ("OPENCODE_CONFIG".to_string(), named.display().to_string()),
            ("OPENCODE_CONFIG_DIR".to_string(), String::new()),
        ];
        let documents = person_settings(&env, Some(r#"{"permission":{"bash":{"d":"deny"}}}"#));
        assert_eq!(
            ask_first_permission(&documents)["bash"],
            json!({ "*": "ask", "a": "deny", "b": "deny", "c": "deny", "d": "deny" })
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_opencode_cli_session_export_json() {
        let top = parse_cli_session_export(
            r#"{"info":{"id":"ses_1","title":"Fix bug","time":{"created":1795756613112}},"messages":[{"role":"user"}]}"#,
        )
        .unwrap();
        assert_eq!(
            top,
            ExportSummary {
                has_parent: false,
                has_messages: true,
                archived: false,
                title: Some("Fix bug".into()),
                created_secs: Some(1_795_756_613),
            }
        );
        let child =
            parse_cli_session_export(r#"{"info":{"id":"ses_child","parentID":"ses_1"},"messages":[{"role":"user"}]}"#)
                .unwrap();
        assert_eq!(
            child,
            ExportSummary {
                has_parent: true,
                has_messages: true,
                archived: false,
                title: None,
                created_secs: None,
            }
        );
        let empty = parse_cli_session_export(r#"{"info":{"id":"ses_empty"},"messages":[]}"#).unwrap();
        assert_eq!(
            empty,
            ExportSummary {
                has_parent: false,
                has_messages: false,
                archived: false,
                title: None,
                created_secs: None,
            }
        );
        let archived =
            parse_cli_session_export(r#"{"info":{"id":"ses_a","time":{"archived":1795756614000}},"messages":[{}]}"#)
                .unwrap();
        assert!(archived.archived);
    }

    /// A stand-in for `opencode session export`, answering from
    /// files in its directory and logging each call.
    struct FakeOpenCode {
        dir: PathBuf,
    }

    impl FakeOpenCode {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("lever-fake-opencode-{}", sys::random_hex(6)));
            std::fs::create_dir_all(&dir).unwrap();
            let script = dir.join("opencode");
            std::fs::write(
                &script,
                "#!/bin/sh\n\
                 d=\"$FAKE_OPENCODE_DIR\"\n\
                 echo \"$2 $4\" >> \"$d/calls\"\n\
                 case \"$2\" in\n\
                 export) [ -f \"$d/hang-$4\" ] && exec sleep 30; [ -f \"$d/export-$4.json\" ] || exit 1; cat \"$d/export-$4.json\" ;;\n\
                 esac\n",
            )
            .unwrap();
            std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            Self { dir }
        }

        fn discoverer(&self, timeout: Duration) -> OpenCodeSessionDiscoverer {
            let config = HarnessConfig {
                id: "opencode".into(),
                name: "OpenCode".into(),
                program: self.dir.join("opencode").to_string_lossy().into_owned(),
                args: vec!["acp".into()],
                env: vec![
                    ("FAKE_OPENCODE_DIR".into(), self.dir.to_string_lossy().into_owned()),
                    (
                        "XDG_DATA_HOME".into(),
                        self.dir.join("data").to_string_lossy().into_owned(),
                    ),
                ],
                watch_paths: Vec::new(),
                dialect: None,
            };
            struct NoopLister;
            impl SessionDiscoverer for NoopLister {
                fn watch_specs(&self) -> Vec<WatchSpec> {
                    Vec::new()
                }
                fn has_store_data(&self) -> bool {
                    false
                }
                fn list_sessions(&self) -> Result<Listing, String> {
                    Ok(Listing::default())
                }
            }
            let watch_specs = watch_specs_for(&config);
            OpenCodeSessionDiscoverer::with_cli_timeout(config, watch_specs, Box::new(NoopLister), timeout)
        }

        fn write(&self, name: &str, content: &str) {
            std::fs::write(self.dir.join(name), content).unwrap();
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn session(&self, id: &str, stamp: &str) -> ExternalSession {
            ExternalSession {
                harness_session_id: id.into(),
                cwd: self.dir.to_string_lossy().into_owned(),
                title: None,
                created: None,
                updated: crate::discovery::parse_rfc3339_unix(stamp),
                stamp: Some(stamp.into()),
                is_subagent: false,
            }
        }
    }

    impl Drop for FakeOpenCode {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn by_id(sessions: &[ExternalSession]) -> HashMap<&str, bool> {
        sessions
            .iter()
            .map(|s| (s.harness_session_id.as_str(), s.is_subagent))
            .collect()
    }

    #[test]
    fn only_positive_evidence_makes_a_session_a_thread_or_a_subagent() {
        let fake = FakeOpenCode::new();
        fake.write(
            "export-ses_root.json",
            r#"{"info":{"id":"ses_root","title":"Fix bug"},"messages":[{}]}"#,
        );
        fake.write("export-ses_empty.json", r#"{"info":{"id":"ses_empty"},"messages":[]}"#);
        // Renamed by hand before its first message: a title and a later
        // `updated`, and still nothing in it.
        fake.write(
            "export-ses_renamed.json",
            r#"{"info":{"id":"ses_renamed","title":"Named"},"messages":[]}"#,
        );
        fake.write(
            "export-ses_child.json",
            r#"{"info":{"id":"ses_child","parentID":"ses_root"},"messages":[{}]}"#,
        );
        fake.write(
            "export-ses_archived.json",
            r#"{"info":{"id":"ses_archived","time":{"archived":4000}},"messages":[{}]}"#,
        );
        let discoverer = fake.discoverer(Duration::from_secs(10));
        let ids = [
            "ses_root",
            "ses_empty",
            "ses_renamed",
            "ses_child",
            "ses_archived",
            "ses_unknown",
            "ses_known",
        ];
        let first = "2026-01-01T00:00:00.100Z";
        let sessions = |stamp: &str| ids.iter().map(|id| fake.session(id, stamp)).collect::<Vec<_>>();
        let mut known = KnownSessions {
            owned: ["ses_known".to_string()].into(),
            ..KnownSessions::default()
        };

        let found = discoverer.classify_sessions(sessions(first), &known);
        assert!(found.changed_after);
        let kept_ids = by_id(&found.sessions);
        assert_eq!(kept_ids.get("ses_root"), Some(&false));
        let root = found
            .sessions
            .iter()
            .find(|s| s.harness_session_id == "ses_root")
            .unwrap();
        assert_eq!(
            root.title.as_deref(),
            Some("Fix bug"),
            "the export's title fills a missing one"
        );
        assert_eq!(kept_ids.get("ses_child"), Some(&true));
        assert_eq!(
            kept_ids.get("ses_known"),
            Some(&false),
            "a session Lever knows is not exported"
        );
        assert!(!kept_ids.contains_key("ses_empty"));
        assert!(!kept_ids.contains_key("ses_renamed"), "a rename is not a message");
        assert!(!kept_ids.contains_key("ses_archived"));
        // Its export failed: neither a thread nor a subagent.
        assert!(!kept_ids.contains_key("ses_unknown"));
        assert!(!fake.calls().iter().any(|c| c.ends_with("ses_known")));
        let mut quiet: Vec<_> = found.quiet.iter().map(|(sid, _)| sid.as_str()).collect();
        quiet.sort_unstable();
        assert_eq!(quiet, ["ses_archived", "ses_empty", "ses_renamed"]);

        // Lever keeps what was quiet; a failed export waits before it is
        // tried again.
        known.quiet = found.quiet.into_iter().collect();
        known.owned.extend(["ses_root".to_string()]);
        known.ignored.extend(["ses_child".to_string()]);
        let calls_before = fake.calls().len();
        let again = discoverer.classify_sessions(sessions(first), &known);
        assert!(fake.calls()[calls_before..].is_empty(), "{:?}", fake.calls());
        assert!(!again.changed_after, "nothing was exported");
        let again_ids = by_id(&again.sessions);
        for quiet in ["ses_empty", "ses_archived", "ses_renamed"] {
            assert!(!again_ids.contains_key(quiet), "{quiet} was handed on as a thread");
        }
        assert!(again.retry_at.is_some(), "the failed export's retry is asked for");

        // Its first message comes within the same second: a new stamp all the
        // same, so it is looked at again.
        fake.write(
            "export-ses_empty.json",
            r#"{"info":{"id":"ses_empty"},"messages":[{}]}"#,
        );
        let found = discoverer.classify_sessions(sessions("2026-01-01T00:00:00.500Z"), &known);
        assert_eq!(by_id(&found.sessions).get("ses_empty"), Some(&false));
    }

    #[test]
    fn a_classification_command_that_hangs_is_ended_and_tried_again_later() {
        let fake = FakeOpenCode::new();
        fake.write("export-ses_slow.json", r#"{"info":{"id":"ses_slow"},"messages":[{}]}"#);
        fake.write("hang-ses_slow", "");
        let discoverer = fake.discoverer(Duration::from_millis(300));
        let session = || vec![fake.session("ses_slow", "2026-01-01T00:00:01Z")];
        let started = Instant::now();
        let found = discoverer.classify_sessions(session(), &KnownSessions::default());
        assert!(found.sessions.is_empty());
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );

        std::fs::remove_file(fake.dir.join("hang-ses_slow")).unwrap();
        // Not straight away: it waits before it is tried again.
        let found = discoverer.classify_sessions(session(), &KnownSessions::default());
        assert!(found.sessions.is_empty() && !found.changed_after);
        assert!(found.retry_at.is_some());
        // Once the harness has changed it, it is tried at once.
        let changed = vec![fake.session("ses_slow", "2026-01-01T00:00:02Z")];
        let found = discoverer.classify_sessions(changed, &KnownSessions::default());
        assert_eq!(by_id(&found.sessions).get("ses_slow"), Some(&false));
    }

    #[test]
    fn a_session_the_harness_changed_starts_its_failures_again() {
        let fake = FakeOpenCode::new();
        let discoverer = fake.discoverer(Duration::from_secs(5));
        // No export answers for it.
        let found = discoverer.classify_sessions(
            vec![fake.session("ses_bad", "2026-01-01T00:00:01Z")],
            &KnownSessions::default(),
        );
        assert!(found.sessions.is_empty());
        discoverer.failures().get_mut("ses_bad").unwrap().retry = Instant::now();
        discoverer.classify_sessions(
            vec![fake.session("ses_bad", "2026-01-01T00:00:01Z")],
            &KnownSessions::default(),
        );
        assert_eq!(discoverer.failures()["ses_bad"].count, 2);
        discoverer.classify_sessions(
            vec![fake.session("ses_bad", "2026-01-01T00:00:02Z")],
            &KnownSessions::default(),
        );
        assert_eq!(discoverer.failures()["ses_bad"].count, 1, "its wait is short again");
    }

    #[test]
    fn the_newest_session_is_classified_first_and_the_rest_wait_for_the_next_pass() {
        let fake = FakeOpenCode::new();
        for id in ["ses_old", "ses_new"] {
            fake.write(
                &format!("export-{id}.json"),
                &format!(r#"{{"info":{{"id":"{id}"}},"messages":[{{}}]}}"#),
            );
        }
        // The old one's export would take far longer than the pass has.
        fake.write("hang-ses_old", "");
        let discoverer = fake.discoverer(Duration::from_secs(10));
        let sessions = vec![
            fake.session("ses_old", "2026-01-01T00:00:01Z"),
            fake.session("ses_new", "2026-01-02T00:00:01Z"),
            fake.session("ses_older", "2025-01-01T00:00:01Z"),
        ];
        let started = Instant::now();
        let found = discoverer.classify_sessions(sessions, &KnownSessions::default());
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "took {:?}",
            started.elapsed()
        );
        assert_eq!(by_id(&found.sessions).get("ses_new"), Some(&false));
        assert_eq!(fake.calls().first().map(String::as_str), Some("export ses_new"));
        assert!(found.more, "what is left waits for the next pass");
        assert!(!fake.calls().iter().any(|c| c.ends_with("ses_older")));
        assert!(
            discoverer.failures().get("ses_old").is_none(),
            "running out of the pass's time is no failure"
        );
    }

    #[test]
    fn opencode_config_injects_crowbar_mcp_with_codemode_disabled_and_preserves_other_servers() {
        let spec = McpServerSpec::crowbar(
            PathBuf::from("/usr/local/bin/crowbar-lever"),
            Path::new("/tmp/tools.sock"),
            "secret-auth",
            "",
        );
        let existing = r#"{"mcp":{"other":{"type":"local","command":["foo"]}}}"#;
        let out: Value = serde_json::from_str(&opencode_config_content_with_mcp(Some(existing), &[], Some(&spec)))
            .expect("valid JSON");
        assert_eq!(out["mcp"]["other"]["command"], json!(["foo"]));
        let crowbar = &out["mcp"]["crowbar"];
        assert_eq!(crowbar["type"], "local");
        assert_eq!(
            crowbar["command"],
            json!(["/usr/local/bin/crowbar-lever", "mcp-bridge"])
        );
        assert_eq!(crowbar["codemode"], false);
        assert_eq!(crowbar["timeout"], OPENCODE_MCP_TIMEOUT_MS);
        assert_eq!(crowbar["environment"]["CROWBAR_MCP_SOCKET"], "/tmp/tools.sock");
        assert_eq!(crowbar["environment"]["CROWBAR_MCP_AUTH"], "secret-auth");
        assert_eq!(
            crowbar["environment"]["CROWBAR_MCP_META_SESSION_KEY"],
            "ai.opencode/sessionID"
        );
        assert!(
            crowbar["environment"].get("CROWBAR_MCP_SESSION").is_none(),
            "empty per-session token should be omitted on shared OpenCode server"
        );
    }

    #[test]
    fn opencode_ask_first_allows_readonly_and_root_os_actions_and_asks_for_non_root_mutating_ones() {
        let spec = McpServerSpec::crowbar(
            PathBuf::from("/usr/local/bin/crowbar-lever"),
            Path::new("/tmp/tools.sock"),
            "secret-auth",
            "",
        )
        .with_action_permissions(vec![
            // 1. Read-only, no root.
            crate::actions::ActionPermission {
                tool_name: "appearance_get".to_string(),
                mutates: false,
                needs_root: false,
            },
            // 2. Non-root mutating.
            crate::actions::ActionPermission {
                tool_name: "appearance_set".to_string(),
                mutates: true,
                needs_root: false,
            },
            // 3. Read-only needing root (root helper runs with no ask).
            crate::actions::ActionPermission {
                tool_name: "snapshots_list".to_string(),
                mutates: false,
                needs_root: true,
            },
            // 4. Mutating needing root (Fulcrum draws the single ask via root helper).
            crate::actions::ActionPermission {
                tool_name: "software_install".to_string(),
                mutates: true,
                needs_root: true,
            },
        ]);
        let first_pass = opencode_config_content_with_mcp(None, &[], Some(&spec));
        let out: Value = serde_json::from_str(&first_pass).expect("valid JSON");
        let perm = &out["agent"][ASK_FIRST_AGENT]["permission"];
        assert_eq!(perm["crowbar_appearance_get"], json!({ "*": "allow" }));
        assert_eq!(perm["crowbar_appearance_set"], json!({ "*": "ask" }));
        assert_eq!(perm["crowbar_snapshots_list"], json!({ "*": "allow" }));
        assert_eq!(perm["crowbar_software_install"], json!({ "*": "allow" }));

        // Concrete action keys follow `crowbar_*` so last-match-wins picks them.
        let top_keys: Vec<&String> = perm.as_object().unwrap().keys().collect();
        let star_pos = top_keys.iter().position(|k| k.as_str() == "crowbar_*").unwrap();
        for tool in [
            "crowbar_appearance_get",
            "crowbar_appearance_set",
            "crowbar_snapshots_list",
            "crowbar_software_install",
        ] {
            let pos = top_keys.iter().position(|k| k.as_str() == tool).unwrap();
            assert!(pos > star_pos, "{tool} must follow crowbar_*");
        }

        let sub_perm = &out["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"];
        assert_eq!(sub_perm["crowbar_appearance_get"], json!({ "*": "allow" }));
        assert_eq!(sub_perm["crowbar_appearance_set"], json!({ "*": "ask" }));
        assert_eq!(sub_perm["crowbar_snapshots_list"], json!({ "*": "allow" }));
        assert_eq!(sub_perm["crowbar_software_install"], json!({ "*": "allow" }));

        // Re-running config generation on its own output stays idempotent.
        let second_pass = opencode_config_content_with_mcp(Some(&first_pass), &[], Some(&spec));
        let out_second: Value = serde_json::from_str(&second_pass).expect("valid JSON");
        assert_eq!(out_second["agent"][ASK_FIRST_AGENT]["permission"], *perm);

        // Person's explicit rules override default allows on read-only and root
        // actions, while non-root mutating actions stay `ask` under blanket allow
        // and `deny` under explicit deny.
        let person = [json!({
            "permission": {
                "crowbar_appearance_get": "deny",
                "crowbar_appearance_set": "allow",
                "crowbar_snapshots_list": "ask",
                "crowbar_software_install": "deny"
            }
        })];
        let out_override: Value =
            serde_json::from_str(&opencode_config_content_with_mcp(None, &person, Some(&spec))).expect("valid JSON");
        let p_override = &out_override["agent"][ASK_FIRST_AGENT]["permission"];
        assert_eq!(p_override["crowbar_appearance_get"], json!({ "*": "deny" }));
        assert_eq!(p_override["crowbar_appearance_set"], json!({ "*": "ask" }));
        assert_eq!(p_override["crowbar_snapshots_list"], json!({ "*": "ask" }));
        assert_eq!(p_override["crowbar_software_install"], json!({ "*": "deny" }));

        // Wildcard `crowbar_*` deny and per-agent overrides apply as expected.
        let person_wildcard = [json!({
            "permission": { "crowbar_*": "deny" },
            "agent": {
                ASK_FIRST_AGENT: {
                    "permission": {
                        "crowbar_software_install": "ask"
                    }
                }
            }
        })];
        let out_wild: Value =
            serde_json::from_str(&opencode_config_content_with_mcp(None, &person_wildcard, Some(&spec)))
                .expect("valid JSON");
        assert_eq!(
            out_wild["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_snapshots_list"],
            json!({ "*": "deny" })
        );
        assert_eq!(
            out_wild["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_software_install"],
            json!({ "*": "ask" })
        );
        assert_eq!(
            out_wild["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"]["crowbar_software_install"],
            json!({ "*": "deny" })
        );
    }

    #[test]
    fn build_discovery_env_strips_crowbar_thread_id() {
        let config = HarnessConfig {
            id: "opencode".into(),
            name: "OpenCode".into(),
            program: "opencode".into(),
            args: vec!["acp".into()],
            env: vec![
                ("KEEP".into(), "1".into()),
                (crate::actions::ENV_THREAD_ID.into(), "t-stale".into()),
                ("PWD".into(), "/tmp".into()),
            ],
            watch_paths: Vec::new(),
            dialect: None,
        };
        let (env_set, env_remove) = build_discovery_env(&config);
        assert!(env_set.iter().any(|(k, v)| k == "KEEP" && v == "1"));
        assert!(!env_set.iter().any(|(k, _)| k == crate::actions::ENV_THREAD_ID));
        assert!(env_remove.contains(&crate::actions::ENV_THREAD_ID));
        assert!(env_remove.contains(&"PWD"));
    }
}
