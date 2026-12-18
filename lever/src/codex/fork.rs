use super::{discovery, required};
use crate::harness::NativeFork;
use serde_json::{Value, json};

pub(super) fn verified_boundary<'a>(fork: &NativeFork, turns: &'a [Value]) -> Option<&'a str> {
    let prefix = turns.get(..fork.turns.len())?;
    for (saved, turn) in fork.turns.iter().zip(prefix) {
        let [question, reply] = turn["items"].as_array()?.as_slice() else {
            return None;
        };
        let [part] = question["content"].as_array()?.as_slice() else {
            return None;
        };
        let id = turn["id"].as_str()?;
        if id.trim().is_empty()
            || discovery::turn_reference(id) != saved.reference
            || turn["status"] != "completed"
            || question["type"] != "userMessage"
            || part["type"] != "text"
            || part["text"] != saved.message
            || reply["type"] != "agentMessage"
            || reply["text"] != saved.answer
        {
            return None;
        }
    }
    prefix.last()?["id"].as_str()
}

fn independent(row: &Value, cwd: &str) -> bool {
    row["cwd"] == cwd
        && row["parentThreadId"].is_null()
        && row["attachedToThreadId"].is_null()
        && row["ephemeral"] == false
        && matches!(row["source"].as_str(), Some("appServer" | "cli" | "vscode"))
}

pub(super) fn history_query(fork: &NativeFork, cwd: &str, result: &Value) -> Option<Value> {
    result["data"]
        .as_array()?
        .iter()
        .any(|row| row["id"] == fork.session && independent(row, cwd))
        .then(|| {
            json!({"threadId":fork.session, "sortDirection":"asc", "itemsView":"full",
            "limit":fork.turns.len(), "cursor":null})
        })
}

pub(super) fn discard_id<'a>(fork: &NativeFork, result: &'a Value) -> Option<&'a str> {
    let thread = &result["thread"];
    let sid = required(thread, "id").ok()?;
    (sid != fork.session && thread["forkedFromId"] == fork.session).then_some(sid)
}

pub(super) fn verify<'a>(fork: &NativeFork, cwd: &str, result: &'a Value) -> Result<&'a str, String> {
    let thread = &result["thread"];
    let sid = required(thread, "id")?;
    if sid == fork.session
        || thread["forkedFromId"] != fork.session
        || !independent(thread, cwd)
        || !thread["turns"]
            .as_array()
            .is_some_and(|turns| turns.len() == fork.turns.len() && verified_boundary(fork, turns).is_some())
    {
        return Err("Codex did not return an independent fork at the chosen reply. No message was sent.".into());
    }
    Ok(sid)
}
