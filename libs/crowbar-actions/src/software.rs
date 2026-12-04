// SPDX-License-Identifier: MIT
//! Void package OS actions (`software install`, `software remove`,
//! `software update`, ADR 0049 & ADR 0054).

use crate::error::ActionError;
use crate::root_helper;
use crowbar_ipc::root_helper::{OutputStream, is_valid_xbps_package_name};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::Path;

const MAX_PACKAGES: usize = 64;

/// Arguments for `software install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareInstallArgs {
    pub packages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
}

/// Arguments for `software remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareRemoveArgs {
    pub packages: Vec<String>,
}

/// Empty arguments object for `software update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareUpdateArgs {}

/// Result returned after a Void package transaction succeeds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftwareResult {
    pub action: String,
    #[serde(default)]
    pub packages: Vec<String>,
    pub exit_code: i32,
}

fn validate_packages(packages: &[String], action: &str) -> Result<(), ActionError> {
    if packages.is_empty() || packages.len() > MAX_PACKAGES {
        return Err(ActionError::invalid_input(format!(
            "Action '{action}' takes between 1 and {MAX_PACKAGES} package names."
        )));
    }
    for name in packages {
        if !is_valid_xbps_package_name(name) {
            return Err(ActionError::invalid_input(format!(
                "Invalid XBPS package name '{name}'."
            )));
        }
    }
    Ok(())
}

/// Installs one or more Void packages through Base's root helper behind
/// Fulcrum's ask, streaming XBPS output chunks directly to `on_output`.
pub fn install(
    packages: &[String],
    sync: Option<bool>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    install_at(&root_helper::default_socket_path(), packages, sync, on_output)
}

/// Same as [`install`] targeting an explicit root helper socket path.
pub fn install_at(
    socket: &Path,
    packages: &[String],
    sync: Option<bool>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    validate_packages(packages, "software install")?;
    let mut map = Map::new();
    map.insert("packages".into(), json!(packages));
    if let Some(sync) = sync {
        map.insert("sync".into(), Value::Bool(sync));
    }
    let value = root_helper::run_action_streaming(socket, "software", "install", Value::Object(map), on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software install result from root helper: {e}")))
}

/// Removes one or more Void packages recursively through Base's root helper
/// behind Fulcrum's ask, streaming XBPS output chunks directly to `on_output`.
pub fn remove(packages: &[String], on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    remove_at(&root_helper::default_socket_path(), packages, on_output)
}

/// Same as [`remove`] targeting an explicit root helper socket path.
pub fn remove_at(
    socket: &Path,
    packages: &[String],
    on_output: impl FnMut(OutputStream, &str),
) -> Result<SoftwareResult, ActionError> {
    validate_packages(packages, "software remove")?;
    let value =
        root_helper::run_action_streaming(socket, "software", "remove", json!({ "packages": packages }), on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software remove result from root helper: {e}")))
}

/// Applies available Void system updates (`xbps-install -Suy`) through Base's
/// root helper behind Fulcrum's ask, streaming output directly to `on_output`.
pub fn update(on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    update_at(&root_helper::default_socket_path(), on_output)
}

/// Same as [`update`] targeting an explicit root helper socket path.
pub fn update_at(socket: &Path, on_output: impl FnMut(OutputStream, &str)) -> Result<SoftwareResult, ActionError> {
    let value = root_helper::run_action_streaming(socket, "software", "update", json!({}), on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable software update result from root helper: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootReply, RootRequest};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp").join(format!("cb-act-sw-{}-{label}-{id}.sock", std::process::id()));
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
    fn install_streams_output_and_returns_typed_result() {
        let sock = TempSocket::new("install");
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
                        thing: "software".into(),
                        act: "install".into(),
                        args: json!({ "packages": ["ripgrep"] }),
                    },
                    thread_id: None,
                }
            );
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "Installing ripgrep...\n".into(),
                    },
                    deadline,
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({
                            "action": "install",
                            "packages": ["ripgrep"],
                            "exit_code": 0
                        }),
                    },
                    deadline,
                )
                .unwrap();
        });

        let mut chunks = Vec::new();
        let res = install_at(&sock.0, &["ripgrep".into()], None, |stream, text| {
            chunks.push((stream, text.to_string()));
        })
        .unwrap();
        server.join().unwrap();
        assert_eq!(res.action, "install");
        assert_eq!(res.packages, vec!["ripgrep"]);
        assert_eq!(res.exit_code, 0);
        assert_eq!(chunks, vec![(OutputStream::Stdout, "Installing ripgrep...\n".into())]);
    }

    #[test]
    fn rejects_invalid_package_names_locally() {
        let missing = TempSocket::new("invalid");
        let err = install_at(&missing.0, &["--repository".into()], None, |_, _| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        let err = remove_at(&missing.0, &[], |_, _| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
    }
}
