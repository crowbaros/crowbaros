use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;

use serde_json::{Value, json};

use super::desktop_entry::{beside, names_a_folder};
use super::*;
use crate::error::{ActionError, ErrorKind};
use crate::windows::WindowOp;

fn temp_dir() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("cb-apps-").tempdir_in("/tmp").unwrap()
}

#[test]
fn a_declared_action_fits_the_shell_request_limit_including_its_newline() {
    use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, PersonRequest, Request};

    let home = temp_dir();
    let socket = home.path().join("missing.sock");
    let desktop = "/usr/share/applications/editor.desktop";
    let envelope = Request::LaunchAction {
        desktop: desktop.into(),
        action: String::new(),
        activation_token: None,
    };
    let room = MAX_SHELL_REQUEST_BYTES - serde_json::to_vec(&envelope).unwrap().len() - 1;
    for (length, kind) in [(room, ErrorKind::Unavailable), (room + 1, ErrorKind::InvalidInput)] {
        let error = launch_action_at(&socket, Path::new(desktop), "a".repeat(length), None).unwrap_err();
        assert_eq!(error.kind, kind);
    }
    validate_launch_size(&PersonRequest::Launch {
        desktop: desktop.into(),
        args: vec!["a".repeat(MAX_SHELL_REQUEST_BYTES)],
    })
    .unwrap();
}

#[test]
fn the_persons_launcher_entries_are_in_one_folder_below_their_home() {
    assert_eq!(PERSONAL_APPLICATIONS, ".local/share/applications");
    assert_eq!(
        personal_application_dir_in(Path::new("/home/alex")),
        Path::new("/home/alex/.local/share/applications")
    );
    assert_eq!(
        personal_application_dir_in(Path::new("")),
        Path::new(".local/share/applications")
    );
}

#[test]
fn catalog_reads_system_and_personal_entries_respects_masking_locale_visibility_and_mimes() {
    let tmp = temp_dir();
    let personal = tmp.path().join("personal/.local/share/applications");
    let system = tmp.path().join("system/applications");
    fs::create_dir_all(&personal).unwrap();
    fs::create_dir_all(&system).unwrap();

    fs::write(
        system.join("com.crowbaros.Editor.desktop"),
        "[Desktop Entry]\nType=Application\nName=Editor\nName[fr]=Éditeur\\sCrowbar\n\
         Comment=Edit files\nExec=crowbaros-editor %F\n\
         MimeType=text/plain; text/markdown;text/plain;;application/json;\n\
         [Desktop Action New]\nName=Wrong Name\nMimeType=ignored/type;\n",
    )
    .unwrap();
    fs::write(
        system.join("foot.desktop"),
        "[Desktop Entry]\nType=Application\nName=System Foot\nExec=foot\n",
    )
    .unwrap();
    fs::write(
        system.join("masked.desktop"),
        "[Desktop Entry]\nType=Application\nName=Masked App\nExec=masked\n",
    )
    .unwrap();
    fs::write(
        system.join("nodisplay.desktop"),
        "[Desktop Entry]\nType=Application\nName=Hidden Helper\nExec=helper\nNoDisplay=true\n",
    )
    .unwrap();
    fs::write(
        system.join("gnome-only.desktop"),
        "[Desktop Entry]\nType=Application\nName=GNOME Tool\nExec=tool\nOnlyShowIn=GNOME;\n",
    )
    .unwrap();
    fs::write(
        system.join("not-crowbar.desktop"),
        "[Desktop Entry]\nType=Application\nName=Excluded\nExec=ex\nNotShowIn=CrowbarOS;\n",
    )
    .unwrap();
    fs::write(
        system.join("missing-try.desktop"),
        "[Desktop Entry]\nType=Application\nName=Missing Binary\nExec=foo\nTryExec=/usr/bin/no-such-crowbar-binary\n",
    )
    .unwrap();
    fs::write(
        system.join("relative-try.desktop"),
        "[Desktop Entry]\nType=Application\nName=Relative Try\nExec=foo\nTryExec=bin/tool\n",
    )
    .unwrap();

    fs::write(
        personal.join("foot.desktop"),
        "[Desktop Entry]\nType=Application\nName=My Foot\nComment=Personal terminal\nExec=foot\nOnlyShowIn=CrowbarOS;\n",
    )
    .unwrap();
    fs::write(
        personal.join("masked.desktop"),
        "[Desktop Entry]\nType=Application\nName=Masked App\nExec=masked\nHidden=true\n",
    )
    .unwrap();
    fs::write(
        personal.join("browser.desktop"),
        "[Desktop Entry]\nType=Application\nName=My Browser\nExec=browser %U\n\
         MimeType=x-scheme-handler/http;x-scheme-handler/https;\n",
    )
    .unwrap();
    let outside = tmp.path().join("outside.desktop");
    fs::write(
        &outside,
        "[Desktop Entry]\nType=Application\nName=Symlinked Editor\nExec=fake\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, personal.join("com.crowbaros.Editor.desktop")).unwrap();
    let linked = personal.join("hardlinked.desktop");
    fs::write(
        &linked,
        "[Desktop Entry]\nType=Application\nName=Hardlinked\nExec=fake\n",
    )
    .unwrap();
    fs::hard_link(&linked, tmp.path().join("hardlinked-second")).unwrap();

    let list = list_in(Some(&personal), std::slice::from_ref(&system), "fr_CA");
    let ids: Vec<&str> = list.apps.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["browser.desktop", "foot.desktop", "com.crowbaros.Editor.desktop"]);

    let browser = &list.apps[0];
    assert_eq!(browser.mime_types, ["x-scheme-handler/http", "x-scheme-handler/https"]);

    let foot = &list.apps[1];
    assert_eq!(foot.name, "My Foot");
    assert_eq!(foot.description, "Personal terminal");

    let editor = &list.apps[2];
    assert_eq!(editor.name, "Éditeur Crowbar");
    assert_eq!(editor.description, "Edit files");
    assert_eq!(editor.mime_types, ["text/plain", "text/markdown", "application/json"]);
}

