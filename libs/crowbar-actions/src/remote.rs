// SPDX-License-Identifier: MIT

use crate::{ActionError, text::printable};
use crowbar_ipc::{
    current_euid,
    frames::{FrameError, FramedStream},
    peer_uid,
};
use crowbar_protocol::remote::{
    Scopes,
    auth::{DeviceList, PairingGrant},
    control::{MAX_FRAME, MAX_NAME_BYTES, Reply, Request, Status, VERSION, socket_for_caller},
};
use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind as IoErrorKind,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteArgs {}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteEnableArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemotePairArgs {
    #[serde(default = "default_scopes")]
    pub scopes: Scopes,
}

fn default_scopes() -> Scopes {
    Scopes::PAIRING
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteRevokeArgs {
    pub id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteNameArgs {
    pub name: String,
}

fn unexpected() -> ActionError {
    ActionError::io(
        "Could not read the remote access reply. Check Studio Settings or run crowbar remote status before trying again.",
    )
}

const CONTROL_TIMEOUT: Duration = Duration::from_secs(35);

fn exchange(path: &Path, uid: u32, request: &Request) -> Result<Reply, ActionError> {
    let deadline = Instant::now() + CONTROL_TIMEOUT;
    let mut stream = FramedStream::connect_before(path, MAX_FRAME, deadline).map_err(|_| {
        ActionError::unavailable("Could not reach remote access. Check that the crowbar-remote service is running.")
    })?;
    if peer_uid(&stream).ok() != Some(uid) {
        return Err(ActionError::permission_denied(
            "The remote access service must run under your account.",
        ));
    }
    stream.handshake_before(VERSION, deadline).map_err(|error| {
        let refused = matches!(error, FrameError::Closed)
            || matches!(error, FrameError::Io(ref e) if matches!(e.kind(), IoErrorKind::BrokenPipe | IoErrorKind::ConnectionReset | IoErrorKind::PermissionDenied));
        if refused {
            ActionError::permission_denied("Open Studio Settings or a terminal from your desktop to manage remote access.")
        } else if matches!(error, FrameError::TimedOut) {
            ActionError::unavailable("Remote access is busy. Try again in a moment.")
        } else {
            unexpected()
        }
    })?;
    let deadline = Instant::now() + CONTROL_TIMEOUT;
    stream.write_frame_before(request, deadline).map_err(|_| unexpected())?;
    let response = stream
        .read_secret_frame_before(MAX_FRAME, deadline)
        .map_err(|_| unexpected())?;
    match serde_json::from_slice(response.as_bytes()).map_err(|_| unexpected())? {
        Reply::Error { message } => Err(ActionError::unavailable(printable(&message))),
        reply => Ok(reply),
    }
}

fn ask(request: Request) -> Result<Reply, ActionError> {
    let uid = current_euid();
    exchange(&socket_for_caller(uid), uid, &request)
}

fn change(request: Request) -> Result<(), ActionError> {
    match ask(request)? {
        Reply::Done => Ok(()),
        _ => Err(unexpected()),
    }
}

/// Turn on remote access with Tailscale Serve.
pub fn enable(args: &RemoteEnableArgs) -> Result<(), ActionError> {
    if args.port == Some(0) {
        return Err(ActionError::invalid_input("Choose an HTTPS port from 1 to 65535."));
    }
    change(Request::Enable { port: args.port })
}

/// Turn off remote access and remove its HTTPS route.
pub fn disable(_: &RemoteArgs) -> Result<(), ActionError> {
    change(Request::Disable)
}

/// Read this machine's identity, remote access state and Tailscale diagnostics.
pub fn status(_: &RemoteArgs) -> Result<Status, ActionError> {
    match ask(Request::Status)? {
        Reply::Status(status) => Ok(status),
        _ => Err(unexpected()),
    }
}

/// Issue a single-use grant. Only display the answer to the person pairing the device.
pub fn pair(args: &RemotePairArgs) -> Result<PairingGrant, ActionError> {
    let scopes = args.scopes;
    if scopes.is_empty() || scopes != scopes.narrow(scopes) {
        return Err(ActionError::invalid_input(
            "Choose at least one scope from lever:read, lever:operate, lever:secrets and remote:manage.",
        ));
    }
    match ask(Request::Pair { scopes })? {
        Reply::Paired(grant) => Ok(grant),
        _ => Err(unexpected()),
    }
}

/// Build the private, single-use link for a pairing QR code or the clipboard.
pub fn pairing_link(grant: &PairingGrant) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("host", &grant.origin)
        .append_pair("code", grant.grant.as_str())
        .finish();
    format!("crowbar://pair?{query}")
}

/// List paired devices without their credentials.
pub fn devices(_: &RemoteArgs) -> Result<DeviceList, ActionError> {
    match ask(Request::Devices)? {
        Reply::Devices(devices) => Ok(devices),
        _ => Err(unexpected()),
    }
}

/// Disconnect a device and revoke its access.
pub fn revoke(args: &RemoteRevokeArgs) -> Result<(), ActionError> {
    if args.id.is_empty()
        || !args
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(ActionError::invalid_input(
            "Give a device ID from crowbar remote devices.",
        ));
    }
    change(Request::Revoke { id: args.id.clone() })
}

