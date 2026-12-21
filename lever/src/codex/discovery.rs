use super::setup::Probe;
use crate::discovery::{Listing, SessionDiscoverer, spec_has_data, watch_specs_from_paths};
use crate::harness::{ExternalSession, HarnessConfig, ImportedAct, ImportedSubagent, ImportedTurn, SessionHistory};
use crate::keyring::Keyring;
use crowbar_fs::dir_watcher::Target;
use crowbar_protocol::lever::CODEX_HOME_ENV;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(crate) fn discoverer(
    config: &HarnessConfig,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    Some(Box::new(CodexDiscovery {
        config: config.clone(),
        keyring,
        sensitive_env,
    }))
}

struct CodexDiscovery {
    config: HarnessConfig,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    data: Vec<T>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedThread {
    id: String,
    source: Value,
    originator: Option<String>,
    parent_thread_id: Option<String>,
    attached_to_thread_id: Option<String>,
    #[serde(default)]
    ephemeral: bool,
    cwd: String,
    name: Option<String>,
    preview: Option<String>,
    created_at: Option<i64>,
    updated_at: Option<i64>,
}

impl ListedThread {
    fn external(self, continuation_key: &str) -> Option<ExternalSession> {
        let terminal =
            self.source == "cli" || (self.source == "vscode" && self.originator.as_deref() == Some("codex-tui"));
        if !terminal
            || self.parent_thread_id.is_some()
            || self.attached_to_thread_id.is_some()
            || self.ephemeral
            || self.id.is_empty()
            || !self.cwd.starts_with('/')
        {
            return None;
        }
        let title = self.name.or(self.preview).and_then(|s| {
            let title = s.lines().next()?.trim();
            (!title.is_empty()).then(|| title.chars().take(100).collect())
        });
        Some(ExternalSession {
            relocated_from: Vec::new(),
            continuation_key: Some(continuation_key.to_string()),
            harness_session_id: self.id,
            cwd: self.cwd,
            title,
            created: self.created_at,
            updated: self.updated_at,
            stamp: self.updated_at.map(|t| t.to_string()),
            is_subagent: false,
        })
    }
}

impl SessionDiscoverer for CodexDiscovery {
    fn watch_specs(&self) -> Vec<Target> {
        let mut targets = watch_specs_from_paths(&self.config.watch_paths);
        if let Some((_, path)) = self.config.env.iter().find(|(key, _)| key == CODEX_HOME_ENV) {
            let dir = PathBuf::from(path);
            targets.push(Target {
                dir: dir.join("sessions"),
                filenames: Vec::new(),
            });
            targets.push(Target {
                dir,
                filenames: vec!["session_index.jsonl".into(), "history.jsonl".into(), "auth.json".into()],
            });
        }
        targets
    }

