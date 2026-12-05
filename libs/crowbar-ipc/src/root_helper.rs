// SPDX-License-Identifier: MIT
//! Shared wire contract between CrowbarOS clients (`crowbar-actions`, `crowbar`,
//! default apps, and Lever) and Base's root helper service (`crowbar-root-helper`,
//! ADR 0054).
//!
//! Framing is [`crate::frames`]: 4-byte big-endian length-prefixed UTF-8 JSON
//! starting with the exact version-1 handshake `{"version":1}` in both
//! directions. Framed JSON carries single-reply read-only queries, streaming
//! command output ([`RootReply::Output`]), and Fulcrum ask frames
//! ([`FulcrumAskRequest`] / [`FulcrumAskReply`]) over the root helper's sockets.
//! Callers should keep the socket open (do not half-close the write side) while
//! waiting on an ask; the root helper treats peer hangup as caller disconnect
//! and cancels the ask.

use crate::frames;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Default Unix socket path where Base's root helper listens.
pub const DEFAULT_SOCKET_PATH: &str = "/run/crowbar-root-helper/socket";

/// Optional environment variable overriding [`DEFAULT_SOCKET_PATH`] (for tests).
pub const ENV_SOCKET_PATH: &str = "CROWBAR_ROOT_HELPER_SOCKET";

/// Default Unix socket path where Fulcrum listens for root helper asks (ADR 0054).
pub const DEFAULT_FULCRUM_ASK_SOCKET: &str = "/run/crowbar-trusted/root-helper/compositor";

/// Optional environment variable overriding [`DEFAULT_FULCRUM_ASK_SOCKET`] (for tests).
pub const ENV_FULCRUM_ASK_SOCKET: &str = "CROWBAR_FULCRUM_ASK_SOCKET";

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

/// Resolves Fulcrum's root-helper ask socket path from
/// [`ENV_FULCRUM_ASK_SOCKET`] (when set and non-empty) or
/// [`DEFAULT_FULCRUM_ASK_SOCKET`].
pub fn resolve_fulcrum_ask_socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os(ENV_FULCRUM_ASK_SOCKET)
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    PathBuf::from(DEFAULT_FULCRUM_ASK_SOCKET)
}

/// Validates a Void XBPS package name or `<name>-<version>` operand so option
/// injection (`--repository`, `-y`, paths, whitespace) is impossible.
pub fn is_valid_xbps_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// Validates a system snapshot label: 1 to 48 ASCII letters, digits, hyphens,
/// or underscores, starting with a letter or digit, so a label can never name
/// a path outside Base's snapshot store or read as an option.
pub fn is_valid_snapshot_label(label: &str) -> bool {
    (1..=48).contains(&label.len())
        && label.as_bytes()[0].is_ascii_alphanumeric()
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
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

/// Which standard stream a streamed command output chunk came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// Root helper -> client reply frame sent after the version-1 handshake.
///
/// Intermediate [`RootReply::Output`] frames stream live output directly from
/// the root helper to the caller before a terminal [`RootReply::Ok`],
/// [`RootReply::Error`], or [`RootReply::Status`] frame ends the exchange.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum RootReply {
    Status {
        version: u32,
        caller: CallerIdentity,
    },
    /// The person said yes, and the act begins now: sent once, before any
    /// output, so a caller knows the act is no longer waiting on the ask.
    Running,
    Output {
        stream: OutputStream,
        text: String,
    },
    Ok {
        result: Value,
    },
    Error {
        code: RootErrorCode,
        message: String,
    },
}

/// Decision returned by Fulcrum on its root-only ask socket (ADR 0054).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FulcrumAskDecision {
    Yes,
    No,
}

/// `caller` of a [`FulcrumAskRequest::Ask`] for the person's own program: its
/// ask draws at once as a centered overlay on the active display.
pub const FULCRUM_CALLER_PERSON: &str = "person";

/// `caller` of a [`FulcrumAskRequest::Ask`] for a Lever thread, named in
/// `thread`: its ask draws only over the Agent's surface, never brings the
/// surface up, and shows in the mark (ADR 0054).
pub const FULCRUM_CALLER_THREAD: &str = "thread";

