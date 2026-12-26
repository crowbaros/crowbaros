// SPDX-License-Identifier: MIT
//! System snapshot OS actions (`snapshots list`, `snapshots create`,
//! `snapshots restore`).

use crate::error::{ActionError, ErrorKind};
use crate::root_helper;
pub use crowbar_ipc::root_helper::{
    RESTORE_WAITS, STORAGE_TOP, Snapshot, SnapshotChange, SnapshotInventory, update_snapshot_time,
};
use crowbar_ipc::root_helper::{
    RootAct, RootAction, UPDATE_LABEL_REFUSED, is_update_snapshot_label, is_valid_snapshot_label,
};
use serde::{Deserialize, Serialize};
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

/// Lists read-only system snapshots through Base's root helper, with no
/// password and no ask.
pub fn list() -> Result<SnapshotInventory, ActionError> {
    list_at(&root_helper::default_socket_path())
}

/// Lists read-only system snapshots through the root helper listening at
/// `socket`.
pub fn list_at(socket: &Path) -> Result<SnapshotInventory, ActionError> {
    list_answer_at(socket)?
}

/// Whether the root helper listening at `socket` says that the system goes back
/// to a snapshot at the next restart.
pub fn a_restore_waits_at(socket: &Path) -> bool {
    list_at(socket).is_ok_and(|there| there.pending.is_some())
}

pub(crate) fn list_answer_at(socket: &Path) -> root_helper::Answered<SnapshotInventory> {
    match root_helper::query_answer(socket, RootAct::snapshots_list())? {
        Ok(value) => serde_json::from_value(value)
            .map(Ok)
            .map_err(|e| ActionError::corrupt_state(format!("Unreadable snapshot inventory from root helper: {e}"))),
        Err(refused) => Ok(Err(refused)),
    }
}

/// As [`list`], or `None` when the root helper answers that it cannot read
/// where snapshots are kept. It knows of no restore then and refuses nothing
/// for one. An error says nothing about whether one waits.
pub fn list_if_readable() -> Result<Option<SnapshotInventory>, ActionError> {
    list_if_readable_at(&root_helper::default_socket_path())
}

/// Same as [`list_if_readable`] targeting an explicit root helper socket path.
pub fn list_if_readable_at(socket: &Path) -> Result<Option<SnapshotInventory>, ActionError> {
    match list_answer_at(socket)? {
        Ok(there) => Ok(Some(there)),
        Err(error) if matches!(error.kind, ErrorKind::Unavailable | ErrorKind::CorruptState) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Makes a read-only snapshot of the system files named `label` through
/// Base's root helper, behind Fulcrum's ask.
pub fn create(label: &str) -> Result<SnapshotChange, ActionError> {
    create_at(&root_helper::default_socket_path(), label)
}

/// Stages the snapshot named `label` to restore the system files at the next
/// boot through Base's root helper, behind Fulcrum's ask. Home stays as it is.
pub fn restore(label: &str) -> Result<SnapshotChange, ActionError> {
    restore_at(&root_helper::default_socket_path(), label)
}

/// Same as [`create`] targeting an explicit root helper socket path.
pub fn create_at(socket: &Path, label: &str) -> Result<SnapshotChange, ActionError> {
    if is_update_snapshot_label(label) {
        return Err(ActionError::invalid_input(UPDATE_LABEL_REFUSED));
    }
    change_at(socket, RootAction::SnapshotsCreate, RootAct::snapshots_create, label)
}

/// Same as [`restore`] targeting an explicit root helper socket path.
pub fn restore_at(socket: &Path, label: &str) -> Result<SnapshotChange, ActionError> {
    change_at(socket, RootAction::SnapshotsRestore, RootAct::snapshots_restore, label)
}

fn change_at(
    socket: &Path,
    action: RootAction,
    request: fn(&str) -> RootAct,
    label: &str,
) -> Result<SnapshotChange, ActionError> {
    if !is_valid_snapshot_label(label) {
        return Err(ActionError::invalid_input(format!(
            "Invalid snapshot label '{}': use 1 to 48 letters, digits, hyphens, or underscores, starting with a letter or digit.",
            label.escape_default()
        )));
    }
    let value = root_helper::run_acts_streaming(socket, &[request(label)], |_, _| {})?;
    serde_json::from_value(value).map_err(|e| {
        ActionError::corrupt_state(format!(
            "Unreadable snapshots {} result from root helper: {e}",
            action.act()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{
        MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    };
    use serde_json::json;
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
            let deadline = Instant::now() + Duration::from_secs(20);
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
            let deadline = Instant::now() + Duration::from_secs(20);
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
    fn a_store_that_cannot_be_read_is_told_from_an_answer_that_did_not_come() {
        let sock = TempSocket::new("away");
        assert!(list_if_readable_at(&sock.0).is_err());
        for (code, is_unreadable) in [
            (RootErrorCode::Unavailable, true),
            (RootErrorCode::CorruptState, true),
            (RootErrorCode::Conflict, false),
            (RootErrorCode::IoError, false),
        ] {
            let sock = TempSocket::new("readable");
            let message = "It went wrong".into();
            let server = answer_once(&sock, RootReply::Error { code, message });
            let read = list_if_readable_at(&sock.0);
            assert_eq!(read == Ok(None), is_unreadable, "{read:?}");
            assert_eq!(read.is_err(), !is_unreadable, "{read:?}");
            server.join().unwrap();
        }
    }

    #[test]
    fn list_at_maps_missing_socket_refusal_and_helper_errors() {
        let missing = TempSocket::new("missing");
        let err = list_at(&missing.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);

        // Closing immediately before handshake represents SO_PEERCRED refusal.
        let sock = TempSocket::new("refuse");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
        });
        let err = list_at(&sock.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::PermissionDenied);
        server.join().unwrap();

        let sock = TempSocket::new("drop-after-handshake");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let _ = framed.read_frame_bytes_before(deadline).unwrap();
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _: RootRequest = framed.read_frame_before(deadline).unwrap();
        });
        let err = list_at(&sock.0).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        server.join().unwrap();

        let sock = TempSocket::new("conflict");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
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
