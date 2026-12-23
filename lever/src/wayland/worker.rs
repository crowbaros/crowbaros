//! Off-loop asynchronous capture worker thread and capture size/refusal helpers.

use super::capture_session::{
    CacheKey, CaptureOutcome, CaptureSessionCache, CaptureTarget, FrameReuse, LogicalCrop, SessionFrameOutcome,
    UnchangedCapture, WaylandCaptureError, capture_frame_on_session, capture_frame_on_socket, open_capture_session,
};
use super::encode::{MAX_CAPTURE_EDGE, encode_capture_frame};
use crate::fulcrum::{CapturePayload, DesktopContext, FulcrumError, normalize_window_id, window_of_thread};
use crowbar_protocol::lever::{SHARE_KIND_DISPLAY, SHARE_KIND_WINDOW};
use rustix::{
    io::{read, write},
    pipe::{PipeFlags, pipe_with},
};
use std::{
    collections::VecDeque,
    os::fd::{AsRawFd, OwnedFd, RawFd},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How [`CaptureWorker`] uses cached `ext-image-copy-capture-v1` sessions for
/// Fulcrum damage tracking (#538).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DamageMode {
    /// Open a one-shot session, capture one frame, and destroy it without
    /// touching cached sessions (used for `zoom` crops and ephemeral sockets).
    OneShot,
    /// Always capture and deliver a fresh frame, resetting any cached session
    /// for `(socket_path, target)` to establish a new damage baseline (used for
    /// explicit `send` attachments, `answer-share` approvals, and `fresh: true`).
    FreshBaseline,
    /// Reuse an open session when present and return [`CaptureOutcome::Unchanged`]
    /// if Fulcrum's damage says nothing changed since this thread's last capture.
    ReuseIfUnchanged,
}

/// One capture item executed by [`CaptureWorker`] off Lever's poll loop.
#[derive(Debug, Clone)]
pub(crate) struct CaptureSpec {
    pub socket_path: PathBuf,
    pub alias_socket_path: Option<PathBuf>,
    pub target: CaptureTarget,
    pub crop: Option<LogicalCrop>,
    pub timeout: Duration,
    /// Optional metadata from Fulcrum's desktop snapshot (used to populate
    /// `logical_width`/`logical_height`/`scale` and classify `NotListed` /
    /// `SessionStopped` into `Locked` vs `NotFound` vs `NotShared`).
    pub snapshot: Option<DesktopContext>,
    pub damage_mode: DamageMode,
    /// The thread the capture is taken for. A window that thread opened is
    /// its own to see with no share, locked or not, so a refusal there is
    /// never classified as `NotShared` or `Locked`.
    pub thread: Option<String>,
}

/// Outcome of one [`CaptureSpec`], classified into Lever's [`FulcrumError`].
#[derive(Debug)]
pub(crate) struct CaptureSpecResult {
    pub result: Result<CaptureOutcome, FulcrumError>,
}

struct WorkerJob {
    id: u64,
    specs: Vec<CaptureSpec>,
}

enum WorkerCommand {
    Run(WorkerJob),
    DropSocket(PathBuf),
    ClearAll,
}

/// Completed batch returned by [`CaptureWorker::drain`].
pub(crate) struct CaptureCompletion {
    pub id: u64,
    pub results: Vec<CaptureSpecResult>,
}

/// Executes Wayland captures, cropping, downscaling, and PNG/JPEG encoding on a
/// dedicated background thread and wakes Lever's `poll(2)` loop through a
/// non-blocking pipe.
pub(crate) struct CaptureWorker {
    tx: Option<mpsc::Sender<WorkerCommand>>,
    done: Arc<Mutex<VecDeque<CaptureCompletion>>>,
    wake_read: OwnedFd,
    next_id: AtomicU64,
    thread: Option<JoinHandle<()>>,
}

