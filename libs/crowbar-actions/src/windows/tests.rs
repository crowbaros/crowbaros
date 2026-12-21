use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;

use super::*;
use crate::error::ErrorKind;

/// A fake Fulcrum that answers from a script and records what it was asked.
struct FakeWindows {
    list: Result<Answer<WindowList>, ActionError>,
    op: Result<Answer<()>, ActionError>,
    close: Result<Answer<CloseOutcome>, ActionError>,
    seen: RefCell<Vec<WindowOp>>,
    closed: RefCell<Vec<String>>,
    listed: RefCell<usize>,
}

impl FakeWindows {
    fn answering(op: Answer<()>) -> Self {
        Self {
            list: Ok(Answer::Done(sample_list())),
            op: Ok(op),
            close: Ok(Answer::Done(CloseOutcome::Closed)),
            seen: RefCell::new(Vec::new()),
            closed: RefCell::new(Vec::new()),
            listed: RefCell::new(0),
        }
    }
}

impl WindowsPort for FakeWindows {
    fn list(&self) -> Result<Answer<WindowList>, ActionError> {
        *self.listed.borrow_mut() += 1;
        self.list.clone()
    }

    fn perform(&self, op: &WindowOp) -> Result<Answer<()>, ActionError> {
        self.seen.borrow_mut().push(op.clone());
        self.op.clone()
    }

    fn close(&self, window: &str) -> Result<Answer<CloseOutcome>, ActionError> {
        self.closed.borrow_mut().push(window.to_string());
        self.close.clone()
    }
}

fn sample_list() -> WindowList {
    WindowList {
        workspace: 2,
        windows: vec![
            WindowInfo {
                id: "0x2a".into(),
                app_id: "foot".into(),
                title: "~".into(),
                workspace: 2,
                display: Some("HDMI-A-1".into()),
                focused: true,
                minimized: false,
                geometry: None,
            },
            WindowInfo {
                id: "0x2b".into(),
                app_id: "com.crowbaros.Editor".into(),
                title: "notes.md".into(),
                workspace: 2,
                display: Some("HDMI-A-1".into()),
                focused: false,
                minimized: true,
                geometry: None,
            },
        ],
    }
}

fn refused<T>(reason: u32, message: &str) -> Answer<T> {
    Answer::Refused(Refusal {
        reason,
        message: message.into(),
    })
}

#[test]
fn each_action_sends_one_request_and_echoes_what_it_did() {
    let port = FakeWindows::answering(Answer::Done(()));
    assert_eq!(list(&port).unwrap(), sample_list());
    assert_eq!(
        show_workspace(&port, &WorkspacesShowArgs { workspace: 3 }).unwrap(),
        WorkspaceShown {
            workspace: 3,
            shown: true
        }
    );
    assert_eq!(
        move_window(
            &port,
            &WindowsMoveArgs {
                window: "0x2a".into(),
                workspace: 9
            }
        )
        .unwrap(),
        WindowMoved {
            window: "0x2a".into(),
            workspace: 9,
            moved: true
        }
    );
    assert!(
        focus_window(&port, &WindowsFocusArgs { window: "0x1".into() })
            .unwrap()
            .focused
    );
    assert_eq!(
        minimize_window(&port, &WindowsMinimizeArgs { window: "0x2a".into() }).unwrap(),
        WindowMinimized {
            window: "0x2a".into(),
            minimized: true
        }
    );
    assert_eq!(
        unminimize_window(&port, &WindowsUnminimizeArgs { window: "0x2b".into() }).unwrap(),
        WindowUnminimized {
            window: "0x2b".into(),
            unminimized: true
        }
    );
    assert_eq!(
        close_window(
            &port,
            &WindowsCloseArgs {
                window: "0xffffffffffffffff".into()
            }
        )
        .unwrap(),
        WindowCloseAnswer {
            window: "0xffffffffffffffff".into(),
            closed: true,
            dialog: None
        }
    );
    assert_eq!(
        *port.seen.borrow(),
        vec![
            WindowOp::ShowWorkspace { workspace: 3 },
            WindowOp::MoveWindow {
                window: "0x2a".into(),
                workspace: 9
            },
            WindowOp::FocusWindow { window: "0x1".into() },
            WindowOp::MinimizeWindow { window: "0x2a".into() },
            WindowOp::UnminimizeWindow { window: "0x2b".into() },
        ]
    );
    assert_eq!(*port.closed.borrow(), vec!["0xffffffffffffffff".to_string()]);
}

