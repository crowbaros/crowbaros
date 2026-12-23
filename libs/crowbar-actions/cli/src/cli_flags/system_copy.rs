// SPDX-License-Identifier: MIT
use super::split_flag;
use crowbar_actions::error::ActionError;
use serde_json::{Map, Value, json};

fn number(flag: &str, value: &str) -> Result<Value, ActionError> {
    value.parse::<u64>().map(Value::from).map_err(|_| {
        ActionError::invalid_input(format!(
            "Invalid number for {flag}: '{value}'. Expected a whole number."
        ))
    })
}

fn options(act: &str, flags: &[String], known: &[(&str, &str, bool)]) -> Result<Map<String, Value>, ActionError> {
    let [id, rest @ ..] = flags else {
        return Err(ActionError::invalid_input(format!(
            "Give the ID of a system copy to {act}. List them with: crowbar system-copy list"
        )));
    };
    let mut map = Map::from_iter([("id".to_owned(), json!(id))]);
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        let (flag, inline) = split_flag(arg);
        let Some((_, key, is_number)) = known.iter().find(|(name, ..)| *name == flag) else {
            return Err(ActionError::invalid_input(format!(
                "Unknown option '{flag}' for system-copy {act}."
            )));
        };
        let value = inline
            .or_else(|| rest.next().map(String::as_str))
            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))?;
        let value = if *is_number { number(flag, value)? } else { json!(value) };
        if map.insert((*key).to_owned(), value).is_some() {
            return Err(ActionError::invalid_input(format!("Give {flag} once.")));
        }
    }
    Ok(map)
}

pub(super) fn discard_flags(flags: &[String]) -> Result<Value, ActionError> {
    options("discard", flags, &[]).map(Value::Object)
}

pub(super) fn changes_flags(flags: &[String]) -> Result<Value, ActionError> {
    options("changes", flags, &[("--from", "from", true)]).map(Value::Object)
}

pub(super) fn run_flags(flags: &[String]) -> Result<Value, ActionError> {
    let split = flags.iter().position(|arg| arg == "--").ok_or_else(|| {
        ActionError::invalid_input("Give the command after --, as in: crowbar system-copy run <id> -- <program>")
    })?;
    let mut map = options(
        "run",
        &flags[..split],
        &[("--cwd", "cwd", false), ("--timeout-seconds", "timeout_seconds", true)],
    )?;
    map.insert("argv".to_owned(), json!(flags[split + 1..]));
    Ok(Value::Object(map))
}

pub(super) fn apply_flags(flags: &[String]) -> Result<Value, ActionError> {
    let split = flags.iter().position(|arg| arg == "--").ok_or_else(|| {
        ActionError::invalid_input(
            "Give the files after --, as in: crowbar system-copy apply <id> --digest <digest> -- <path>",
        )
    })?;
    let mut map = options("apply", &flags[..split], &[("--digest", "digest", false)])?;
    map.insert("paths".to_owned(), json!(flags[split + 1..]));
    Ok(Value::Object(map))
}

pub(super) fn undo_flags(flags: &[String]) -> Result<Value, ActionError> {
    match flags {
        [record] if !record.starts_with('-') => Ok(json!({ "record": record })),
        _ => Err(ActionError::invalid_input(
            "Give the one record to undo. List them with: crowbar system-copy applied",
        )),
    }
}
