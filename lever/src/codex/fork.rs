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

fn parse_uuid_hex(raw: &str) -> Option<[u8; 32]> {
    let s = raw.trim();
    let body = if s
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("urn:uuid:"))
    {
        &s[9..]
    } else if let Some(inner) = s.strip_prefix('{').and_then(|rest| rest.strip_suffix('}')) {
        inner
    } else {
        s
    };
    let bytes = body.as_bytes();
    let mut hex = [0u8; 32];
    match bytes.len() {
        32 => {
            for (dst, &b) in hex.iter_mut().zip(bytes) {
                if !b.is_ascii_hexdigit() {
                    return None;
                }
                *dst = b.to_ascii_lowercase();
            }
            Some(hex)
        }
        36 => {
            let mut out = 0;
            for (idx, &b) in bytes.iter().enumerate() {
                if matches!(idx, 8 | 13 | 18 | 23) {
                    if b != b'-' {
                        return None;
                    }
                } else {
                    if !b.is_ascii_hexdigit() {
                        return None;
                    }
                    hex[out] = b.to_ascii_lowercase();
                    out += 1;
                }
            }
            Some(hex)
        }
        _ => None,
    }
}

pub(super) fn same_thread_id(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    matches!((parse_uuid_hex(a), parse_uuid_hex(b)), (Some(x), Some(y)) if x == y)
}

pub(super) fn discard_id<'a>(fork: &NativeFork, result: &'a Value) -> Option<&'a str> {
    let thread = result.get("thread")?.as_object()?;
    let sid = thread
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    if same_thread_id(sid, &fork.session) {
        return None;
    }
    let known = fork.known_sessions.as_ref()?;
    if known.iter().any(|owned| same_thread_id(sid, owned)) {
        return None;
    }
    match thread.get("forkedFromId") {
        None | Some(Value::Null) => Some(sid),
        Some(Value::String(origin)) if same_thread_id(origin, &fork.session) => Some(sid),
        _ => None,
    }
}

pub(super) fn verify<'a>(fork: &NativeFork, cwd: &str, result: &'a Value) -> Result<&'a str, String> {
    let thread = &result["thread"];
    let sid = required(thread, "id")?;
    if sid.trim().is_empty()
        || same_thread_id(sid, &fork.session)
        || fork
            .known_sessions
            .as_ref()
            .is_some_and(|known| known.iter().any(|owned| same_thread_id(sid, owned)))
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
