// SPDX-License-Identifier: MIT

use crowbar_protocol::settings::SettingsApp;
use std::{
    fs,
    io::Write,
    os::unix::net::UnixListener,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn an_incomplete_reply_cannot_make_the_second_start_open_a_window() {
    let home = tempfile::tempdir().unwrap();
    let path = SettingsApp::StudioSettings.control_socket_path(Some(home.path().into()), 0);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut forwarded = false;
    let mut app = Command::new(env!("CARGO_BIN_EXE_crowbaros-studio-settings"))
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_RUNTIME_DIR", home.path())
        .args(["--page", "sound"])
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
            assert!(line.contains("crowbar-studio-settings://sound"));
            peer.write_all(b"incomplete reply").unwrap();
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
    assert!(message.contains("single-instance exchange failed"), "{message}");
    assert!(path.exists());
}
