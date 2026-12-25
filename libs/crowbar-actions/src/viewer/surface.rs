// SPDX-License-Identifier: MIT
use super::*;
use crate::{
    apps::{self, Caller},
    windows::{self, WindowsPort},
};
use crowbar_ipc::{cgroup::is_valid_thread_cgroup_name, frames::FramedStream, line::line_exchange_stream};
use crowbar_protocol::launcher::PersonRequest;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        process::CommandExt,
    },
    path::PathBuf,
    time::Duration,
};

fn location(page: Option<u32>, at: Option<&str>) -> Result<(), ActionError> {
    if let Some(n) = page {
        page_number(n)?;
        if at.is_some() {
            return Err(invalid("Choose either a page or a media time."));
        }
    }
    if let Some(time) = at {
        seconds(time)?;
    }
    Ok(())
}

pub fn validate_presentation(presentation: &Presentation) -> Result<(), ActionError> {
    let paths = match presentation {
        Presentation::Open(a) => {
            location(a.page, a.at.as_deref())?;
            &a.paths
        }
        Presentation::Compare(a) => {
            if a.paths.len() > MAX_VARIANTS {
                return Err(invalid(&format!("Compare at most {MAX_VARIANTS} files.")));
            }
            if a.paths.len() < 2 || (a.mode != Mode::Grid && a.paths.len() != 2) {
                return Err(invalid("Compare two files or choose grid for more."));
            }
            if a.thread.as_deref().is_some_and(|t| !is_valid_thread_cgroup_name(t)) {
                return Err(invalid("Invalid thread ID."));
            }
            &a.paths
        }
        Presentation::Jump(a) => return JumpLocation::parse(&a.citation).map(drop),
    };
    if paths.is_empty() || paths.len() > apps::MAX_START_ARGS {
        return Err(invalid("Choose 1 to 64 local paths."));
    }
    for item in paths {
        path(item)?;
    }
    Ok(())
}

fn check_files(presentation: &Presentation) -> Result<(), ActionError> {
    let paths = match presentation {
        Presentation::Open(a)
            if a.paths.len() == 1 && a.page.is_none() && a.at.is_none() && Path::new(&a.paths[0]).is_dir() =>
        {
            return Ok(());
        }
        Presentation::Open(a) => &a.paths,
        Presentation::Compare(a) => &a.paths,
        Presentation::Jump(_) => return Ok(()),
    };
    for path in paths {
        crowbar_fs::open_regular_nonblock(Path::new(path), None)
            .map_err(|e| ActionError::invalid_input(format!("Cannot open Viewer file: {e}")))?;
    }
    Ok(())
}

fn launch(presentation: &Presentation, mut command: Command) -> Result<(), ActionError> {
    match presentation {
        Presentation::Open(a) => {
            command.args(&a.paths);
            if let Some(n) = a.page {
                command.arg("--page").arg(n.to_string());
            }
            if let Some(at) = &a.at {
                command.arg("--at").arg(at);
            }
        }
        Presentation::Compare(a) => {
            command.arg("compare").args(&a.paths).arg("--mode").arg(a.mode.name());
            if let Some(id) = &a.thread {
                command.arg("--thread").arg(id);
            }
        }
        Presentation::Jump(_) => return Err(invalid("Jump needs an existing Viewer window.")),
    }
    start(command)
}

/// Opens the video at `path` in a new Viewer window with Trim on. `command` runs Viewer.
pub fn trim(mut command: Command, path: &Path) -> Result<(), ActionError> {
    command.arg(TRIM).arg(path);
    start(command)
}

/// Starts Viewer in a window that outlives the caller's request.
fn start(mut command: Command) -> Result<(), ActionError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| ActionError::unavailable(format!("Cannot start Viewer: {e}")))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn jump_socket(runtime: &Path, thread: Option<&str>, window: &str) -> Result<PathBuf, ActionError> {
    windows::validate_window_id(window)?;
    if !runtime.is_absolute() || thread.is_some_and(|t| !is_valid_thread_cgroup_name(t)) {
        return Err(invalid("Invalid Viewer socket location."));
    }
    let scope = thread.map_or_else(|| "person".into(), |id| format!("thread-{id}"));
    Ok(runtime.join(format!("viewer-{scope}-{window}.sock")))
}

fn socket_instance(socket: &Path) -> Result<[u8; 32], ActionError> {
    let metadata =
        fs::symlink_metadata(socket).map_err(|_| ActionError::unavailable("Cannot reach this Viewer window."))?;
    if !metadata.file_type().is_socket() || metadata.uid() != crowbar_ipc::current_euid() {
        return Err(ActionError::permission_denied("Invalid Viewer socket."));
    }
    Ok(Sha256::new()
        .chain_update(metadata.dev().to_le_bytes())
        .chain_update(metadata.ino().to_le_bytes())
        .chain_update(metadata.ctime().to_le_bytes())
        .chain_update(metadata.ctime_nsec().to_le_bytes())
        .finalize()
        .into())
}