/// Request sent by `crowbar-root-helper` to Fulcrum over `--root-helper-socket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FulcrumAskRequest {
    Ask {
        id: String,
        /// [`FULCRUM_CALLER_PERSON`] or [`FULCRUM_CALLER_THREAD`].
        caller: String,
        /// The thread's ID, present exactly when `caller` is
        /// [`FULCRUM_CALLER_THREAD`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        act: String,
    },
    Cancel {
        id: String,
    },
}

impl FulcrumAskRequest {
    /// The ask Fulcrum is sent for `caller`, with the exact canonical `act`.
    pub fn ask_for(id: String, caller: &CallerIdentity, act: String) -> Self {
        match caller {
            CallerIdentity::Person => Self::Ask {
                id,
                caller: FULCRUM_CALLER_PERSON.to_string(),
                thread: None,
                act,
            },
            CallerIdentity::Thread { thread_id } => Self::Ask {
                id,
                caller: FULCRUM_CALLER_THREAD.to_string(),
                thread: Some(thread_id.clone()),
                act,
            },
        }
    }
}

/// Reply sent by Fulcrum to `crowbar-root-helper` over `--root-helper-socket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum FulcrumAskReply {
    Ask {
        id: String,
        decision: FulcrumAskDecision,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        act: String,
    },
    Ok,
    Error {
        message: String,
    },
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

    #[test]
    fn output_and_fulcrum_ask_frames_round_trip_and_validate_package_names() {
        let running: RootReply = serde_json::from_value(serde_json::json!({"reply": "running"})).unwrap();
        assert_eq!(running, RootReply::Running);
        let out = RootReply::Output {
            stream: OutputStream::Stdout,
            text: "Installing ripgrep...\n".into(),
        };
        let decoded: RootReply = serde_json::from_slice(&serde_json::to_vec(&out).unwrap()).unwrap();
        assert_eq!(decoded, out);

        let ask = FulcrumAskRequest::ask_for(
            "ask-1".into(),
            &CallerIdentity::Person,
            "action: software install\npackages: ripgrep".into(),
        );
        let encoded = serde_json::to_value(&ask).unwrap();
        assert_eq!(
            encoded,
            json!({"op": "ask", "id": "ask-1", "caller": "person", "act": "action: software install\npackages: ripgrep"})
        );
        let decoded_ask: FulcrumAskRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded_ask, ask);

        let thread_ask = FulcrumAskRequest::ask_for(
            "ask-2".into(),
            &CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into(),
            },
            "command: /usr/bin/true\nin: /".into(),
        );
        assert_eq!(
            serde_json::to_value(&thread_ask).unwrap(),
            json!({"op": "ask", "id": "ask-2", "caller": "thread", "thread": "t-0123456789ab", "act": "command: /usr/bin/true\nin: /"})
        );

        let reply = FulcrumAskReply::Ask {
            id: "ask-1".into(),
            decision: FulcrumAskDecision::Yes,
            reason: None,
            act: "action: software install\npackages: ripgrep".into(),
        };
        let decoded_reply: FulcrumAskReply = serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
        assert_eq!(decoded_reply, reply);

        assert!(is_valid_xbps_package_name("ripgrep"));
        assert!(is_valid_xbps_package_name("libc++"));
        assert!(is_valid_xbps_package_name("python3-3.13.0_1"));
        for bad in ["", "-y", "--repository", "./foo", "a b", "foo/bar", "pkg;rm"] {
            assert!(!is_valid_xbps_package_name(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn snapshot_labels_cannot_name_a_path_or_an_option() {
        assert!(is_valid_snapshot_label("Before_update-2"));
        assert!(is_valid_snapshot_label(&"a".repeat(48)));
        for bad in [
            "",
            ".",
            "..",
            "../home",
            "etc/passwd",
            "-r",
            "_x",
            "X\n",
            "a b",
            "caf\u{e9}",
            &"a".repeat(49),
        ] {
            assert!(!is_valid_snapshot_label(bad), "{bad:?} should be rejected");
        }
    }
}
