// SPDX-License-Identifier: MIT
use super::*;
use crate::windows::{self, SocketWindows};
use crowbar_ipc::{
    cgroup::{CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_for_peer_under, caller_from_proc_cgroup_bytes_under},
    current_euid,
    frames::{FrameError, FramedStream},
    line, peer_cred,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    env, fs, io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq)]
pub enum Highlight {
    Query(String),
    Rectangle([f32; 4]),
}

impl Highlight {
    fn parse(value: &str) -> Result<Self, ActionError> {
        query(value)?;
        if let Ok(parts) = value
            .split(',')
            .map(|s| s.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            && let Ok([x, y, w, h]) = <[f32; 4]>::try_from(parts)
        {
            if x < 0. || y < 0. || w <= 0. || h <= 0. || !(x + w).is_finite() || !(y + h).is_finite() {
                return Err(invalid("Invalid highlight rectangle."));
            }
            return Ok(Self::Rectangle([x, y, w, h]));
        }
        Ok(Self::Query(value.to_owned()))
    }
}

#[derive(Debug, PartialEq)]
pub enum JumpLocation {
    Page { index: usize, highlight: Option<Highlight> },
    Time(f64),
}

impl JumpLocation {
    pub(super) fn parse(args: &JumpArgs) -> Result<Self, ActionError> {
        windows::validate_window_id(&args.window)?;
        match (args.page, args.at.as_deref(), args.highlight.as_deref()) {
            (Some(n), None, highlight) => {
                page_number(n)?;
                Ok(Self::Page {
                    index: n as usize - 1,
                    highlight: highlight.map(Highlight::parse).transpose()?,
                })
            }
            (None, Some(time), None) => Ok(Self::Time(seconds(time)?)),
            _ => Err(invalid("Choose a PDF page for highlights, or a media time.")),
        }
    }
}

type Lookup = dyn Fn() -> Result<Option<(String, u32)>, ActionError> + Send + Sync;
type Reply = Result<(), ActionError>;

pub struct JumpRequest {
    pub location: JumpLocation,
    deadline: Instant,
    caller: UnixStream,
    reply: mpsc::Sender<Reply>,
    check: Box<dyn Fn() -> Reply + Send>,
}

impl JumpRequest {
    pub fn check_workspace(&self) -> Reply {
        (self.check)()?;
        self.check_deadline()
    }

    pub fn check_deadline(&self) -> Reply {
        let mut fds = [PollFd::new(&self.caller, PollFlags::empty())];
        if Instant::now() >= self.deadline || !matches!(poll(&mut fds, Some(&Timespec::default())), Ok(0)) {
            return Err(ActionError::unavailable("The Viewer jump expired."));
        }
        Ok(())
    }

    pub fn finish(self, result: Reply) {
        let _ = self.reply.send(result);
    }
}

struct SocketPath {
    path: PathBuf,
    metadata: fs::Metadata,
}

fn still_bound(path: &Path, original: &fs::Metadata) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        m.file_type().is_socket() && m.uid() == current_euid() && m.dev() == original.dev() && m.ino() == original.ino()
    })
}