impl CaptureWorker {
    pub(crate) fn start() -> Result<Self, String> {
        let (wake_read, wake_write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)
            .map_err(|e| format!("capture wake pipe failed: {e}"))?;
        let (tx, rx) = mpsc::channel::<WorkerCommand>();
        let done: Arc<Mutex<VecDeque<CaptureCompletion>>> = Arc::new(Mutex::new(VecDeque::new()));
        let done_bg = Arc::clone(&done);
        let thread = std::thread::Builder::new()
            .name("lever-capture".to_string())
            .spawn(move || {
                let mut cache = CaptureSessionCache::default();
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        WorkerCommand::Run(job) => {
                            let mut results = Vec::with_capacity(job.specs.len());
                            for spec in job.specs {
                                let res = run_capture_spec(&spec, &mut cache);
                                let failed = res.is_err();
                                results.push(CaptureSpecResult { result: res });
                                if failed {
                                    break;
                                }
                            }
                            if let Ok(mut queue) = done_bg.lock() {
                                queue.push_back(CaptureCompletion { id: job.id, results });
                            }
                            let _ = write(&wake_write, &[1u8]);
                        }
                        WorkerCommand::DropSocket(path) => cache.drop_socket(&path),
                        WorkerCommand::ClearAll => cache.clear(),
                    }
                }
                cache.clear();
            })
            .map_err(|e| format!("failed to spawn capture worker thread: {e}"))?;
        Ok(Self {
            tx: Some(tx),
            done,
            wake_read,
            next_id: AtomicU64::new(1),
            thread: Some(thread),
        })
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.wake_read.as_raw_fd()
    }

    pub(crate) fn submit(&self, specs: Vec<CaptureSpec>) -> Option<u64> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.tx
            .as_ref()?
            .send(WorkerCommand::Run(WorkerJob { id, specs }))
            .ok()?;
        Some(id)
    }

    pub(crate) fn drop_socket(&self, socket_path: PathBuf) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(WorkerCommand::DropSocket(socket_path));
        }
    }

    pub(crate) fn clear_sessions(&self) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(WorkerCommand::ClearAll);
        }
    }

    pub(crate) fn drain(&self) -> Vec<CaptureCompletion> {
        let mut buf = [0u8; 64];
        loop {
            match read(&self.wake_read, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let mut queue = self.done.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.drain(..).collect()
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Classifies a capture Fulcrum refused, from the desktop snapshot taken
/// before it. A window `thread` opened needs no share and stays its own to
/// capture while the desktop is locked, so a refusal there means it went.
pub(crate) fn classify_capture_refusal(
    target: &CaptureTarget,
    snapshot: Option<&DesktopContext>,
    thread: Option<&str>,
) -> FulcrumError {
    if let Some(ctx) = snapshot {
        if let Some(own) = owned_window_refusal(target, ctx, thread) {
            return own;
        }
        if ctx.locked {
            return FulcrumError::Locked;
        }
        match target {
            CaptureTarget::Window { id } => {
                let norm = normalize_window_id(id);
                match ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm) {
                    None => {
                        return FulcrumError::NotFound(format!("No open window with ID {id}."));
                    }
                    Some(win) => {
                        if win.rect.as_ref().is_some_and(|r| r.width <= 0 || r.height <= 0) {
                            return FulcrumError::NotVisible("Window has no visible area.".to_string());
                        }
                    }
                }
            }
            CaptureTarget::Display { name } => {
                if !ctx.displays.iter().any(|d| d.name == *name) {
                    return FulcrumError::NotFound(format!("No connected display named {name}."));
                }
            }
        }
    }
    FulcrumError::NotShared
}

/// The refusal for a window `thread` opened, which no share and no lock
/// gates: it has gone, or has no area to capture. `None` for any other target.
pub(crate) fn owned_window_refusal(
    target: &CaptureTarget,
    ctx: &DesktopContext,
    thread: Option<&str>,
) -> Option<FulcrumError> {
    let (CaptureTarget::Window { id }, Some(thread)) = (target, thread) else {
        return None;
    };
    let win = window_of_thread(ctx, id, thread)?;
    if win.rect.as_ref().is_some_and(|r| r.width <= 0 || r.height <= 0) {
        return Some(FulcrumError::NotVisible("Window has no visible area.".to_string()));
    }
    Some(FulcrumError::NotFound(format!(
        "The window this thread opened with ID {id} is no longer open."
    )))
}

/// Maximum capture edge in Fulcrum (`compositor/src/scene.rs:MAX_CAPTURE_EDGE`).
const MAX_FULCRUM_CAPTURE_EDGE: u64 = 4096;

/// The size of the image a capture of a window this size gives a harness:
/// Fulcrum's pixels, scaled to at most [`MAX_CAPTURE_EDGE`] on the longest
/// edge, as Lever's encoder scales them.
pub(crate) fn expected_capture_size(logical_w: u32, logical_h: u32, scale_120: u32) -> (u32, u32) {
    let (w, h) = expected_window_capture_pixel_size(logical_w, logical_h, scale_120);
    let longest = w.max(h);
    if longest <= MAX_CAPTURE_EDGE {
        return (w, h);
    }
    let scale = f64::from(MAX_CAPTURE_EDGE) / f64::from(longest);
    (
        ((f64::from(w) * scale).round() as u32).clamp(1, MAX_CAPTURE_EDGE),
        ((f64::from(h) * scale).round() as u32).clamp(1, MAX_CAPTURE_EDGE),
    )
}

/// Mirrors Fulcrum's `window_capture_pixel_size` to detect resizes between snapshot and capture.
pub(super) fn expected_window_capture_pixel_size(logical_w: u32, logical_h: u32, scale_120: u32) -> (u32, u32) {
    let scale = u64::from(scale_120.max(1));
    let pix_w = ((u64::from(logical_w) * scale + 60) / 120).max(1);
    let pix_h = ((u64::from(logical_h) * scale + 60) / 120).max(1);
    let longest = pix_w.max(pix_h);
    if longest <= MAX_FULCRUM_CAPTURE_EDGE {
        (pix_w as u32, pix_h as u32)
    } else {
        let w = ((pix_w * MAX_FULCRUM_CAPTURE_EDGE) / longest).max(1);
        let h = ((pix_h * MAX_FULCRUM_CAPTURE_EDGE) / longest).max(1);
        (w as u32, h as u32)
    }
}

fn capture_with_cache(
    spec: &CaptureSpec,
    cache: &mut CaptureSessionCache,
) -> Result<SessionFrameOutcome, WaylandCaptureError> {
    if spec.damage_mode == DamageMode::OneShot {
        return capture_frame_on_socket(&spec.socket_path, &spec.target, spec.timeout)
            .map(SessionFrameOutcome::Captured);
    }

    let deadline = Instant::now() + spec.timeout;
    let key = CacheKey::new(&spec.socket_path, &spec.target);
    if spec.damage_mode == DamageMode::ReuseIfUnchanged {
        if let Some(mut session) = cache.take(&key) {
            match capture_frame_on_session(&mut session, true, deadline) {
                Ok((outcome, reuse)) => {
                    match reuse {
                        FrameReuse::Reusable => cache.insert(key, session),
                        FrameReuse::Destroy => session.destroy(),
                    }
                    return Ok(outcome);
                }
                Err(WaylandCaptureError::SessionStopped) => {
                    // Cached session stopped (unshared, locked, closed, or probe race); reopen once.
                    session.destroy();
                }
                Err(err) => {
                    session.destroy();
                    return Err(err);
                }
            }
        }
    } else {
        cache.remove_and_destroy(&key);
    }

    let mut session = open_capture_session(&spec.socket_path, &spec.target, deadline)?;
    match capture_frame_on_session(&mut session, false, deadline) {
        Ok((outcome, reuse)) => {
            match reuse {
                FrameReuse::Reusable => cache.insert(key, session),
                FrameReuse::Destroy => session.destroy(),
            }
            Ok(outcome)
        }
        Err(err) => {
            session.destroy();
            Err(err)
        }
    }
}

/// Whether Fulcrum listed the window a capture is of as one the thread it is
/// for opened. Anything it did not list so is not.
pub(super) fn shows_own_window(spec: &CaptureSpec) -> bool {
    match (&spec.target, &spec.snapshot, &spec.thread) {
        (CaptureTarget::Window { id }, Some(desktop), Some(thread)) => window_of_thread(desktop, id, thread).is_some(),
        _ => false,
    }
}

fn run_capture_spec(spec: &CaptureSpec, cache: &mut CaptureSessionCache) -> Result<CaptureOutcome, FulcrumError> {
    let mut through_share_key = false;
    let outcome = match capture_with_cache(spec, cache) {
        Ok(outcome) => outcome,
        Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped)
            if let Some(alias_path) = spec.alias_socket_path.as_ref() =>
        {
            match capture_frame_on_socket(alias_path, &spec.target, spec.timeout) {
                Ok(frame) => {
                    through_share_key = true;
                    SessionFrameOutcome::Captured(frame)
                }
                Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped) => {
                    return Err(classify_capture_refusal(
                        &spec.target,
                        spec.snapshot.as_ref(),
                        spec.thread.as_deref(),
                    ));
                }
                Err(WaylandCaptureError::OutputNotFound) => {
                    return Err(classify_capture_refusal(
                        &spec.target,
                        spec.snapshot.as_ref(),
                        spec.thread.as_deref(),
                    ));
                }
                Err(WaylandCaptureError::Failed(msg)) => return Err(FulcrumError::Unavailable(msg)),
            }
        }
        Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped) => {
            return Err(classify_capture_refusal(
                &spec.target,
                spec.snapshot.as_ref(),
                spec.thread.as_deref(),
            ));
        }
        Err(WaylandCaptureError::OutputNotFound) => {
            return Err(classify_capture_refusal(
                &spec.target,
                spec.snapshot.as_ref(),
                spec.thread.as_deref(),
            ));
        }
        Err(WaylandCaptureError::Failed(msg)) => return Err(FulcrumError::Unavailable(msg)),
    };

    let raw = match outcome {
        SessionFrameOutcome::Captured(frame) => frame,
        SessionFrameOutcome::Unchanged { title, app_id } => {
            return Ok(CaptureOutcome::Unchanged(match &spec.target {
                CaptureTarget::Window { id } => {
                    let norm = normalize_window_id(id);
                    let snap_win = spec
                        .snapshot
                        .as_ref()
                        .and_then(|ctx| ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm));
                    let app_id = app_id
                        .filter(|s| !s.is_empty())
                        .or_else(|| snap_win.map(|w| w.app_id.clone()).filter(|s| !s.is_empty()));
                    let title = title
                        .filter(|s| !s.is_empty())
                        .or_else(|| snap_win.map(|w| w.title.clone()).filter(|s| !s.is_empty()));
                    UnchangedCapture {
                        kind: SHARE_KIND_WINDOW.to_string(),
                        target: norm,
                        app_id,
                        title,
                    }
                }
                CaptureTarget::Display { name } => UnchangedCapture {
                    kind: SHARE_KIND_DISPLAY.to_string(),
                    target: name.clone(),
                    app_id: None,
                    title: None,
                },
            }));
        }
    };

    let encoded = encode_capture_frame(&raw, spec.crop).map_err(|msg| {
        if msg.contains("outside the window bounds") {
            FulcrumError::InvalidRequest(msg)
        } else {
            FulcrumError::Unavailable(msg)
        }
    })?;

    match &spec.target {
        CaptureTarget::Window { id } => {
            let norm = normalize_window_id(id);
            let snap_win = spec
                .snapshot
                .as_ref()
                .and_then(|ctx| ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm));
            let scale = snap_win
                .and_then(|w| w.display.as_deref())
                .and_then(|dname| {
                    spec.snapshot
                        .as_ref()
                        .and_then(|ctx| ctx.displays.iter().find(|d| d.name == dname))
                })
                .map(|d| u32::try_from(d.scale).unwrap_or(120))
                .filter(|&s| s > 0)
                .unwrap_or(120);
            let snap_dims = snap_win
                .and_then(|w| w.rect.as_ref())
                .and_then(|r| Some((u32::try_from(r.width).ok()?, u32::try_from(r.height).ok()?)))
                .filter(|&(w, h)| w > 0 && h > 0);
            // Only reuse snapshot logical size when its scaled pixels match the frame so input coordinates stay aligned after a resize.
            let (logical_width, logical_height) = match snap_dims {
                Some((sw, sh)) if expected_window_capture_pixel_size(sw, sh, scale) == (raw.width, raw.height) => {
                    (Some(sw), Some(sh))
                }
                _ => (
                    Some(((u64::from(raw.width) * 120 + u64::from(scale) / 2) / u64::from(scale)).max(1) as u32),
                    Some(((u64::from(raw.height) * 120 + u64::from(scale) / 2) / u64::from(scale)).max(1) as u32),
                ),
            };
            let app_id = raw
                .app_id
                .filter(|s| !s.is_empty())
                .or_else(|| snap_win.map(|w| w.app_id.clone()).filter(|s| !s.is_empty()));
            let title = raw
                .title
                .filter(|s| !s.is_empty())
                .or_else(|| snap_win.map(|w| w.title.clone()).filter(|s| !s.is_empty()));
            Ok(CaptureOutcome::Captured(CapturePayload {
                kind: SHARE_KIND_WINDOW.to_string(),
                target: norm,
                app_id,
                title,
                width: encoded.width,
                height: encoded.height,
                logical_width,
                logical_height,
                scale,
                mime: encoded.mime,
                bytes: encoded.bytes,
                data_base64: encoded.data_base64,
                owned: !through_share_key && shows_own_window(spec),
            }))
        }
        CaptureTarget::Display { name } => {
            let snap_disp = spec
                .snapshot
                .as_ref()
                .and_then(|ctx| ctx.displays.iter().find(|d| d.name == *name));
            let scale = snap_disp
                .and_then(|d| u32::try_from(d.scale).ok())
                .filter(|&v| v > 0)
                .unwrap_or(120);
            Ok(CaptureOutcome::Captured(CapturePayload {
                kind: SHARE_KIND_DISPLAY.to_string(),
                target: name.clone(),
                app_id: None,
                title: None,
                width: encoded.width,
                height: encoded.height,
                logical_width: None,
                logical_height: None,
                scale,
                mime: encoded.mime,
                bytes: encoded.bytes,
                data_base64: encoded.data_base64,
                owned: false,
            }))
        }
    }
}