#[test]
fn focus_app_window_prefers_person_workspace_and_returns_none_when_absent() {
    let mut port = FakeWindows::answering(Answer::Done(()));
    port.list = Ok(Answer::Done(WindowList {
        workspace: 1,
        windows: vec![
            WindowInfo {
                id: "0x10".into(),
                app_id: "com.crowbaros.StudioSettings".into(),
                title: "Studio Settings".into(),
                workspace: AGENT_WORKSPACE,
                display: None,
                focused: false,
                minimized: false,
                geometry: None,
            },
            WindowInfo {
                id: "0x20".into(),
                app_id: "com.crowbaros.StudioSettings".into(),
                title: "Studio Settings".into(),
                workspace: 2,
                display: None,
                focused: false,
                minimized: true,
                geometry: None,
            },
        ],
    }));

    let focused = focus_app_window(&port, "com.crowbaros.StudioSettings").unwrap();
    assert_eq!(
        focused,
        Some(WindowFocused {
            window: "0x20".into(),
            focused: true,
        })
    );
    assert_eq!(focus_app_window(&port, "com.crowbaros.LeverSettings").unwrap(), None);
}

#[test]
fn a_launch_from_the_shell_brings_a_running_app_out_of_an_agents_workspace() {
    let window = |id: &str, workspace: u32, display: Option<&str>, minimized: bool| WindowInfo {
        id: id.into(),
        app_id: "com.crowbaros.LeverSettings".into(),
        title: "Lever Settings".into(),
        workspace,
        display: display.map(str::to_string),
        focused: false,
        minimized,
        geometry: None,
    };
    let token = ("XDG_ACTIVATION_TOKEN", "0123456789abcdef");
    let thread = ("CROWBAR_THREAD_ID", "t-1");
    let unseen = window("0x10", AGENT_WORKSPACE, None, false);
    let hidden = window("0x10", AGENT_WORKSPACE, None, true);
    let visited = window("0x10", AGENT_WORKSPACE, Some("DP-1"), false);
    let elsewhere = window("0x20", 5, Some("DP-1"), true);
    for (windows, env, moved, focused) in [
        (vec![unseen.clone()], vec![token], true, "0x10"),
        (vec![hidden], vec![token], true, "0x10"),
        (vec![visited], vec![token], false, "0x10"),
        (vec![unseen.clone(), elsewhere], vec![token], false, "0x20"),
        (vec![unseen.clone()], vec![], false, "0x10"),
        (vec![unseen.clone()], vec![("XDG_ACTIVATION_TOKEN", "")], false, "0x10"),
        (vec![unseen], vec![token, thread], false, "0x10"),
    ] {
        let mut port = FakeWindows::answering(Answer::Done(()));
        let case = format!("{windows:?} {env:?}");
        port.list = Ok(Answer::Done(WindowList { workspace: 3, windows }));
        let var = |name: &str| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        };
        let shown = show_running_app(&port, "com.crowbaros.LeverSettings", var).unwrap();
        assert_eq!(shown.unwrap().window, focused, "{case}");
        let mut expected = vec![WindowOp::FocusWindow { window: focused.into() }];
        if moved {
            expected.insert(
                0,
                WindowOp::MoveWindow {
                    window: focused.into(),
                    workspace: 3,
                },
            );
        }
        assert_eq!(*port.seen.borrow(), expected, "{case}");
        assert_eq!(
            show_running_app(&port, "com.crowbaros.StudioSettings", var).unwrap(),
            None
        );
    }
}

#[test]
fn a_running_app_that_cannot_be_moved_is_still_focused() {
    let mut port = FakeWindows::answering(Answer::Done(()));
    port.op = Err(ActionError::unavailable("no"));
    let mut listed = sample_list();
    listed.windows.truncate(1);
    listed.windows[0].workspace = AGENT_WORKSPACE;
    listed.windows[0].display = None;
    port.list = Ok(Answer::Done(listed));
    let var = |name: &str| (name == "XDG_ACTIVATION_TOKEN").then(|| OsString::from("0123456789abcdef"));
    assert!(show_running_app(&port, "foot", var).is_err());
    let focus = WindowOp::FocusWindow { window: "0x2a".into() };
    assert_eq!(port.seen.borrow().last(), Some(&focus));
}

#[test]
fn a_close_says_whether_the_window_is_still_open_and_names_its_dialog() {
    let args = WindowsCloseArgs { window: "0x2a".into() };
    let mut port = FakeWindows::answering(Answer::Done(()));
    port.close = Ok(Answer::Done(CloseOutcome::StillOpen {
        dialog: Some("0x2b".into()),
    }));
    assert_eq!(
        close_window(&port, &args).unwrap(),
        WindowCloseAnswer {
            window: "0x2a".into(),
            closed: false,
            dialog: Some("0x2b".into())
        }
    );
    port.close = Ok(Answer::Done(CloseOutcome::StillOpen { dialog: None }));
    assert_eq!(
        close_window(&port, &args).unwrap(),
        WindowCloseAnswer {
            window: "0x2a".into(),
            closed: false,
            dialog: None
        }
    );
    port.close = Ok(refused(crowbar_windows_op_v1::reason::TYPING, "the person is typing"));
    assert_eq!(close_window(&port, &args).unwrap_err().kind, ErrorKind::Conflict);
}

