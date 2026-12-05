// SPDX-License-Identifier: MIT
//! System snapshot OS actions (`snapshots list`, `snapshots create`,
//! `snapshots restore`, ADR 0049 & ADR 0054).

use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::root_helper::is_valid_snapshot_label;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;

/// Empty arguments object for `snapshots list` (rejects unknown fields).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotsListArgs {}

/// Arguments for `snapshots create` and `snapshots restore`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotLabelArgs {
    pub label: String,
}

/// Answer after a snapshot was made, or staged to restore at the next boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotChange {
    pub action: String,
    pub label: String,
}

/// One read-only Btrfs system snapshot reported by Base's root helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub label: String,
    pub created: String,
    pub exclusive_bytes: Option<u64>,
}

/// System snapshot inventory and any rollback staged for the next boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInventory {
    pub snapshots: Vec<Snapshot>,
    pub pending: Option<String>,
}

/// Lists read-only system snapshots through Base's root helper, with no
/// password and no ask.
pub fn list() -> Result<SnapshotInventory, ActionError> {
    list_at(&root_helper::default_socket_path())
}

/// Lists read-only system snapshots through the root helper listening at
/// `socket`.
pub fn list_at(socket: &Path) -> Result<SnapshotInventory, ActionError> {
    let value = root_helper::run_action(socket, "snapshots", "list", json!({}))?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable snapshot inventory from root helper: {e}")))
}

/// Makes a read-only snapshot of the system files named `label` through
/// Base's root helper, behind Fulcrum's ask.
pub fn create(label: &str) -> Result<SnapshotChange, ActionError> {
    change_at(&root_helper::default_socket_path(), "create", label)
}

/// Stages the snapshot named `label` to restore the system files at the next
/// boot through Base's root helper, behind Fulcrum's ask. Home stays as it is.
pub fn restore(label: &str) -> Result<SnapshotChange, ActionError> {
    change_at(&root_helper::default_socket_path(), "restore", label)
}

/// Same as [`create`] targeting an explicit root helper socket path.
pub fn create_at(socket: &Path, label: &str) -> Result<SnapshotChange, ActionError> {
    change_at(socket, "create", label)
}

/// Same as [`restore`] targeting an explicit root helper socket path.
pub fn restore_at(socket: &Path, label: &str) -> Result<SnapshotChange, ActionError> {
    change_at(socket, "restore", label)
}

fn change_at(socket: &Path, act: &str, label: &str) -> Result<SnapshotChange, ActionError> {
    if !is_valid_snapshot_label(label) {
        return Err(ActionError::invalid_input(format!(
            "Invalid snapshot label '{}': use 1 to 48 letters, digits, hyphens, or underscores, starting with a letter or digit.",
            label.escape_default()
        )));
    }
    let value = root_helper::run_action_streaming(socket, "snapshots", act, json!({ "label": label }), |_, _| {})?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable snapshots {act} result from root helper: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{
        MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    };
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp").join(format!("cb-act-snap-{}-{label}-{id}.sock", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn list_at_reads_inventory_from_root_helper_socket() {
        let sock = TempSocket::new("ok");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            assert_eq!(
                req,
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "snapshots".into(),
                        act: "list".into(),
                        args: json!({}),
                    },
                    thread_id: None,
                }
            );
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({
                            "snapshots": [
                                {
                                    "label": "before-update",
                                    "created": "2026-12-04 12:00:00 +0000",
                                    "exclusive_bytes": 1024
                                },
                                {
                                    "label": "initial",
                                    "created": "2026-12-01 09:00:00 +0000",
                                    "exclusive_bytes": null
                                }
                            ],
                            "pending": "before-update"
                        }),
                    },
                    deadline,
                )
                .unwrap();
        });

        let inv = list_at(&sock.0).unwrap();
        assert_eq!(inv.pending.as_deref(), Some("before-update"));
        assert_eq!(inv.snapshots.len(), 2);
        assert_eq!(inv.snapshots[0].label, "before-update");
        assert_eq!(inv.snapshots[0].exclusive_bytes, Some(1024));
        assert_eq!(inv.snapshots[1].exclusive_bytes, None);
        server.join().unwrap();
    }

    /// Answers one root helper request with `reply`, returning the request.
    fn answer_once(sock: &TempSocket, reply: RootReply) -> std::thread::JoinHandle<RootRequest> {
        let listener = UnixListener::bind(&sock.0).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            framed.write_frame_before(&reply, deadline).unwrap();
            req
        })
    }

    #[test]
    fn create_and_restore_send_the_label_and_read_the_change() {
        for (act, call) in [
            (
                "create",
                create_at as fn(&Path, &str) -> Result<SnapshotChange, ActionError>,
            ),
            ("restore", restore_at),
        ] {
            let sock = TempSocket::new(act);
            let server = answer_once(
                &sock,
                RootReply::Ok {
                    result: json!({ "action": act, "label": "before-update" }),
                },
            );
            let change = call(&sock.0, "before-update").unwrap();
            assert_eq!(
                change,
                SnapshotChange {
                    action: act.into(),
                    label: "before-update".into()
                }
            );
            assert_eq!(
                server.join().unwrap(),
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "snapshots".into(),
                        act: act.into(),
                        args: json!({ "label": "before-update" }),
                    },
                    thread_id: None,
                }
            );
        }

        // A no at Fulcrum's ask comes back as permission-denied.
        let sock = TempSocket::new("refused");
        let server = answer_once(
            &sock,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                message: "Refused at Fulcrum's ask.".into(),
            },
        );
        let err = restore_at(&sock.0, "before-update").unwrap_err();
        assert_eq!(err.kind, ErrorKind::PermissionDenied);
        server.join().unwrap();
    }

    #[test]
    fn a_bad_label_is_refused_before_the_root_helper_is_asked() {
        let missing = TempSocket::new("bad-label");
        for bad in ["", "../home", "-r", "a b", &"a".repeat(49)] {
            let err = create_at(&missing.0, bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{bad:?}");
            let err = restore_at(&missing.0, bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn list_at_maps_missing_socket_refusal_and_helper_errors() {
        let missing = TempSocket::new("missing");
        let err = list_at(&missing.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);

        // Peer immediately dropped (SO_PEERCRED refusal) -> PermissionDenied.
        let sock = TempSocket::new("refuse");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
        });
        let err = list_at(&sock.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::PermissionDenied);
        server.join().unwrap();

        // Helper closes AFTER completing handshake (e.g. crash/restart) -> Unavailable, not PermissionDenied.
        let sock = TempSocket::new("drop-after-handshake");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let _ = framed.read_frame_bytes_before(deadline).unwrap();
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _: RootRequest = framed.read_frame_before(deadline).unwrap();
            // Drop without sending reply.
        });
        let err = list_at(&sock.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        server.join().unwrap();

        // Helper returns structured Conflict -> Conflict.
        let sock = TempSocket::new("conflict");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let _ = framed.read_frame_bytes_before(deadline).unwrap();
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _: RootRequest = framed.read_frame_before(deadline).unwrap();
            framed
                .write_frame_before(
                    &RootReply::Error {
                        code: RootErrorCode::Conflict,
                        message: "Another snapshot operation is in progress".into(),
                    },
                    deadline,
                )
                .unwrap();
        });
        let err = list_at(&sock.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Conflict);
        assert!(err.message.contains("in progress"));
        server.join().unwrap();
    }
}
