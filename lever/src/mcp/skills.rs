use super::TOOL_READ_PERSONAL_SKILL;
use crate::format::{TOOL_RESULT_BYTES, json_char_bytes};
use crowbar_protocol::lever::DefinitionPath;
use serde_json::{Value, json};

pub(crate) fn definition() -> Value {
    json!({
        "name": TOOL_READ_PERSONAL_SKILL,
        "description": "Read a personal skill listed for this session. Returns its path and saved SKILL.md text. While next is present, pass it as offset with the same name.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 64},
                "offset": {"type": "integer", "minimum": 0}
            },
            "required": ["name"],
            "additionalProperties": false
        },
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    })
}

pub(crate) fn arguments(value: &Value) -> Option<(&str, usize)> {
    let args = value.as_object()?;
    if args.keys().any(|key| !matches!(key.as_str(), "name" | "offset")) {
        return None;
    }
    let name = args.get("name")?.as_str()?;
    let offset = match args.get("offset") {
        None => 0,
        Some(offset) => usize::try_from(offset.as_u64()?).ok()?,
    };
    Some((name, offset))
}

pub(crate) fn page(path: &DefinitionPath, text: &str, offset: usize) -> Result<String, &'static str> {
    let rest = text
        .get(offset..)
        .filter(|rest| !rest.is_empty())
        .ok_or("Use the next byte offset from the previous skill page.")?;
    let mut size = json!({"path":path, "text":"", "next":text.len()}).to_string().len();
    let split = rest.char_indices().find(|(_, ch)| {
        size += json_char_bytes(*ch);
        size > TOOL_RESULT_BYTES
    });
    let page = match split {
        Some((end, _)) => json!({"path":path, "text":&rest[..end], "next":offset + end}),
        None => json!({"path":path, "text":rest}),
    };
    Ok(page.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::MAX_DEFINITION_BYTES;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn skill_pages_fit_after_json_encoding_and_cover_each_byte_once(
            size in 1..=MAX_DEFINITION_BYTES,
            pattern in prop::collection::vec(
                prop_oneof![any::<char>(), prop::sample::select(vec!['"', '\\', '\n', '\r', '\t', '📝'])],
                1..48,
            )
        ) {
            let path = DefinitionPath::try_from(format!("project/book/skills/{}/SKILL.md", "s".repeat(64))).unwrap();
            let pattern: String = pattern.into_iter().collect();
            let mut text = pattern.repeat(size.div_ceil(pattern.len()));
            text.truncate(text.floor_char_boundary(size.max(pattern.len())));
            let mut offset = 0;
            loop {
                let reply = page(&path, &text, offset).unwrap();
                prop_assert!(reply.len() <= 24_000);
                let result: Value = serde_json::from_str(&reply).unwrap();
                prop_assert_eq!(&result["path"], &json!(path));
                let part = result["text"].as_str().unwrap();
                prop_assert!(!part.is_empty());
                prop_assert!(text[offset..].starts_with(part));
                offset += part.len();
                if offset == text.len() {
                    prop_assert!(result.get("next").is_none());
                    break;
                }
                prop_assert_eq!(&result["next"], &json!(offset));
            }
        }
    }
}
