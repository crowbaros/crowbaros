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

/// Checks the second process's exit status and access to Fulcrum for each forwarding outcome.
pub fn assert_forwarding(
    binary: &str,
    home: &Path,
    destination: SettingsApp,
    page: &str,
    actions_socket_env: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = destination.control_socket_path(Some(home.into()), 0);
    fs::create_dir_all(path.parent().ok_or("missing runtime directory")?)?;
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    let actions_path = home.join("actions");
    let actions = UnixListener::bind(&actions_path)?;
    actions.set_nonblocking(true)?;
    for (reply, expected) in [
        ("incomplete reply", Some("single-instance exchange failed")),
        (
            "{\"status\":\"error\",\"message\":\"Navigation refused\"}\n",
            Some("Navigation refused"),
        ),
        ("{\"status\":\"ok\",\"outcome\":\"navigated\"}\n", None),
        ("{\"status\":\"ok\",\"outcome\":\"blocked_by_draft\"}\n", None),
    ] {
        let mut forwarded = false;
        let mut app = Command::new(binary)
            .env_clear()
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home)
            .env(actions_socket_env, &actions_path)
            .args(["--page", page])
            .stderr(Stdio::piped())
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut tried_focus = false;
        while app.try_wait()?.is_none() {
            if actions.accept().is_ok() {
                tried_focus = true;
            }
            if let Ok((mut peer, _)) = listener.accept() {
                peer.set_read_timeout(Some(Duration::from_secs(2)))?;
                let line =
                    crowbar_ipc::line::read_bounded_line(&peer, crowbar_protocol::settings::MAX_CONTROL_REQUEST_BYTES)?;
                assert_eq!(
                    serde_json::from_str::<ControlRequest>(&line)?,
                    ControlRequest::Navigate {
                        target: Some(format!("{}{page}", destination.uri_prefix())),
                        trial_invitation: None,
                    }
                );
                peer.write_all(reply.as_bytes())?;
                forwarded = true;
            }
            if Instant::now() >= deadline {
                let _ = app.kill();
                let _ = app.wait();
                panic!("The second Settings instance did not exit after forwarding");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = app.wait_with_output()?;
        assert!(forwarded);
        tried_focus |= actions.accept().is_ok();
        let message = String::from_utf8_lossy(&result.stderr);
        if let Some(expected) = expected {
            assert!(!tried_focus, "Rejected navigation raised the window");
            assert_eq!(result.status.code(), Some(1));
            assert!(message.contains(expected), "{message}");
        } else {
            assert_eq!(result.status.code(), Some(0), "{message}");
            assert!(tried_focus, "Accepted navigation did not try to focus the window");
        }
        assert!(path.exists());
    }
    Ok(())
}
