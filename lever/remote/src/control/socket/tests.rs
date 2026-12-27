// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ipc::{
    cgroup::caller_from_proc_cgroup_under,
    frames::{states_version, version_frame, write_frame},
};
use std::io::{Read, Write};
use std::os::unix::fs::symlink;

#[test]
fn only_the_person_outside_lever_and_the_buses_gets_a_handshake() {
    let uid = current_euid();
    for (person, group) in [
        (uid ^ 1, Some("0::/")),
        (uid, Some("0::/crowbar-lever")),
        (uid, Some("0::/crowbar-lever/lever")),
        (uid, Some("0::/crowbar-lever/threads/t-0123456789ab/child")),
        (uid, Some("0::/crowbar-lever/other")),
        (uid, Some("0::/crowbar-bus/child")),
        (uid, Some("malformed")),
        (uid, None),
    ] {
        let (stream, mut client) = UnixStream::pair().unwrap();
        let result = answer(
            stream,
            person,
            |_, pid| {
                assert_eq!(pid, std::process::id());
                let content = group.ok_or(io::ErrorKind::NotFound)?;
                Ok(caller_from_proc_cgroup_under(content, DEFAULT_LEVER_CGROUP_PATH))
            },
            |_| panic!("a refused peer reached the handler"),
        );
        assert!(result.is_err());
        assert_eq!(client.read(&mut [0]).unwrap(), 0, "{group:?}");
    }
}

#[test]
fn a_person_gets_one_framed_reply_within_the_clients_limit() {
    for reply in [
        Reply::Done,
        Reply::Error {
            message: "x".repeat(MAX_FRAME),
        },
    ] {
        let (stream, client) = UnixStream::pair().unwrap();
        let mut client = FramedStream::from_stream(client, MAX_FRAME);
        let deadline = Instant::now() + Duration::from_secs(10);
        client.write_version_before(VERSION, deadline).unwrap();
        client.write_frame_before(&Request::Status, deadline).unwrap();
        let large = reply != Reply::Done;
        answer(
            stream,
            current_euid(),
            |_, _| Ok(CgroupCaller::Other),
            |request| {
                assert_eq!(request, Request::Status);
                reply
            },
        )
        .unwrap();
        assert!(states_version(
            &client.read_frame_bytes_before(deadline).unwrap(),
            VERSION
        ));
        let received = client.read_frame_before::<Reply>(deadline).unwrap();
        if large {
            assert!(matches!(received, Reply::Error { message } if message.contains("too large")));
        } else {
            assert_eq!(received, Reply::Done);
        }
        assert!(matches!(
            client.read_frame_bytes_before(deadline),
            Err(FrameError::Closed)
        ));
    }
}

#[test]
fn a_wrong_version_or_oversized_request_cannot_reach_the_handler() {
    for version in [VERSION + 1, VERSION] {
        let (stream, mut client) = UnixStream::pair().unwrap();
        client.write_all(&version_frame(version)).unwrap();
        if version == VERSION {
            client.write_all(&u32::MAX.to_be_bytes()).unwrap();
        } else {
            write_frame(&mut client, &Request::Status).unwrap();
        }
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let result = answer(
            stream,
            current_euid(),
            |_, _| Ok(CgroupCaller::Other),
            |_| panic!("invalid frame reached the handler"),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn a_restart_reclaims_only_a_stale_private_socket() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("private");
    let path = directory.join("control");
    let uid = current_euid();
    let listener = bind(&path, uid).unwrap();
    assert_eq!(directory.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
    assert!(bind(&path, uid).is_err());
    drop(listener);
    drop(bind(&path, uid).unwrap());
    fs::remove_file(&path).unwrap();
    fs::write(&path, "keep").unwrap();
    assert!(bind(&path, uid).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
    let alias = root.path().join("alias");
    symlink(&directory, &alias).unwrap();
    assert!(bind(&alias.join("other"), uid).is_err());
    fs::set_permissions(&directory, Permissions::from_mode(0o755)).unwrap();
    assert!(bind(&directory.join("other"), uid).is_err());
}