fn bind(path: &Path) -> io::Result<UnixListener> {
    let busy = match UnixListener::bind(path) {
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => e,
        result => return result,
    };
    let original = fs::symlink_metadata(path)?;
    if !original.file_type().is_socket() || original.uid() != current_euid() {
        return Err(busy);
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    let refused = matches!(
        FramedStream::connect_before(path, line::MAX_REQUEST, deadline),
        Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::ConnectionRefused
    );
    if !refused || !still_bound(path, &original) {
        return Err(busy);
    }
    fs::remove_file(path)?;
    UnixListener::bind(path)
}

impl Drop for SocketPath {
    fn drop(&mut self) {
        if still_bound(&self.path, &self.metadata) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub struct JumpServer {
    _stop: UnixStream,
    _paths: Vec<SocketPath>,
}

fn unavailable(error: io::Error) -> ActionError {
    ActionError::unavailable(format!("Cannot serve Viewer jumps: {error}"))
}

fn denied() -> ActionError {
    ActionError::permission_denied("This Viewer window is outside the caller's workspace.")
}

fn accepts(thread: Option<&str>, caller: CgroupCaller) -> bool {
    match caller {
        CgroupCaller::Thread(id) => thread == Some(id.as_str()),
        CgroupCaller::Other => thread.is_none(),
        CgroupCaller::Lever | CgroupCaller::UnderLever | CgroupCaller::StartedByBus => false,
    }
}

fn serves(thread: Option<&str>, own: CgroupCaller) -> bool {
    match own {
        CgroupCaller::StartedByBus => thread.is_none(),
        own => accepts(thread, own),
    }
}

fn authenticate(stream: &UnixStream, thread: Option<&str>) -> Reply {
    let peer = peer_cred(stream).map_err(|_| denied())?;
    if peer.uid != current_euid() {
        return Err(denied());
    }
    admit(
        thread,
        caller_for_peer_under(stream, peer.pid, DEFAULT_LEVER_CGROUP_PATH).map_err(|_| denied())?,
    )
}

fn admit(thread: Option<&str>, caller: CgroupCaller) -> Reply {
    if caller == CgroupCaller::StartedByBus {
        return Err(ActionError::permission_denied(
            "The session bus started this program, so it can't move a Viewer window. Run it in Foot.",
        ));
    }
    accepts(thread, caller).then_some(()).ok_or_else(denied)
}

struct RequestLine<'a>(&'a UnixStream, Instant);

impl io::Read for RequestLine<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0
            .set_read_timeout(Some(self.1.saturating_duration_since(Instant::now())))?;
        self.0.read(buffer)
    }
}

fn receive(
    stream: &UnixStream,
    window: &str,
    thread: Option<&str>,
    lookup: Arc<Lookup>,
    deliver: &impl Fn(JumpRequest),
) -> Reply {
    let start = Instant::now();
    authenticate(stream, thread)?;
    let line = line::read_bounded_line(RequestLine(stream, start + Duration::from_secs(1)), line::MAX_REQUEST)
        .map_err(|_| invalid("Expected a bounded Viewer jump line."))?;
    let args: JumpArgs = serde_json::from_str(&line).map_err(|_| invalid("Malformed Viewer jump."))?;
    if args.window != window {
        return Err(denied());
    }
    let location = JumpLocation::parse(&args)?;
    let agent = thread.is_some();
    let check = move || {
        let (id, workspace) = lookup()?.ok_or_else(denied)?;
        let in_scope = if agent {
            workspace == windows::AGENT_WORKSPACE
        } else {
            (windows::MIN_WORKSPACE..=windows::MAX_WORKSPACE).contains(&workspace)
        };
        if id != args.window || !in_scope {
            return Err(denied());
        }
        Ok(())
    };
    let deadline = start + Duration::from_secs(5);
    let (reply, answer) = mpsc::channel();
    let request = JumpRequest {
        location,
        deadline,
        caller: stream.try_clone().map_err(unavailable)?,
        reply,
        check: Box::new(check),
    };
    request.check_workspace()?;
    deliver(request);
    answer
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| ActionError::unavailable("The Viewer window closed or did not respond."))?
}

