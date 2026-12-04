// SPDX-License-Identifier: MIT
//! Shared wire contract between CrowbarOS clients (`crowbar-actions`, `crowbar`,
//! default apps, and Lever) and Base's root helper service (`crowbar-root-helper`,
//! ADR 0054).
//!
//! Framing is [`crate::frames`]: 4-byte big-endian length-prefixed UTF-8 JSON
//! starting with the exact version-1 handshake `{"version":1}` in both
//! directions. Framed JSON supports both single-reply read-only queries (this
//! slice) and streaming output or interactive asks on the same connection in
//! subsequent slices.

use crate::frames;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Default Unix socket path where Base's root helper listens.
pub const DEFAULT_SOCKET_PATH: &str = "/run/crowbar-root-helper/socket";

/// Optional environment variable overriding [`DEFAULT_SOCKET_PATH`] (for tests).
pub const ENV_SOCKET_PATH: &str = "CROWBAR_ROOT_HELPER_SOCKET";

/// Wire protocol version spoken on the root helper's socket.
pub const PROTOCOL_VERSION: u32 = frames::VERSION_1;

/// Maximum request frame accepted by the root helper (256 KiB).
pub const MAX_REQUEST_FRAME: usize = 256 * 1024;

/// Maximum reply frame accepted by clients (4 MiB).
pub const MAX_REPLY_FRAME: usize = frames::DEFAULT_MAX_FRAME;

/// Resolves the root helper socket path from [`ENV_SOCKET_PATH`] (when set and
/// non-empty) or [`DEFAULT_SOCKET_PATH`].
pub fn resolve_socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os(ENV_SOCKET_PATH)
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    PathBuf::from(DEFAULT_SOCKET_PATH)
}

fn default_empty_object() -> Value {
    Value::Object(Map::new())
}

/// Who asked the root helper to act, as attributed by control group (first) and
/// Lever's fallback thread tag (ADR 0050, ADR 0054).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CallerIdentity {
    /// The person's own program (desktop app, terminal, console, or SSH).
    Person,
    /// A Lever thread identified by its control group or Lever's tag.
    Thread { thread_id: String },
}

impl CallerIdentity {
    /// Compact single-token label for audit logs (never contains whitespace).
    pub fn audit_label(&self) -> String {
        match self {
            Self::Person => "person".to_string(),
            Self::Thread { thread_id } => format!("thread:{thread_id}"),
        }
    }
}

/// One privileged act requested of the root helper (ADR 0054).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootAct {
    /// A typed CrowbarOS OS action (`<thing> <act>` with JSON object arguments).
    Action {
        thing: String,
        act: String,
        #[serde(default = "default_empty_object")]
        args: Value,
    },
    /// An explicit root command (`argv` and working directory, never a shell string).
    Command { argv: Vec<String>, cwd: String },
}

/// Client -> root helper request sent after the version-1 handshake.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootRequest {
    /// Read-only liveness and caller-attribution probe.
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    /// Carry out one typed action or explicit command.
    Act {
        act: RootAct,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    /// Carry out an ordered list of acts behind one ask (ADR 0054).
    Batch {
        acts: Vec<RootAct>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
}

impl RootRequest {
    /// Optional thread tag carried by Lever or `crowbar` (`CROWBAR_THREAD_ID`).
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Status { thread_id } | Self::Act { thread_id, .. } | Self::Batch { thread_id, .. } => {
                thread_id.as_deref()
            }
        }
    }
}

/// Machine-readable error codes returned by the root helper, aligned with
/// `crowbar-actions`'s `ErrorKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RootErrorCode {
    InvalidInput,
    Conflict,
    Unavailable,
    PermissionDenied,
    CorruptState,
    IoError,
    Internal,
}

impl RootErrorCode {
    /// Stable kebab-case identifier matching JSON serialization and audit logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid-input",
            Self::Conflict => "conflict",
            Self::Unavailable => "unavailable",
            Self::PermissionDenied => "permission-denied",
            Self::CorruptState => "corrupt-state",
            Self::IoError => "io-error",
            Self::Internal => "internal",
        }
    }
}

/// Root helper -> client reply frame sent after the version-1 handshake.
///
/// Terminal replies (`status`, `ok`, `error`) end the exchange. Future slices
/// may emit intermediate streaming frames before the terminal reply on the same
/// version-1 framed connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootReply {
    Status { version: u32, caller: CallerIdentity },
    Ok { result: Value },
    Error { code: RootErrorCode, message: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_and_reply_variants_round_trip_strictly() {
        let requests = [
            RootRequest::Status { thread_id: None },
            RootRequest::Status {
                thread_id: Some("t-0123456789ab".into()),
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Command {
                    argv: vec!["/usr/bin/true".into()],
                    cwd: "/".into(),
                },
                thread_id: Some("t-abcdef012345".into()),
            },
            RootRequest::Batch {
                acts: vec![
                    RootAct::Action {
                        thing: "software".into(),
                        act: "install".into(),
                        args: json!({"packages": ["ripgrep"]}),
                    },
                    RootAct::Command {
                        argv: vec!["/usr/bin/xbps-install".into(), "-S".into()],
                        cwd: "/".into(),
                    },
                ],
                thread_id: None,
            },
        ];
        for req in requests {
            let encoded = serde_json::to_vec(&req).unwrap();
            let decoded: RootRequest = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded, req);
        }

        // Omitting `args` on an Action defaults to `{}`.
        let omitted_args: RootRequest = serde_json::from_value(json!({
            "op": "act",
            "act": { "kind": "action", "thing": "snapshots", "act": "list" }
        }))
        .unwrap();
        assert_eq!(
            omitted_args,
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: None,
            }
        );

        let replies = [
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            },
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into(),
                },
            },
            RootReply::Ok {
                result: json!({"snapshots": [], "pending": null}),
            },
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                message: "Refused".into(),
            },
        ];
        for reply in replies {
            let encoded = serde_json::to_vec(&reply).unwrap();
            let decoded: RootReply = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded, reply);
        }
    }

    #[test]
    fn unknown_fields_are_rejected_in_requests_and_replies() {
        assert!(
            serde_json::from_value::<RootRequest>(json!({
                "op": "status",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<RootRequest>(json!({
                "op": "act",
                "act": { "kind": "action", "thing": "snapshots", "act": "list", "sudo": true }
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<RootReply>(json!({
                "reply": "ok",
                "result": {},
                "extra": 1
            }))
            .is_err()
        );
    }

    #[test]
    fn caller_audit_labels_are_single_tokens() {
        assert_eq!(CallerIdentity::Person.audit_label(), "person");
        assert_eq!(
            CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            }
            .audit_label(),
            "thread:t-0123456789ab"
        );
    }
}
