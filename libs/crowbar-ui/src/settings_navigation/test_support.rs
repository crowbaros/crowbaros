// SPDX-License-Identifier: MIT

use crowbar_protocol::settings::{ControlRequest, SettingsApp};
use std::{
    fs,
    io::Write,
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Checks that a running instance's refusal or incomplete reply stops a second launch.
pub fn assert_failed_forwarding(binary: &str, home: &Path, destination: SettingsApp, page: &str) {
    let path = destination.control_socket_path(Some(home.into()), 0);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    for (reply, expected) in [
        ("incomplete reply", "single-instance exchange failed"),
        (
            "{\"status\":\"error\",\"message\":\"Navigation refused\"}\n",
            "Navigation refused",
        ),
    ] {
        let mut forwarded = false;
        let mut app = Command::new(binary)
            .env_clear()
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home)
            .args(["--page", page])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.try_wait().unwrap().is_none() {
            if let Ok((mut peer, _)) = listener.accept() {
                peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let line =
                    crowbar_ipc::line::read_bounded_line(&peer, crowbar_protocol::settings::MAX_CONTROL_REQUEST_BYTES)
                        .unwrap();
                assert_eq!(
                    serde_json::from_str::<ControlRequest>(&line).unwrap(),
                    ControlRequest::Navigate {
                        target: Some(format!("{}{page}", destination.uri_prefix())),
                        trial_invitation: None,
                    }
                );
                peer.write_all(reply.as_bytes()).unwrap();
                forwarded = true;
            }
            if Instant::now() >= deadline {
                let _ = app.kill();
                let _ = app.wait();
                panic!("Settings started another instance after the navigation failed");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = app.wait_with_output().unwrap();
        assert!(forwarded);
        assert_eq!(result.status.code(), Some(1));
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(message.contains(expected), "{message}");
        assert!(path.exists());
    }
}