impl JumpServer {
    pub fn from_env(deliver: impl Fn(JumpRequest) + Send + 'static) -> Result<Option<Self>, ActionError> {
        let runtime =
            env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| ActionError::unavailable("Missing runtime directory."))?;
        let thread = env::var(crate::root_helper::ENV_THREAD_ID)
            .ok()
            .filter(|t| !t.is_empty());
        let cgroup = fs::read("/proc/self/cgroup").map_err(unavailable)?;
        if !serves(
            thread.as_deref(),
            caller_from_proc_cgroup_bytes_under(&cgroup, DEFAULT_LEVER_CGROUP_PATH),
        ) {
            return Err(denied());
        }
        Self::listen(
            Path::new(&runtime),
            thread.as_deref(),
            || {
                Ok(SocketWindows::from_env()
                    .own_window("com.crowbaros.Viewer")?
                    .map(|w| (w.id, w.workspace)))
            },
            deliver,
        )
    }

    pub fn listen(
        runtime: &Path,
        thread: Option<&str>,
        lookup: impl Fn() -> Result<Option<(String, u32)>, ActionError> + Send + Sync + 'static,
        deliver: impl Fn(JumpRequest) + Send + 'static,
    ) -> Result<Option<Self>, ActionError> {
        let Some((window, _)) = lookup()? else { return Ok(None) };
        let lookup = Arc::new(lookup);
        let (stop, shutdown) = UnixStream::pair().map_err(unavailable)?;
        let mut paths = Vec::new();
        let mut listeners = Vec::new();
        for scope in std::iter::once(None).chain(thread.map(Some)) {
            let path = jump_socket(runtime, scope, &window)?;
            let listener = bind(&path).map_err(unavailable)?;
            let metadata = fs::symlink_metadata(&path).map_err(unavailable)?;
            paths.push(SocketPath {
                path: path.clone(),
                metadata,
            });
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(unavailable)?;
            listener.set_nonblocking(true).map_err(unavailable)?;
            listeners.push((listener, scope.map(str::to_owned)));
        }
        std::thread::Builder::new()
            .name("viewer-jump".into())
            .spawn(move || {
                let mut fds = vec![PollFd::new(&shutdown, PollFlags::IN)];
                fds.extend(listeners.iter().map(|(socket, _)| PollFd::new(socket, PollFlags::IN)));
                loop {
                    match poll(&mut fds, None) {
                        Err(rustix::io::Errno::INTR) => continue,
                        Err(_) => break,
                        Ok(_) if !fds[0].revents().is_empty() => break,
                        Ok(_) => {}
                    }
                    for (fd, (listener, thread)) in fds[1..].iter().zip(&listeners) {
                        if !fd.revents().contains(PollFlags::IN) {
                            continue;
                        }
                        let Ok((mut stream, _)) = listener.accept() else {
                            continue;
                        };
                        if stream.set_write_timeout(Some(Duration::from_secs(1))).is_ok() {
                            let result = receive(&stream, &window, thread.as_deref(), lookup.clone(), &deliver);
                            let _ = line::write_json_line(&mut stream, &result);
                        }
                    }
                }
            })
            .map_err(unavailable)?;
        Ok(Some(Self {
            _stop: stop,
            _paths: paths,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn only_the_exact_thread_or_the_person_passes_the_peer_check() {
        for scope in [None, Some("t-one"), Some("t-two")] {
            assert_eq!(accepts(scope, CgroupCaller::Other), scope.is_none());
            assert!(!accepts(scope, CgroupCaller::UnderLever));
            assert!(!accepts(scope, CgroupCaller::Lever));
            assert!(!accepts(scope, CgroupCaller::StartedByBus));
            let refused = admit(scope, CgroupCaller::StartedByBus).unwrap_err();
            assert_ne!(refused.message, denied().message);
            assert_eq!(admit(scope, CgroupCaller::Lever).unwrap_err().message, denied().message);
            for id in ["t-one", "t-two", "t-one-extra"] {
                assert_eq!(accepts(scope, CgroupCaller::Thread(id.into())), scope == Some(id));
            }
        }
    }

    #[test]
    fn a_viewer_the_bus_started_serves_the_persons_window_alone() {
        for scope in [None, Some("t-one")] {
            assert_eq!(serves(scope, CgroupCaller::StartedByBus), scope.is_none());
            for own in [
                CgroupCaller::Other,
                CgroupCaller::Lever,
                CgroupCaller::UnderLever,
                CgroupCaller::Thread("t-one".into()),
                CgroupCaller::Thread("t-two".into()),
            ] {
                assert_eq!(serves(scope, own.clone()), accepts(scope, own));
            }
        }
    }

    #[test]
    fn a_window_moving_between_workspaces_requires_fresh_authority() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Arc::new(AtomicU32::new(0));
        let lookup = workspace.clone();
        let after_delivery = workspace.clone();
        let server = JumpServer::listen(
            dir.path(),
            Some("t-one"),
            move || Ok(Some(("0xa".into(), lookup.load(Ordering::SeqCst)))),
            move |request| {
                if after_delivery.load(Ordering::SeqCst) == 9 {
                    after_delivery.store(0, Ordering::SeqCst);
                }
                let result = request.check_workspace();
                request.finish(result);
            },
        )
        .unwrap()
        .unwrap();
        let args = JumpArgs {
            window: "0xa".into(),
            page: Some(1),
            at: None,
            highlight: None,
        };
        let bound = bind_jump(args, dir.path()).unwrap();
        let jump = |scope| surface::jump(&bound, dir.path(), scope);
        assert_eq!(jump(None).unwrap_err().kind, ErrorKind::PermissionDenied);
        assert!(jump(Some("t-one")).is_err());
        for place in 1..9 {
            workspace.store(place, Ordering::SeqCst);
            jump(None).unwrap();
        }
        workspace.store(9, Ordering::SeqCst);
        assert_eq!(jump(None).unwrap_err().kind, ErrorKind::PermissionDenied);
        drop(server);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        assert!(jump(None).is_err());
    }

    #[test]
    fn a_disconnected_client_cannot_leave_a_jump_queued_for_later() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let _server = JumpServer::listen(
            dir.path(),
            None,
            || Ok(Some(("0x1".into(), 1))),
            move |req| {
                tx.send(req).unwrap();
            },
        )
        .unwrap()
        .unwrap();
        let mut client = UnixStream::connect(jump_socket(dir.path(), None, "0x1").unwrap()).unwrap();
        line::write_json_line(&mut client, &serde_json::json!({"window":"0x1", "page":1})).unwrap();
        let request = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        request.check_deadline().unwrap();
        client.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(request.check_deadline().unwrap_err().kind, ErrorKind::Unavailable);
    }

    #[test]
    fn dropping_the_listener_releases_its_idle_worker_without_a_final_client() {
        let root = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let server = JumpServer::listen(
            root.path(),
            None,
            || Ok(Some(("0x1".into(), 1))),
            move |request| {
                tx.send(request).unwrap();
            },
        )
        .unwrap()
        .unwrap();
        drop(server);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(20)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn a_reused_window_reclaims_only_a_dead_listener_for_its_own_socket() {
        let root = tempfile::tempdir().unwrap();
        let path = jump_socket(root.path(), None, "0x1").unwrap();
        let listen = || JumpServer::listen(root.path(), None, || Ok(Some(("0x1".into(), 1))), |_| panic!());
        use rustix::fs::{CWD, FileType, Mode, mknodat};
        mknodat(CWD, &path, FileType::Socket, Mode::RUSR | Mode::WUSR, 0).unwrap();
        let server = listen().unwrap().unwrap();
        let registered = fs::symlink_metadata(&path).unwrap();
        assert!(listen().is_err());
        assert_eq!(registered.ino(), fs::symlink_metadata(&path).unwrap().ino());
        assert!(UnixStream::connect(&path).is_ok());
        drop(server);
        assert!(!path.exists());
        fs::write(&path, b"unrelated").unwrap();
        assert!(listen().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"unrelated");
        fs::remove_file(&path).unwrap();
        let other = root.path().join("other.sock");
        drop(UnixListener::bind(&other).unwrap());
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(listen().is_err());
        assert_eq!(fs::read_link(&path).unwrap(), other);
        assert!(other.exists());
    }

    #[test]
    fn malformed_or_misdirected_lines_never_reach_the_window_and_shutdown_preserves_replacements() {
        let root = tempfile::tempdir().unwrap();
        let path = jump_socket(root.path(), None, "0x1").unwrap();
        let listen = || JumpServer::listen(root.path(), None, || Ok(Some(("0x1".into(), 1))), |_| panic!());
        let server = listen().unwrap().unwrap();
        assert!(listen().is_err());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        for line in [
            "{}".to_owned(),
            r#"{"window":"0x1","page":1,"approved":true}"#.into(),
            r#"{"window":"0x1","page":0}"#.into(),
            r#"{"window":"0x1","page":2,"at":"3"}"#.into(),
            r#"{"window":"0x1","page":1,"highlight":"0,0,1,NaN"}"#.into(),
            r#"{"window":"0x2","page":1}"#.into(),
            "[".repeat(line::MAX_REQUEST),
        ] {
            let mut stream = UnixStream::connect(&path).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            writeln!(stream, "{line}").unwrap();
            let response = line::read_bounded_line(stream, line::MAX_REQUEST).unwrap();
            assert!(serde_json::from_str::<Reply>(&response).unwrap().is_err());
        }
        fs::remove_file(&path).unwrap();
        let _replacement = UnixListener::bind(&path).unwrap();
        drop(server);
        assert!(path.exists());
    }
}