    fn has_store_data(&self) -> bool {
        self.watch_specs().iter().any(spec_has_data)
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        let mut config = self.config.clone();
        if !self.sensitive_env.is_empty() {
            let keys = self
                .keyring
                .as_ref()
                .ok_or("Keyring unavailable.")?
                .read_env(&config.id, &self.sensitive_env)
                .map_err(|_| "Could not unlock the instance.")?;
            for (key, value) in keys {
                config.env.retain(|(name, _)| *name != key);
                config.env.push((key, value.as_str().to_owned()));
            }
        }
        let mut probe =
            Probe::start(&config, Duration::from_secs(15)).map_err(|_| "Could not start Codex discovery.")?;
        let account = probe.account().map_err(|_| "Could not check the Codex account.")?;
        if !account.authenticated() {
            return Ok(Listing::default());
        }
        let store = super::setup::configured_store(&config).map_err(|e| e.to_string())?;
        let key = account.continuation_key(&store);
        let mut listing = Listing::default();
        let mut cursor = None;
        let mut seen = HashSet::new();
        let mut cursors = HashSet::new();
        loop {
            let result = probe
                .request(
                    "thread/list",
                    json!({
                        "sourceKinds":["cli","vscode"], "modelProviders":[], "currentAccountOnly":true,
                        "archived":false, "limit":100, "cursor":cursor
                    }),
                )
                .map_err(|_| "Could not list Codex sessions.")?;
            let page: Page<ListedThread> = serde_json::from_value(result).map_err(|_| "Invalid Codex session list.")?;
            listing.sessions.extend(
                page.data
                    .into_iter()
                    .filter_map(|thread| thread.external(&key))
                    .filter(|s| seen.insert(s.harness_session_id.clone())),
            );
            let Some(next) = page.next_cursor else {
                return Ok(listing);
            };
            if next.is_empty() || !cursors.insert(next.clone()) {
                return Err("Invalid Codex pagination cursor.".into());
            }
            cursor = Some(next);
        }
    }
}

#[derive(Deserialize)]
struct Turn {
    id: Option<String>,
    items: Vec<Item>,
    status: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Item {
    UserMessage {
        content: Vec<Value>,
    },
    AgentMessage {
        text: String,
    },
    Plan {
        text: String,
    },
    CommandExecution {
        id: String,
        status: String,
    },
    FileChange {
        id: String,
        status: String,
    },
    McpToolCall {
        id: String,
        status: String,
        tool: String,
    },
    DynamicToolCall {
        id: String,
        status: String,
        tool: String,
    },
    WebSearch {
        id: String,
    },
    SubAgentActivity {
        #[serde(rename = "agentThreadId")]
        agent_thread_id: String,
        kind: Value,
    },
    #[serde(other)]
    Other,
}

pub(super) fn turn_reference(id: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

fn join_text(buffer: &mut String, text: &str) {
    if !buffer.is_empty() {
        buffer.push('\n');
    }
    buffer.push_str(text);
}

impl Turn {
    fn imported(self) -> Option<ImportedTurn> {
        let mut turn = ImportedTurn {
            reference: self.id.as_deref().map(turn_reference),
            in_progress: self.status == "inProgress",
            message: String::new(),
            answer: String::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            subagents: Vec::new(),
            origin: None,
        };
        for item in self.items {
            let (id, kind, title, status) = match item {
                Item::UserMessage { content } => {
                    for part in content {
                        match part["type"].as_str() {
                            Some("text") => {
                                if let Some(text) = part["text"].as_str() {
                                    join_text(&mut turn.message, text);
                                }
                            }
                            Some("image" | "localImage") => join_text(&mut turn.message, "[Image]"),
                            Some("audio" | "localAudio") => join_text(&mut turn.message, "[Audio]"),
                            _ => {}
                        }
                    }
                    continue;
                }
                Item::AgentMessage { text } => {
                    join_text(&mut turn.answer, &text);
                    continue;
                }
                Item::Plan { text } => {
                    turn.notes.push(("{}".into(), text));
                    continue;
                }
                Item::SubAgentActivity { agent_thread_id, kind } => {
                    if !turn.subagents.iter().any(|s| s.harness_session_id == agent_thread_id) {
                        turn.subagents.push(ImportedSubagent {
                            harness_session_id: agent_thread_id,
                            title: "Codex subagent".into(),
                            state: if kind == "failed" { "failed" } else { "done" }.into(),
                            error: None,
                            prompt: None,
                            ..ImportedSubagent::default()
                        });
                    }
                    continue;
                }
                Item::CommandExecution { id, status } => (id, "execute", "Run a command".into(), status),
                Item::FileChange { id, status } => (id, "edit", "Edit files".into(), status),
                Item::McpToolCall { id, status, tool } | Item::DynamicToolCall { id, status, tool } => {
                    (id, "other", tool, status)
                }
                Item::WebSearch { id } => (id, "search", "Search the web".into(), "completed".into()),
                Item::Other => continue,
            };
            turn.acts.push(ImportedAct {
                harness_call_id: id,
                kind: kind.into(),
                title,
                state: match status.as_str() {
                    "completed" => "done",
                    "declined" => "denied",
                    _ => "failed",
                }
                .into(),
                detail: None,
                at: Some(turn.answer.len() as u64),
            });
        }
        if turn.message.is_empty()
            && turn.answer.is_empty()
            && turn.acts.is_empty()
            && turn.subagents.is_empty()
            && turn.notes.is_empty()
        {
            return None;
        }
        if self.status != "completed" {
            let text = match self.status.as_str() {
                "inProgress" => "Codex was still working when Lever read this turn.",
                "interrupted" => "Codex stopped this turn.",
                _ => "Codex did not complete this turn.",
            };
            turn.notes.push(("{}".into(), text.into()));
        }
        Some(turn)
    }
}

pub(super) fn append_history(history: &mut SessionHistory, result: &Value) -> Result<Option<String>, String> {
    let page: Page<Turn> = Page::deserialize(result).map_err(|_| "Invalid Codex history page.")?;
    history.turns.extend(page.data.into_iter().filter_map(Turn::imported));
    Ok(page.next_cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_preserves_chronology_without_importing_tool_input_or_output() {
        let mut history = SessionHistory::default();
        let first = json!({"nextCursor":"cursor","data":[{"status":"completed","items":[
            {"type":"userMessage","content":[{"type":"text","text":"Read"}]},
            {"type":"agentMessage","text":"Checking"},
            {"type":"commandExecution","id":"act","command":"private-input","aggregatedOutput":"private-output","status":"completed"},
            {"type":"agentMessage","text":"Done"},
            {"type":"unsupportedItem","value":"private-output"}
        ]}]});
        assert_eq!(append_history(&mut history, &first).unwrap().as_deref(), Some("cursor"));
        let second = json!({"nextCursor":null,"data":[{"status":"interrupted","items":[
            {"type":"userMessage","content":[{"type":"text","text":"Next"}]}
        ]}]});
        assert_eq!(append_history(&mut history, &second).unwrap(), None);
        assert_eq!(history.turns.len(), 2);
        assert_eq!(history.turns[0].message, "Read");
        assert_eq!(history.turns[0].answer, "Checking\nDone");
        assert_eq!(history.turns[0].acts[0].at, Some(8));
        assert_eq!(history.turns[1].message, "Next");
        assert!(!history.turns[1].notes.is_empty());
        assert!(!format!("{history:?}").contains("private"));
        assert!(append_history(&mut history, &json!({"data":[null]})).is_err());
    }
}