#[test]
fn start_resolves_relative_files_validates_links_and_handles_errors() {
    let tmp = temp_dir();
    let apps_dir = tmp.path().join("applications");
    let work_dir = tmp.path().join("project");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::create_dir_all(&work_dir).unwrap();
    let editor_path = apps_dir.join("com.crowbaros.Editor.desktop");
    fs::write(
        &editor_path,
        "[Desktop Entry]\nType=Application\nName=Editor\nExec=crowbaros-editor %F\n",
    )
    .unwrap();
    let browser_path = apps_dir.join("browser.desktop");
    fs::write(
        &browser_path,
        "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser %U\n",
    )
    .unwrap();
    let foot_path = apps_dir.join("foot.desktop");
    fs::write(&foot_path, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\n").unwrap();
    let escaped_path = apps_dir.join("escaped.desktop");
    fs::write(
        &escaped_path,
        "[Desktop Entry]\nType=Application\nName=Escaped\nExec=app %%u\n",
    )
    .unwrap();
    let dbus_path = apps_dir.join("dbus.desktop");
    fs::write(
        &dbus_path,
        "[Desktop Entry]\nType=Application\nName=DBus App\nDBusActivatable=true\n",
    )
    .unwrap();

    let sock = tmp.path().join("launcher.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in [
            json!({"ok": true}),
            json!({"ok": true}),
            json!({"ok": true}),
            json!({"ok": true}),
            json!({"ok": false, "error": "The application failed to launch: gio: Only the person took longer than"}),
            json!({"ok": true}),
        ] {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            requests.push(serde_json::from_str::<Value>(&line).unwrap());
            let mut raw = serde_json::to_vec(&reply).unwrap();
            raw.push(b'\n');
            (&stream).write_all(&raw).unwrap();
        }
        requests
    });

    let started = start_with(
        &AppsStartArgs {
            id: "com.crowbaros.Editor.desktop".into(),
            files: vec!["notes.md".into(), "/etc/hosts".into()],
            link: None,
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap();
    assert_eq!(
        started,
        AppStartResult {
            id: "com.crowbaros.Editor.desktop".into(),
            name: "Editor".into(),
            started: true,
            started_for: StartFor::Person,
        }
    );

    let started_link = start_with(
        &AppsStartArgs {
            id: "browser.desktop".into(),
            files: Vec::new(),
            link: Some("https://example.org/docs".into()),
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap();
    assert!(started_link.started);

    assert!(
        start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: Some("file:///tmp/notes.md".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap()
        .started
    );
    assert!(
        start_with(
            &AppsStartArgs {
                id: "dbus.desktop".into(),
                files: Vec::new(),
                link: Some("https://example.org/dbus".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap()
        .started
    );

    let refused = start_with(
        &AppsStartArgs {
            id: "com.crowbaros.Editor.desktop".into(),
            files: Vec::new(),
            link: None,
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap_err();
    assert_eq!(refused.kind, ErrorKind::IoError);
    assert!(
        refused.message.contains("gio: Only the person took longer than"),
        "{}",
        refused.message
    );

    start_with(
        &AppsStartArgs {
            id: "foot.desktop".into(),
            files: vec!["notes.md".into()],
            link: None,
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap();

    let requests = server.join().unwrap();
    assert_eq!(
        requests[0],
        json!({
            "op": "launch",
            "desktop": editor_path.to_str().unwrap(),
            "args": [work_dir.join("notes.md").to_str().unwrap(), "/etc/hosts"]
        })
    );
    assert_eq!(
        requests[1],
        json!({
            "op": "launch",
            "desktop": browser_path.to_str().unwrap(),
            "args": ["https://example.org/docs"]
        })
    );
    assert_eq!(
        requests[2],
        json!({
            "op": "launch",
            "desktop": editor_path.to_str().unwrap(),
            "args": ["file:///tmp/notes.md"]
        })
    );
    assert_eq!(
        requests[3],
        json!({
            "op": "launch",
            "desktop": dbus_path.to_str().unwrap(),
            "args": ["https://example.org/dbus"]
        })
    );
    assert_eq!(
        requests[4],
        json!({
            "op": "launch",
            "desktop": editor_path.to_str().unwrap()
        })
    );
    assert_eq!(
        requests[5],
        json!({
            "op": "launch",
            "desktop": foot_path.to_str().unwrap(),
            "args": [work_dir.join("notes.md").to_str().unwrap()]
        })
    );

    let link_on_file_only = start_with(
        &AppsStartArgs {
            id: "com.crowbaros.Editor.desktop".into(),
            files: Vec::new(),
            link: Some("https://example.org/docs".into()),
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap_err();
    assert_eq!(link_on_file_only.kind, ErrorKind::InvalidInput);
    assert!(
        link_on_file_only.message.contains("does not accept links"),
        "{}",
        link_on_file_only.message
    );

    for id in ["foot.desktop", "escaped.desktop"] {
        let err = start_with(
            &AppsStartArgs {
                id: id.into(),
                files: Vec::new(),
                link: Some("https://example.org".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{id}");
    }

    let big_files: Vec<String> = (0..24).map(|i| format!("/tmp/{i:02}-{}", "a".repeat(3000))).collect();
    let oversized_req = start_with(
        &AppsStartArgs {
            id: "com.crowbaros.Editor.desktop".into(),
            files: big_files,
            link: None,
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &tmp.path().join("never-contacted.sock"),
    )
    .unwrap_err();
    assert_eq!(oversized_req.kind, ErrorKind::InvalidInput);
    assert!(
        oversized_req.message.contains("launcher limit"),
        "{}",
        oversized_req.message
    );

    let unknown = start_with(
        &AppsStartArgs {
            id: "com.crowbaros.Editor".into(),
            files: Vec::new(),
            link: None,
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap_err();
    assert_eq!(unknown.kind, ErrorKind::InvalidInput);
    assert!(
        unknown.message.contains("com.crowbaros.Editor.desktop"),
        "{}",
        unknown.message
    );

    let bad_link = start_with(
        &AppsStartArgs {
            id: "browser.desktop".into(),
            files: Vec::new(),
            link: Some("not-a-uri".into()),
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap_err();
    assert_eq!(bad_link.kind, ErrorKind::InvalidInput);

    let both = start_with(
        &AppsStartArgs {
            id: "browser.desktop".into(),
            files: vec!["notes.md".into()],
            link: Some("https://example.org".into()),
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &sock,
    )
    .unwrap_err();
    assert_eq!(both.kind, ErrorKind::InvalidInput);

    let missing = start_with(
        &AppsStartArgs {
            id: "com.crowbaros.Editor.desktop".into(),
            files: Vec::new(),
            link: None,
            start_for: None,
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        &work_dir,
        &tmp.path().join("missing.sock"),
    )
    .unwrap_err();
    assert_eq!(missing.kind, ErrorKind::Unavailable);
    assert!(missing.message.contains("launcher service"), "{}", missing.message);
}

#[test]
fn cli_link_detection_distinguishes_uris_from_local_paths() {
    assert!(looks_like_cli_link("https://example.org"));
    assert!(looks_like_cli_link("http://example.org/a?b=1"));
    assert!(looks_like_cli_link("file:///tmp/a.txt"));
    assert!(looks_like_cli_link("mailto:person@example.org"));
    assert!(!looks_like_cli_link("/home/person/file.txt"));
    assert!(!looks_like_cli_link("./notes.md"));
    assert!(!looks_like_cli_link("../notes.md"));
    assert!(!looks_like_cli_link("~/notes.md"));
    assert!(!looks_like_cli_link("notes.md"));
    assert!(!looks_like_cli_link("foo:bar.txt"));
}

#[test]
fn try_exec_path_helpers_enforce_folder_and_relative_target_rules() {
    assert_eq!(
        beside(Path::new("/usr/bin"), Path::new("../lib/foo/foo")),
        Some("/usr/lib/foo/foo".into())
    );
    assert_eq!(beside(Path::new("/usr/bin"), Path::new("../../../etc")), None);
    assert_eq!(beside(Path::new("/usr/bin"), Path::new("x/../y")), None);
    assert!(names_a_folder(Path::new("../lib/app/")));
    assert!(names_a_folder(Path::new("/usr/lib/app/.")));
    assert!(!names_a_folder(Path::new("../lib/app/app")));
}

struct Answering;

impl crate::windows::WindowsPort for Answering {
    fn list(&self) -> Result<crate::windows::Answer<crate::windows::WindowList>, ActionError> {
        Err(ActionError::internal("not listed here"))
    }

    fn perform(&self, op: &WindowOp) -> Result<crate::windows::Answer<()>, ActionError> {
        assert_eq!(*op, WindowOp::StartingApp);
        Ok(crate::windows::Answer::Done(()))
    }
    fn close(&self, _window: &str) -> Result<crate::windows::Answer<crate::windows::CloseOutcome>, ActionError> {
        Err(ActionError::internal("not closed here"))
    }
}

#[test]
fn a_threads_failed_launch_says_what_gio_said_in_the_apps_log() {
    let tmp = temp_dir();
    let apps_dir = tmp.path().join("applications");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::write(
        apps_dir.join("gone.desktop"),
        "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\n",
    )
    .unwrap();
    let gio = tmp.path().join("gio");
    fs::write(
        &gio,
        "#!/bin/sh\necho 'an app writing as it runs'\necho 'gio: Failed to execute child process \u{201c}gone\u{201d}' >&2\nexit 2\n",
    )
    .unwrap();
    fs::set_permissions(&gio, fs::Permissions::from_mode(0o755)).unwrap();
    let log = tmp.path().join("apps.log");
    fs::write(&log, "gio: an earlier failure that is not this one\n").unwrap();

    let err = start_as(
        &AppsStartArgs {
            id: "gone.desktop".into(),
            files: Vec::new(),
            link: None,
            start_for: None,
        },
        &Caller::Thread {
            id: "t-1".into(),
            socket: tmp.path().join("thread"),
        },
        None,
        std::slice::from_ref(&apps_dir),
        "en_US",
        tmp.path(),
        &Launch {
            launcher_socket: &tmp.path().join("no-launcher"),
            windows: &Answering,
            gio: &gio,
            apps_output: &log,
            apps_log: &log,
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::IoError);
    assert_eq!(
        err.message,
        "The application failed to launch: gio: Failed to execute child process \u{201c}gone\u{201d}"
    );
}

#[test]
fn a_launch_that_exits_is_waited_for_and_one_still_running_at_the_deadline_is_killed_and_reaped() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let run = |script: &str| {
        Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .spawn()
            .unwrap()
    };

    let mut done = run("exit 0");
    let Ok(LaunchEnd::Exited(status)) = wait_for_launch(&mut done, Duration::from_secs(30)) else {
        panic!("a launch that exits must be reported as exited");
    };
    assert!(status.success());

    let mut failed = run("sleep 0.1; exit 3");
    let Ok(LaunchEnd::Exited(status)) = wait_for_launch(&mut failed, Duration::from_secs(30)) else {
        panic!("a launch that fails must be reported as exited");
    };
    assert_eq!(status.code(), Some(3));

    let mut stuck = run("exec sleep 600");
    let began = Instant::now();
    assert_eq!(
        wait_for_launch(&mut stuck, Duration::from_millis(60)).unwrap(),
        LaunchEnd::TimedOut
    );
    assert!(began.elapsed() >= Duration::from_millis(60));
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_eq!(stuck.try_wait().unwrap().and_then(|status| status.signal()), Some(9));
}
