use super::{MAX_PERSON_WAIT_MS, TOOL_REQUEST_SECRET, unsafe_launch_character};
use crowbar_protocol::launcher::web_url_host;
use crowbar_protocol::lever::{MAX_SECRET_FIELD_BYTES, MAX_SECRET_FIELDS, SecretField, is_valid_secret_name};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;

const DEFAULT_TIMEOUT_MS: u64 = 180_000;

pub(super) fn definition() -> Value {
    let label = json!({"type": "string", "minLength": 1, "maxLength": 256});
    let hint = json!({"type": "string", "maxLength": 256});
    json!({
        "name": TOOL_REQUEST_SECRET,
        "description": "Ask privately for an external credential, passphrase, pairing code or token. Keep values out of chat and arguments. For local CrowbarOS root use run_as_root or run_as_root_in_order, never request the local password. Returns {file} or {files: {name: path}}. Read via stdin without printing. Other programs on this account can read the files for up to 24 hours. If status is pending, the card stays open for up to an hour. Finish this turn and do not ask again while it is open. Submitted means the person answered. Wait for Lever to deliver the input to this thread. Provided means delivery is complete. Use a new request ID for a correction.",
        "inputSchema": {
            "type": "object",
            "required": ["label", "reason"],
            "additionalProperties": false,
            "properties": {
                "label": label,
                "reason": {"type": "string", "minLength": 1, "maxLength": 2048},
                "placeholder": hint,
                "url": {"type": "string", "description": "Public HTTP or HTTPS sign-in or token creation page, without credentials."},
                "fields": {
                    "type": "array", "minItems": 1, "maxItems": MAX_SECRET_FIELDS,
                    "description": format!("One line per field, at most {MAX_SECRET_FIELD_BYTES} bytes each. Omit fields for a single masked input. Empty optional fields return no file. Skipping the only field returns {{}}."),
                    "items": {
                        "type": "object", "additionalProperties": false, "required": ["name", "label"],
                        "properties": {
                            "name": {"type": "string", "pattern": "^[A-Za-z0-9_.-]{1,128}$"},
                            "label": label, "placeholder": hint,
                            "secret": {"type": "boolean", "default": true, "description": "Mask this field. Set false only for visible text such as a username."},
                            "optional": {"type": "boolean", "default": false}
                        }
                    }
                },
                "delivery": {"type": "string", "enum": ["file"], "default": "file"},
                "timeoutMs": {"type": "integer", "default": DEFAULT_TIMEOUT_MS, "description": "Time to wait in this turn, capped at 200 seconds. The card expires one hour after it opens."},
                "clientRequestId": {"type": "string", "minLength": 1, "maxLength": 128, "description": "Reuse this key only for the same request in this turn."}
            }
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false}
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Arguments {
    label: String,
    reason: String,
    placeholder: Option<String>,
    url: Option<String>,
    fields: Option<Vec<SecretField>>,
    delivery: Option<String>,
    timeout_ms: Option<u64>,
    client_request_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Prompt {
    pub label: String,
    pub reason: String,
    pub url: Option<String>,
    pub fields: Vec<SecretField>,
    pub timeout: Duration,
    pub key: Option<String>,
}

fn valid(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.contains(unsafe_launch_character)
}

impl Prompt {
    pub(crate) fn same_form(&self, other: &Self) -> bool {
        self.label == other.label && self.url == other.url && self.fields == other.fields
    }

    pub(crate) fn parse(value: &Value) -> Result<Self, &'static str> {
        let invalid = "Give a label, a reason and up to eight distinct fields. Omit unused arguments and any values.";
        let args = Arguments::deserialize(value).map_err(|_| invalid)?;
        if value.as_object().is_none_or(|obj| obj.values().any(Value::is_null))
            || !valid(&args.label, 256)
            || !valid(&args.reason, 2048)
            || args.client_request_id.as_ref().is_some_and(|id| !valid(id, 128))
            || args.fields.is_some() && args.placeholder.is_some()
        {
            return Err(invalid);
        }
        if args.delivery.as_deref().is_some_and(|s| s != "file") {
            return Err("Only file delivery is available.");
        }
        if args
            .url
            .as_deref()
            .is_some_and(|url| web_url_host(url).is_none() || url.contains(unsafe_launch_character))
        {
            return Err("Use an HTTP or HTTPS sign-in link with a valid host and no credentials.");
        }
        let fields = args.fields.unwrap_or_else(|| {
            vec![SecretField {
                name: "secret".into(),
                label: args.label.clone(),
                placeholder: args.placeholder,
                secret: true,
                optional: false,
            }]
        });
        let mut names = HashSet::new();
        if !(1..=MAX_SECRET_FIELDS).contains(&fields.len())
            || fields.iter().any(|field| {
                !is_valid_secret_name(&field.name)
                    || !names.insert(&field.name)
                    || !valid(&field.label, 256)
                    || field
                        .placeholder
                        .as_ref()
                        .is_some_and(|s| s.len() > 256 || s.contains(unsafe_launch_character))
            })
        {
            return Err(invalid);
        }
        Ok(Self {
            label: args.label,
            reason: args.reason,
            url: args.url,
            fields,
            timeout: Duration::from_millis(
                args.timeout_ms
                    .unwrap_or(DEFAULT_TIMEOUT_MS)
                    .clamp(1, MAX_PERSON_WAIT_MS),
            ),
            key: args.client_request_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::BRIDGE_LONG_CALL_TIMEOUT;

    #[test]
    fn the_private_prompt_is_a_long_builtin_call_with_no_value_argument() {
        let tools = crate::mcp::tool_definitions();
        let found = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == TOOL_REQUEST_SECRET)
            .unwrap();
        assert_eq!(found, &definition());
        assert!(found["inputSchema"]["properties"].get("value").is_none());
        assert!(crate::mcp::AUTO_ALLOWED_BUILTIN_TOOLS.contains(&TOOL_REQUEST_SECRET));
        assert!(crate::mcp::is_builtin_tool(TOOL_REQUEST_SECRET));
        assert_eq!(crate::mcp::call_timeout(TOOL_REQUEST_SECRET), BRIDGE_LONG_CALL_TIMEOUT);
    }

    #[test]
    fn only_bounded_external_prompts_are_accepted() {
        let base = json!({"label":"Account","reason":"Sign in"});
        let basic = Prompt::parse(&base).unwrap();
        assert!(basic.fields[0].secret && !basic.fields[0].optional);
        assert_eq!(basic.timeout, Duration::from_secs(180));
        let field = json!({"name":"key","label":"Key"});
        for extra in [
            json!({"label":" "}),
            json!({"reason":"two\nlines"}),
            json!({"url":"file:///example"}),
            json!({"value":"invalid"}),
            json!({"delivery":"secretRef"}),
            json!({"timeoutMs":null}),
            json!({"fields":[]}),
            json!({"fields":[field,field]}),
            json!({"fields":[{"name":"key","label":"Key","value":"invalid"}]}),
            json!({"fields":[{"name":"a/b","label":"Key"}]}),
            json!({"fields":[field],"placeholder":"ambiguous"}),
            json!({"fields":(0..9).map(|n| json!({"name":n.to_string(),"label":"Name"})).collect::<Vec<_>>()}),
        ] {
            let mut args = base.clone();
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            assert!(Prompt::parse(&args).is_err(), "{extra:?}");
        }
        let args = json!({"label":"Account","reason":"Sign in","fields":[field],"timeoutMs":u64::MAX,"url":"https://example.org/login"});
        let prompt = Prompt::parse(&args).unwrap();
        assert!(prompt.fields[0].secret && prompt.timeout < BRIDGE_LONG_CALL_TIMEOUT);
    }
}