pub fn bind_jump(citation: JumpArgs, runtime: &Path) -> Result<BoundJump, ActionError> {
    let socket = jump_socket(runtime, None, &citation.window)?;
    Ok(BoundJump {
        citation,
        instance: socket_instance(&socket)?,
    })
}

fn runtime_dir() -> Result<PathBuf, ActionError> {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| ActionError::unavailable("Missing runtime directory."))
}

pub(crate) fn present_jump(args: JumpArgs, windows: &dyn WindowsPort) -> Result<Presented, ActionError> {
    JumpLocation::parse(&args)?;
    present(Presentation::Jump(bind_jump(args, &runtime_dir()?)?), windows)
}

pub(super) fn jump(target: &BoundJump, runtime: &Path, thread: Option<&str>) -> Result<(), ActionError> {
    let args = &target.citation;
    let socket = jump_socket(runtime, thread, &args.window)?;
    let person = jump_socket(runtime, None, &args.window)?;
    let ensure_current = || {
        if socket_instance(&person)? == target.instance {
            Ok(())
        } else {
            Err(ActionError::conflict(
                "This Viewer window has closed. Ask for a new citation.",
            ))
        }
    };
    ensure_current()?;
    let mut stream = FramedStream::connect_before(&socket, 4096, std::time::Instant::now() + Duration::from_secs(1))
        .map_err(|_| ActionError::unavailable("Cannot reach this Viewer window."))?
        .into_inner();
    if crowbar_ipc::peer_uid(&stream).ok() != Some(crowbar_ipc::current_euid()) {
        return Err(ActionError::permission_denied("Viewer belongs to another account."));
    }
    ensure_current()?;
    line_exchange_stream::<_, Result<(), ActionError>>(
        &mut stream,
        args,
        4096,
        Duration::from_secs(6),
        Duration::from_secs(1),
    )
    .map_err(|_| ActionError::unavailable("The Viewer window did not answer. Check its ID and try again."))?
}

pub fn launch_person(presentation: &Presentation, command: Command, runtime: &Path) -> Result<(), ActionError> {
    validate_presentation(presentation)?;
    check_files(presentation)?;
    match presentation {
        Presentation::Jump(args) => jump(args, runtime, None),
        Presentation::Open(OpenArgs {
            target: Some(Target::Agent),
            ..
        })
        | Presentation::Compare(CompareArgs {
            target: Some(Target::Agent),
            ..
        }) => Err(invalid("Only a thread can launch in its Agent workspace.")),
        _ => launch(presentation, command),
    }
}

/// Has the launcher service at `launcher` show `presentation` to the person in Viewer.
pub fn inspect(launcher: &Path, presentation: Presentation) -> Result<(), ActionError> {
    validate_presentation(&presentation)?;
    apps::request_launch(launcher, &PersonRequest::InspectViewer { presentation })
}

fn destination(
    presentation: &mut Presentation,
    thread: Option<&str>,
    windows: &dyn WindowsPort,
) -> Result<Target, ActionError> {
    let requested = match presentation {
        Presentation::Open(a) => a.target,
        Presentation::Compare(a) => {
            if let Some(thread) = thread {
                if a.thread.as_deref().is_some_and(|id| id != thread) {
                    return Err(ActionError::permission_denied(
                        "Only the calling thread can receive the comparison.",
                    ));
                }
                a.thread = Some(thread.to_owned());
            }
            a.target
        }
        Presentation::Jump(a) => {
            let list = windows::list(windows)?;
            let window = list
                .windows
                .iter()
                .find(|w| w.id == a.citation.window && w.app_id == "com.crowbaros.Viewer")
                .ok_or_else(|| invalid("Choose an open Viewer window from windows list."))?;
            Some(if window.workspace == windows::AGENT_WORKSPACE {
                Target::Agent
            } else {
                Target::Person
            })
        }
    };
    match (thread, requested) {
        (None, Some(Target::Agent)) => Err(invalid("Only a thread has an Agent workspace.")),
        (None, _) | (_, Some(Target::Person)) => Ok(Target::Person),
        _ => Ok(Target::Agent),
    }
}

