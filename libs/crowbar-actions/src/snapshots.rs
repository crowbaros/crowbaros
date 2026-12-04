// SPDX-License-Identifier: MIT
//! System snapshot OS actions (`snapshots list`, ADR 0049 & ADR 0054).

use crate::error::ActionError;
use crate::root_helper;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;

/// Empty arguments object for `snapshots list` (rejects unknown fields).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotsListArgs {}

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