#[test]
fn bad_workspaces_and_window_ids_are_refused_before_anything_is_sent() {
    let port = FakeWindows::answering(Answer::Done(()));
    for workspace in [0, 10, u32::MAX] {
        let err = show_workspace(&port, &WorkspacesShowArgs { workspace }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{workspace}");
    }
    for window in [
        "",
        "0x",
        "2a",
        "0X2a",
        "0x2A",
        "0x2g",
        " 0x2",
        "0x2 ",
        "0x00000000000000001",
    ] {
        let err = focus_window(&port, &WindowsFocusArgs { window: window.into() }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{window:?}");
        let err = minimize_window(&port, &WindowsMinimizeArgs { window: window.into() }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{window:?}");
        let err = unminimize_window(&port, &WindowsUnminimizeArgs { window: window.into() }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{window:?}");
        let err = close_window(&port, &WindowsCloseArgs { window: window.into() }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{window:?}");
    }
    let err = move_window(
        &port,
        &WindowsMoveArgs {
            window: "0x2".into(),
            workspace: 0,
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(port.seen.borrow().is_empty());
}

#[test]
fn fulcrums_refusals_map_to_error_kinds_and_keep_its_message() {
    use crowbar_windows_op_v1::reason;
    let cases = [
        (reason::LOCKED, ErrorKind::Unavailable),
        (reason::TYPING, ErrorKind::Conflict),
        (reason::NOT_FOUND, ErrorKind::InvalidInput),
        (reason::INVALID_REQUEST, ErrorKind::InvalidInput),
        (99, ErrorKind::Internal),
    ];
    for (code, kind) in cases {
        let port = FakeWindows::answering(refused(code, "Fulcrum says why"));
        let err = focus_window(&port, &WindowsFocusArgs { window: "0x2".into() }).unwrap_err();
        assert_eq!(err.kind, kind, "reason {code}");
        assert_eq!(err.message, "Fulcrum says why");
    }
    let port = FakeWindows::answering(refused(reason::TYPING, ""));
    let err = show_workspace(&port, &WorkspacesShowArgs { workspace: 1 }).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("typing"), "{}", err.message);

    let err = minimize_window(&port, &WindowsMinimizeArgs { window: "0x2".into() }).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("typing"), "{}", err.message);

    let port = FakeWindows {
        list: Ok(Answer::Refused(Refusal {
            reason: reason::LOCKED,
            message: "The desktop is locked.".into(),
        })),
        ..FakeWindows::answering(Answer::Done(()))
    };
    let err = list(&port).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
    assert_eq!(*port.listed.borrow(), 1);
}

#[test]
fn a_transport_failure_passes_through() {
    let port = FakeWindows {
        op: Err(ActionError::unavailable("gone")),
        ..FakeWindows::answering(Answer::Done(()))
    };
    let err = show_workspace(&port, &WorkspacesShowArgs { workspace: 1 }).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
    assert_eq!(err.message, "gone");
}

fn door(vars: &[(&str, &str)]) -> Result<Door, ActionError> {
    let map: HashMap<String, OsString> = vars.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
    resolve_door(|name| map.get(name).cloned())
}

#[test]
fn a_threads_call_goes_to_its_own_wayland_socket_and_never_falls_back() {
    assert_eq!(
        door(&[
            ("CROWBAR_THREAD_ID", "t-1"),
            ("WAYLAND_DISPLAY", "/run/fulcrum/t-1"),
            ("CROWBAR_ACTIONS_SOCKET", "/tmp/person")
        ])
        .unwrap(),
        Door::Thread(PathBuf::from("/run/fulcrum/t-1"))
    );
    assert_eq!(
        door(&[
            ("CROWBAR_THREAD_ID", "t-1"),
            ("WAYLAND_DISPLAY", "wayland-thread"),
            ("XDG_RUNTIME_DIR", "/run/user/1000")
        ])
        .unwrap(),
        Door::Thread(PathBuf::from("/run/user/1000/wayland-thread"))
    );
    for vars in [
        &[("CROWBAR_THREAD_ID", "t-1"), ("CROWBAR_ACTIONS_SOCKET", "/tmp/person")][..],
        &[
            ("CROWBAR_THREAD_ID", "t-1"),
            ("WAYLAND_DISPLAY", ""),
            ("CROWBAR_ACTIONS_SOCKET", "/tmp/person"),
        ][..],
        &[("CROWBAR_THREAD_ID", "t-1"), ("WAYLAND_DISPLAY", "wayland-thread")][..],
    ] {
        let err = door(vars).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable, "{vars:?}");
    }
}

#[test]
fn the_persons_call_goes_to_the_actions_socket() {
    assert_eq!(door(&[]).unwrap(), Door::Person(PathBuf::from(DEFAULT_ACTIONS_SOCKET)));
    assert_eq!(
        door(&[("CROWBAR_THREAD_ID", ""), ("WAYLAND_DISPLAY", "wayland-1")]).unwrap(),
        Door::Person(PathBuf::from(DEFAULT_ACTIONS_SOCKET))
    );
    assert_eq!(
        door(&[("CROWBAR_ACTIONS_SOCKET", "/tmp/actions")]).unwrap(),
        Door::Person(PathBuf::from("/tmp/actions"))
    );
    let err = door(&[("CROWBAR_ACTIONS_SOCKET", "")]).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
}

#[test]
fn a_disabled_client_never_connects() {
    let err = SocketWindows::disabled().list().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
}

#[test]
fn a_disabled_door_cannot_acquire_an_idle_inhibitor() {
    let Err(error) = SocketWindows::disabled().inhibit_idle() else {
        panic!("disabled actions opened an inhibitor");
    };
    assert_eq!(error.kind, ErrorKind::Unavailable);
}

#[test]
fn capture_rechecks_identity_and_eligibility_and_uses_fulcrums_frame() {
    use placement::{PlacementCaptureArgs, WindowsPaths, capture_with, guide_id};
    let dir = tempfile::tempdir().unwrap();
    let paths = WindowsPaths::in_dir(dir.path().to_owned());
    let bridge = crate::fulcrum::SocketFulcrumBridge::disabled();
    let geometry = WindowGeometry {
        state: PlacementState::Floating,
        x: 120,
        y: 64,
        width: 550,
        height: 560,
        usable_width: 1000,
        usable_height: 800,
        x_bp: 1200,
        y_bp: 800,
        width_bp: 5500,
        height_bp: 7000,
    };
    let mut args = PlacementCaptureArgs {
        window: "0x2a".into(),
        app_id: None,
    };
    let capture = |window: &WindowInfo, args: &PlacementCaptureArgs| {
        let mut port = FakeWindows::answering(Answer::Done(()));
        port.list = Ok(Answer::Done(WindowList {
            workspace: 2,
            windows: vec![window.clone()],
        }));
        capture_with(&paths, args, &port, &bridge)
    };
    let mut window = sample_list().windows.remove(0);
    assert!(capture(&window, &args).is_err());
    for state in [
        PlacementState::Minimized,
        PlacementState::Maximized,
        PlacementState::Fullscreen,
    ] {
        window.geometry = Some(WindowGeometry { state, ..geometry });
        assert!(capture(&window, &args).unwrap_err().message.contains("Float or snap"));
    }
    window.geometry = Some(geometry);
    window.minimized = true;
    assert!(capture(&window, &args).is_err());
    window.minimized = false;
    window.workspace = AGENT_WORKSPACE;
    assert!(capture(&window, &args).is_err());
    window.workspace = 2;
    window.app_id = guide_id(Some("foot"));
    assert!(capture(&window, &args).is_err());
    window.app_id = "foot".into();
    args.app_id = Some("other".into());
    assert!(capture(&window, &args).is_err());
    assert!(!paths.windows_path().exists());
    args.app_id = None;
    let global = capture(&window, &args).unwrap().settings.global.unwrap();
    assert_eq!(
        (
            global.x_bp,
            global.y_bp,
            global.width_bp,
            global.height_bp,
            global.apply_size
        ),
        (1200, 800, 5500, 7000, true)
    );
    let snapped: WindowGeometry = serde_json::from_str(include_str!(
        "../../../../compositor/tests/fixtures/window-geometry/snapped.json"
    ))
    .unwrap();
    assert_eq!(snapped.state, PlacementState::Snapped);
    window.geometry = Some(snapped);
    args.app_id = Some("foot".into());
    let app = capture(&window, &args).unwrap().settings;
    assert_eq!(app.global, Some(global));
    assert_eq!(
        app.placement(Some("foot")),
        Some(placement::Placement {
            x_bp: 0,
            y_bp: 0,
            width_bp: 5000,
            height_bp: 10000,
            apply_size: true,
        })
    );
    for (app_id, next) in [(None, snapped), (Some("foot".to_string()), geometry)] {
        let toggle = placement::PlacementSetArgs {
            app_id: app_id.clone(),
            apply_size: Some(false),
            ..Default::default()
        };
        placement::set_with(&paths, &toggle, &bridge).unwrap();
        window.geometry = Some(next);
        args.app_id = app_id;
        let saved = capture(&window, &args).unwrap().settings;
        let updated = saved.placement(args.app_id.as_deref()).unwrap();
        assert_eq!(updated.width_bp, next.width_bp);
        assert!(!updated.apply_size);
    }
}
