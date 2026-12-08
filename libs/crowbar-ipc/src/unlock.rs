// SPDX-License-Identifier: MIT
//! The socket between the shell's lock screen and Base's unlock helper
//! (ADR 0032): one line of JSON in and one line out ([`crate::line`]).
//!
//! The shell writes an [`UnlockRequest`], the password the person typed and
//! nothing else. The helper answers with an [`UnlockReply`]. Every message
//! is written out once in `fixtures/unlock/`, which the tests here and a
//! test at each end read.
//!
//! The helper reads no request through a type. It takes the line into a
//! buffer it wipes and lifts the password out by [`PASSWORD_FIELD`], so the
//! password is never copied into memory that is not cleared.

use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::fmt;

/// The name of a request's one field: the password the person typed.
pub const PASSWORD_FIELD: &str = "password";

/// A request as the shell writes it. The password is borrowed from its
/// owner, who wipes it once the line is written.
pub struct UnlockRequest<'a> {
    pub password: &'a str,
}

impl Serialize for UnlockRequest<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut request = serializer.serialize_struct("UnlockRequest", 1)?;
        request.serialize_field(PASSWORD_FIELD, self.password)?;
        request.end()
    }
}

/// Never shows the password.
impl fmt::Debug for UnlockRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockRequest")
    }
}

/// The helper's answer to one request.
///
/// It reads from any JSON document, as the shell always has: only
/// `"ok": true` is an unlock, and anything else is a refusal, whose `error`
/// is its reason where that is a string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnlockReply {
    /// Whether the password matched and the compositor unlocked the desktop.
    pub ok: bool,
    /// Why the desktop stayed locked. An unlock has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl UnlockReply {
    /// The password matched and the desktop is unlocked.
    pub fn unlocked() -> Self {
        Self { ok: true, error: None }
    }

    /// The desktop stays locked, and why.
    pub fn refused(error: impl fmt::Display) -> Self {
        Self {
            ok: false,
            error: Some(error.to_string()),
        }
    }
}

impl<'de> Deserialize<'de> for UnlockReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let reply = Value::deserialize(deserializer)?;
        Ok(Self {
            ok: reply.get("ok") == Some(&Value::Bool(true)),
            error: reply.get("error").and_then(Value::as_str).map(str::to_string),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/unlock");

    fn fixture(name: &str) -> Value {
        let text = std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn fixture_names() -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(FIXTURES)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "README.md")
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_request_is_the_password_under_its_field_and_nothing_else() {
        let written = fixture("unlock.request.json");
        let password = written[PASSWORD_FIELD].as_str().unwrap();
        let request = UnlockRequest { password };
        assert_eq!(serde_json::to_value(&request).unwrap(), written);
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            format!("{{\"password\":\"{password}\"}}")
        );
        assert_eq!(format!("{request:?}"), "UnlockRequest");
    }

    #[test]
    fn every_reply_written_out_is_one_the_type_writes_and_reads() {
        let mut replies = 0;
        for name in fixture_names() {
            if name == "unlock.request.json" {
                continue;
            }
            assert!(
                name.ends_with(".reply.json"),
                "{name} is neither the request nor a reply"
            );
            let written = fixture(&name);
            let reply: UnlockReply = serde_json::from_value(written.clone()).unwrap();
            assert_eq!(serde_json::to_value(&reply).unwrap(), written, "{name}");
            if name == "unlocked.reply.json" {
                assert_eq!(reply, UnlockReply::unlocked(), "{name}");
            } else {
                let error = written["error"].as_str().unwrap();
                assert!(!error.is_empty(), "{name}");
                assert_eq!(reply, UnlockReply::refused(error), "{name}");
            }
            replies += 1;
        }
        assert!(replies > 1, "{replies}");
    }

    #[test]
    fn an_unlock_is_written_as_the_line_the_boot_checks_look_for() {
        assert_eq!(
            serde_json::to_string(&UnlockReply::unlocked()).unwrap(),
            "{\"ok\":true}"
        );
    }

    #[test]
    fn a_reply_is_a_refusal_unless_its_ok_is_true() {
        for (line, error) in [
            (json!({}), None),
            (json!([]), None),
            (json!(true), None),
            (json!({"ok": "true"}), None),
            (json!({"ok": 1, "error": "no"}), Some("no")),
            (json!({"ok": false, "error": 7}), None),
            (json!({"error": "no"}), Some("no")),
        ] {
            let reply: UnlockReply = serde_json::from_str(&line.to_string()).unwrap();
            assert!(!reply.ok, "{line}");
            assert_eq!(reply.error.as_deref(), error, "{line}");
        }
        let unlocked: UnlockReply = serde_json::from_str("{\"ok\":true,\"more\":1}").unwrap();
        assert_eq!(unlocked, UnlockReply::unlocked());
        assert!(serde_json::from_str::<UnlockReply>("{\"ok\":true").is_err());
        assert!(serde_json::from_str::<UnlockReply>("").is_err());
    }
}