/// Set the name paired devices see.
pub fn name(args: &RemoteNameArgs) -> Result<(), ActionError> {
    let name = args.name.trim();
    if name.is_empty() || name.len() > MAX_NAME_BYTES || args.name.chars().any(char::is_control) {
        return Err(ActionError::invalid_input(format!(
            "Give a machine name of up to {MAX_NAME_BYTES} bytes on one line."
        )));
    }
    change(Request::Name { name: name.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;
    use crowbar_ipc::frames;
    use std::{io::Read, os::unix::net::UnixListener};

    #[test]
    fn remote_checks_the_service_uid_before_sending_anything() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control");
        let listener = UnixListener::bind(&path).unwrap();
        let error = exchange(&path, current_euid() ^ 1, &Request::Enable { port: None }).unwrap_err();
        assert_eq!(error.kind, ErrorKind::PermissionDenied);
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(stream.read(&mut [0u8]).unwrap(), 0);
    }

    #[test]
    fn remote_waits_for_a_slow_status_check_ahead_of_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control");
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::scope(|scope| {
            let client = scope.spawn(|| exchange(&path, current_euid(), &Request::Devices));
            let (mut stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(3200));
            if frames::state_version(&mut stream, VERSION, MAX_FRAME).is_ok() {
                assert_eq!(
                    frames::read_frame::<Request>(&mut stream, MAX_FRAME).unwrap(),
                    Request::Devices
                );
                frames::write_frame(&mut stream, &Reply::Devices(DeviceList { devices: Vec::new() })).unwrap();
            }
            assert_eq!(
                client.join().unwrap().unwrap(),
                Reply::Devices(DeviceList { devices: Vec::new() })
            );
        });
    }

    #[test]
    fn remote_keeps_a_refusal_before_the_handshake_distinct_from_a_busy_service() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control");
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::scope(|scope| {
            let client = scope.spawn(|| exchange(&path, current_euid(), &Request::Status));
            drop(listener.accept().unwrap());
            let error = client.join().unwrap().unwrap_err();
            assert_eq!(error.kind, ErrorKind::PermissionDenied);
            assert!(error.message.contains("Studio Settings"));
        });
    }

    #[test]
    fn a_missing_reply_offers_a_status_check_from_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control");
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::scope(|scope| {
            let client = scope.spawn(|| exchange(&path, current_euid(), &Request::Disable));
            let (mut stream, _) = listener.accept().unwrap();
            frames::state_version(&mut stream, VERSION, MAX_FRAME).unwrap();
            assert_eq!(
                frames::read_frame::<Request>(&mut stream, MAX_FRAME).unwrap(),
                Request::Disable
            );
            drop(stream);
            let error = client.join().unwrap().unwrap_err();
            assert!(error.message.contains("Studio Settings"));
            assert!(error.message.contains("crowbar remote status"));
        });
    }

    #[test]
    fn remote_uses_the_versioned_socket_and_surfaces_a_refusal() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control");
        let listener = UnixListener::bind(&path).unwrap();
        let request = Request::Pair {
            scopes: Scopes::READ_ONLY,
        };
        std::thread::scope(|scope| {
            let client = scope.spawn(|| exchange(&path, current_euid(), &request));
            let (mut stream, _) = listener.accept().unwrap();
            frames::state_version(&mut stream, VERSION, MAX_FRAME).unwrap();
            assert_eq!(frames::read_frame::<Request>(&mut stream, MAX_FRAME).unwrap(), request);
            frames::write_frame(
                &mut stream,
                &Reply::Error {
                    message: "Enable remote access first.".into(),
                },
            )
            .unwrap();
            assert_eq!(
                client.join().unwrap().unwrap_err().message,
                "Enable remote access first."
            );
        });
    }
}