pub fn present(mut presentation: Presentation, windows: &dyn WindowsPort) -> Result<Presented, ActionError> {
    validate_presentation(&presentation)?;
    let thread = env::var_os(crate::root_helper::ENV_THREAD_ID).filter(|t| !t.is_empty());
    let id = thread
        .as_deref()
        .map(|v| {
            v.to_str()
                .filter(|t| is_valid_thread_cgroup_name(t))
                .ok_or_else(|| invalid("Invalid calling thread."))
        })
        .transpose()?;
    let target = destination(&mut presentation, id, windows)?;
    check_files(&presentation)?;
    match (id, target) {
        (Some(_), Target::Person) => {
            apps::validate_launch_size(&PersonRequest::InspectViewer {
                presentation: presentation.clone(),
            })?;
            return Ok(Presented::Offered { inspect: presentation });
        }
        (_, Target::Agent) => {
            let caller = Caller::from_env(|name| env::var_os(name))?;
            let Caller::Thread { ref socket, .. } = caller else {
                return Err(ActionError::permission_denied("Missing Agent workspace."));
            };
            if let Presentation::Jump(a) = &presentation {
                jump(a, &runtime_dir()?, id)?;
            } else {
                apps::notify_start(&caller, windows)?;
                let mut command = Command::new(VIEWER_PROGRAM);
                command.env("WAYLAND_DISPLAY", socket);
                launch(&presentation, command)?;
            }
        }
        (None, Target::Person) => inspect(&apps::default_launcher_socket_path(), presentation.clone())?,
    }
    Ok(match presentation {
        Presentation::Jump(a) => Presented::Jumped {
            window: a.citation.window,
        },
        _ => Presented::Started { target },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{Answer, CloseOutcome, WindowInfo, WindowList, WindowOp};
    use std::os::unix::net::UnixListener;

    struct Desktop(u32);
    impl WindowsPort for Desktop {
        fn list(&self) -> Result<Answer<WindowList>, ActionError> {
            Ok(Answer::Done(WindowList {
                workspace: 1,
                windows: vec![WindowInfo {
                    id: "0x2".into(),
                    app_id: "com.crowbaros.Viewer".into(),
                    workspace: self.0,
                    title: String::new(),
                    display: None,
                    focused: false,
                    minimized: false,
                    geometry: None,
                }],
            }))
        }
        fn perform(&self, _: &WindowOp) -> Result<Answer<()>, ActionError> {
            panic!()
        }
        fn close(&self, _: &str) -> Result<Answer<CloseOutcome>, ActionError> {
            panic!()
        }
    }

    fn citation() -> JumpArgs {
        JumpArgs {
            window: "0x2".into(),
            page: Some(2),
            highlight: Some("search phrase".into()),
            at: None,
        }
    }

    #[test]
    fn large_regular_files_pass_the_open_and_compare_checks_but_special_files_do_not() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len((256 << 30) + 1).unwrap();
        for (path, regular) in [(file.path(), true), (Path::new("/dev/null"), false)] {
            let path = path.to_str().unwrap().to_string();
            let open = Presentation::Open(OpenArgs {
                paths: vec![path.clone()],
                page: None,
                at: Some("0".into()),
                target: None,
            });
            let compare = Presentation::Compare(CompareArgs {
                paths: vec![file.path().to_str().unwrap().to_string(), path],
                mode: Mode::Grid,
                thread: None,
                target: None,
            });
            for request in [open, compare] {
                validate_presentation(&request).unwrap();
                assert_eq!(check_files(&request).is_ok(), regular);
            }
        }
    }

    #[test]
    fn window_ownership_routes_a_jump_and_only_the_matching_viewer_can_answer() {
        let root = tempfile::tempdir().unwrap();
        let _personal = UnixListener::bind(jump_socket(root.path(), None, "0x2").unwrap()).unwrap();
        let bound = bind_jump(citation(), root.path()).unwrap();
        for workspace in 1..=9 {
            assert_eq!(
                destination(
                    &mut Presentation::Jump(bound.clone()),
                    Some("t-one"),
                    &Desktop(workspace)
                )
                .unwrap(),
                Target::Person
            );
        }
        assert_eq!(
            destination(
                &mut Presentation::Jump(bound.clone()),
                Some("t-one"),
                &Desktop(windows::AGENT_WORKSPACE)
            )
            .unwrap(),
            Target::Agent
        );
        let listener = UnixListener::bind(jump_socket(root.path(), Some("t-one"), "0x2").unwrap()).unwrap();
        assert!(jump(&bound, root.path(), Some("t-other")).is_err());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let line = crowbar_ipc::line::read_bounded_line(&stream, 4096).unwrap();
            assert_eq!(serde_json::from_str::<JumpArgs>(&line).unwrap(), citation());
            crowbar_ipc::line::write_json_line(&mut stream, &Ok::<(), ActionError>(())).unwrap();
        });
        jump(&bound, root.path(), Some("t-one")).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn a_saved_jump_expires_when_the_same_window_id_gets_a_new_listener() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let root = tempfile::tempdir().unwrap();
        let delivered = Arc::new(AtomicUsize::new(0));
        let listen = || {
            let delivered = delivered.clone();
            JumpServer::listen(
                root.path(),
                None,
                || Ok(Some(("0x2".into(), 1))),
                move |request| {
                    delivered.fetch_add(1, Ordering::SeqCst);
                    request.finish(Ok(()));
                },
            )
            .unwrap()
            .unwrap()
        };
        let card = || {
            let offer = Presentation::Jump(bind_jump(citation(), root.path()).unwrap());
            serde_json::from_str::<Presentation>(&serde_json::to_string(&offer).unwrap()).unwrap()
        };
        let activate = |offer: &Presentation| launch_person(offer, Command::new(VIEWER_PROGRAM), root.path());
        assert!(serde_json::from_value::<Presentation>(serde_json::json!({"jump": citation()})).is_err());
        assert!(bind_jump(citation(), root.path()).is_err());
        let first = listen();
        let original = card();
        activate(&original).unwrap();
        assert_eq!(delivered.load(Ordering::SeqCst), 1);
        crate::test_clock::wait_for_a_later_time(&jump_socket(root.path(), None, "0x2").unwrap());
        drop(first);
        assert!(activate(&original).is_err());
        let _replacement = listen();
        assert_eq!(activate(&original).unwrap_err().kind, crate::ErrorKind::Conflict);
        assert_eq!(delivered.load(Ordering::SeqCst), 1);
        activate(&card()).unwrap();
        assert_eq!(delivered.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn grid_requests_and_their_schema_use_the_lightbox_limit() {
        let descriptor = crate::describe::descriptor_for(crate::describe::ActionId::ViewerCompare);
        let paths = &descriptor.input_schema["properties"]["paths"];
        for count in 0..=apps::MAX_START_ARGS + 1 {
            let request = Presentation::Compare(CompareArgs {
                paths: (0..count).map(|n| format!("/picture-{n}.png")).collect(),
                mode: Mode::Grid,
                target: None,
                thread: None,
            });
            assert_eq!(
                validate_presentation(&request).is_ok(),
                (2..=12).contains(&count),
                "{count} files"
            );
        }
        assert_eq!(paths["minItems"], 2);
        assert_eq!(paths["maxItems"], 12);
    }

    #[test]
    fn viewer_comparison_cannot_redirect_the_callers_thread() {
        let mut request = Presentation::Compare(CompareArgs {
            paths: vec!["/a".into(), "/b".into()],
            mode: Mode::Swipe,
            target: None,
            thread: None,
        });
        assert_eq!(
            destination(&mut request, Some("t-one"), &Desktop(1)).unwrap(),
            Target::Agent
        );
        assert!(destination(&mut request, Some("t-two"), &Desktop(1)).is_err());
        let Presentation::Compare(a) = &request else { panic!() };
        assert_eq!(a.thread.as_deref(), Some("t-one"));
        for forbidden in ["approved", "requested", "user_requested", "explicit", "caller"] {
            let mut input = serde_json::to_value(a).unwrap();
            input[forbidden] = serde_json::json!(true);
            assert!(serde_json::from_value::<CompareArgs>(input).is_err());
        }
    }

    #[test]
    fn timestamps_and_citations_have_no_implicit_fallback() {
        for seconds_in_minute in 0..60 {
            assert_eq!(
                seconds(&format!("01:02:{seconds_in_minute:02}.125")).unwrap(),
                3720.125 + f64::from(seconds_in_minute)
            );
        }
        for bad in [
            "",
            "1:60",
            "NaN",
            "-0",
            "1e3",
            "1:2",
            "1.",
            ".",
            "0.1234567",
            "10:11:12:13",
            "999999999999999999999",
        ] {
            assert!(seconds(bad).is_err());
        }
        for (page, at, highlight) in [
            (None, None, None),
            (Some(0), None, None),
            (Some(1), Some("2"), None),
            (None, Some("1"), Some("q")),
            (Some(1), None, Some("1,2,0,4")),
        ] {
            let args = JumpArgs {
                page,
                at: at.map(str::to_owned),
                highlight: highlight.map(str::to_owned),
                ..citation()
            };
            assert!(
                validate_presentation(&Presentation::Jump(BoundJump {
                    citation: args,
                    instance: [1; 32]
                }))
                .is_err()
            );
        }
    }
}
