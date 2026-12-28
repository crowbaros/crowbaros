//! The TTY backend: the compositor on a virtual terminal, with the seat from
//! seatd, displays through the kernel's mode setting, and input through
//! libinput.
//!
//! Each connected monitor gets a CRTC, its primary plane, and two buffers.
//! The compositor draws an output into the buffer the display is not
//! showing, and an atomic commit flips to it; the kernel's flip event ends
//! the frame's wait.
//!
//! The buffers are the GPU's where it can: GBM buffers the display scans out,
//! drawn by the GLES renderer. Where GBM or EGL is missing, they are dumb
//! buffers drawn by the CPU renderer. `FULCRUM_RENDERER=cpu` asks for the CPU
//! renderer. Where the GPU cannot draw into a buffer one display shows, that
//! display gets dumb buffers too, and the GPU draws its frame to the side
//! for the CPU to copy: the GPU alone can show the dma-bufs it imported. The
//! compositor draws the pointer itself (see [`draw_pointer`]): a TTY has no
//! cursor of its own.
//!
//! The GPU draws into a GBM buffer only what changed since the frame that
//! buffer holds (see `damage.rs`). After a switch back, it draws all of it.
//!
//! Where the display has a cursor plane, the compositor's own pointer image
//! goes on it, above the frame, so that moving the pointer only moves the
//! plane and redraws no frame. A client's cursor surface is still drawn with
//! the frame, so that it covers no frame, as is an image larger
//! than the plane takes. A display that refuses the plane has the pointer
//! drawn with the frame from then on.
//!
//! When the person switches to another virtual terminal, seatd takes the
//! devices back. The compositor stops drawing and reading input until it is
//! switched back to, and then sets every mode again.
//!
//! The compositor reads the keyboard itself, so the kernel never sees
//! Ctrl+Alt+Del, which on a console reboots. Where Base names a socket for
//! it, the compositor says `ctrl-alt-del` there, and Base reboots.

use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    os::fd::{AsFd, AsRawFd, OwnedFd},
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use fulcrum_sys::{
    dmabuf::{sync_file_ready, wait_sync_file},
    drm::{Change, Device},
    gles::Target,
    libinput::{Input, Opener},
};

use crate::{
    State,
    backend::{
        session::{Session, SessionEvent},
        uevent::Uevents,
    },
    cursor::PointerImage,
    log,
    model::{damage::DamageTracker, output::TrialPhase, surface::GpuContent},
    state::{Backend, Drawn},
};

const SOURCE_SESSION: u64 = 1;
const SOURCE_DRM: u64 = 2;
const SOURCE_INPUT: u64 = 3;
const SOURCE_UEVENT: u64 = 4;
const SOURCE_MIRROR: u64 = 5;
const SOURCE_FENCE_BASE: u64 = 1024;

mod cards;
mod drm;
mod input;
mod mirror;
mod scanout;

use drm::{Buffers, CursorShown, Gpu, Monitor, release};
use input::add_input_devices;

/// Opens libinput's devices through the seat.
struct SeatOpener(Rc<RefCell<Session>>);

impl Opener for SeatOpener {
    fn open(&mut self, path: &Path, _flags: i32) -> Result<OwnedFd, i32> {
        self.0
            .borrow_mut()
            .open_device(path)
            .map_err(|error| error.raw_os_error().unwrap_or(rustix::io::Errno::NODEV.raw_os_error()))
    }

    fn close(&mut self, fd: OwnedFd) {
        self.0.borrow_mut().close_device(fd);
    }
}

pub(super) struct PendingCommit {
    output: u64,
    fence: OwnedFd,
    draw_started: Instant,
    fence_created: Option<Instant>,
    changes: Vec<Change>,
    modeset: bool,
    refused_in_fence: bool,
    back: usize,
    wrote_cursor: bool,
    wanted_cursor: Option<CursorShown>,
    sampled: Vec<Rc<GpuContent>>,
}

pub(super) enum FenceWait {
    Release {
        output: Option<u64>,
        fence: OwnedFd,
        draw_started: Instant,
        fence_created: Option<Instant>,
        sampled: Vec<Rc<GpuContent>>,
    },
    Commit(PendingCommit),
}

pub(super) fn cancel_pending_commit(fences: &mut HashMap<u64, FenceWait>, state: &mut State, source: u64) {
    let Some(FenceWait::Commit(pending)) = fences.remove(&source) else {
        return;
    };
    if !pending.sampled.is_empty() && !sync_file_ready(pending.fence.as_fd()) {
        fences.insert(
            source,
            FenceWait::Release {
                output: None,
                fence: pending.fence,
                draw_started: pending.draw_started,
                fence_created: pending.fence_created,
                sampled: pending.sampled,
            },
        );
        return;
    }
    state.unwatch(pending.fence.as_fd());
    drop(pending.fence);
    state.release_gpu_content(pending.sampled);
}

pub struct Tty {
    session: Rc<RefCell<Session>>,
    device: Device,
    monitors: Vec<Monitor>,
    mirrors: Vec<mirror::Mirror>,
    input: Input,
    uevents: Uevents,
    /// The keys held, for the backend's own chords.
    modifiers: Vec<u32>,
    /// Where Ctrl+Alt+Del is said, if anywhere.
    ctrl_alt_del: Option<PathBuf>,
    /// The GPU, if it draws the frames.
    gpu: Option<Gpu>,
    fences: HashMap<u64, FenceWait>,
    next_fence_source: u64,
}

/// Starts the TTY backend: opens the seat, the first DRM device that has a
/// monitor, and every input device, and lights each connected monitor.
/// Ctrl+Alt+Del is said at `ctrl_alt_del`, where it is named.
pub fn init(state: &mut State, ctrl_alt_del: Option<PathBuf>) -> io::Result<()> {
    let session = Rc::new(RefCell::new(Session::open()?));
    log::info!("session opened through seatd seat={}", session.borrow().seat);

    let mut devices = Vec::new();
    for path in cards::cards() {
        let fd = match session.borrow_mut().open_device(&path) {
            Ok(fd) => fd,
            Err(error) => {
                log::warning!("could not open {}: {error}", path.display());
                continue;
            }
        };
        match Device::new(fd) {
            Ok(device) => {
                devices.push((path, device));
            }
            Err(error) => log::warning!("{} is not a display device: {error}", path.display()),
        }
    }
    let main = main_card(&devices, |(_, device)| {
        device.resources().is_ok_and(|(_, connectors)| {
            connectors
                .into_iter()
                .any(|id| device.connector(id).is_ok_and(|c| c.connected && !c.modes.is_empty()))
        })
    })
    .ok_or_else(|| io::Error::other("no DRM device with dumb buffers"))?;
    let (device_path, device) = devices.remove(main);
    log::info!("DRM device opened path={}", device_path.display());

    let mut input = Input::new(Box::new(SeatOpener(session.clone())))?;
    for path in add_input_devices(&mut input) {
        log::warning!("libinput did not take {}", path.display());
    }
    let uevents = Uevents::open()?;
    let gpu = if std::env::var_os("FULCRUM_RENDERER").is_some_and(|renderer| renderer == "cpu") {
        log::info!("renderer=cpu reason=FULCRUM_RENDERER");
        None
    } else {
        match Gpu::new(&device) {
            Ok(gpu) => {
                log::info!(
                    "renderer=gles gpu={} native_fence={}",
                    gpu.renderer.gles().renderer(),
                    gpu.renderer.gles().supports_native_fence()
                );
                Some(gpu)
            }
            Err(error) => {
                log::info!("renderer=cpu reason={error}");
                None
            }
        }
    };

    let mut tty = Tty {
        session,
        device,
        monitors: Vec::new(),
        mirrors: devices
            .into_iter()
            .filter_map(
                |(path, device)| match mirror::Mirror::start(state, path.clone(), device) {
                    Ok(card) => Some(card),
                    Err(error) => {
                        log::warning!("could not start mirror on {}: {error}", path.display());
                        None
                    }
                },
            )
            .collect(),
        input,
        uevents,
        modifiers: Vec::new(),
        ctrl_alt_del,
        gpu,
        fences: HashMap::new(),
        next_fence_source: SOURCE_FENCE_BASE,
    };
    tty.scan_displays(state);
    // Prefer the GPU render node for client dma-buf allocation when EGL names one.
    let render_node = tty
        .gpu
        .as_ref()
        .and_then(|gpu| gpu.renderer.gles().render_node())
        .and_then(|path| rustix::fs::stat(&path).ok());
    // Import client dma-bufs on the GPU when it renders monitors; otherwise copy on CPU.
    match render_node.or_else(|| rustix::fs::fstat(tty.device.fd()).ok()) {
        Some(stat) => match &tty.gpu {
            Some(gpu) => state.offer_dmabuf_on_gpu(stat.st_rdev, gpu.renderer.gles().clone()),
            None => state.offer_dmabuf(stat.st_rdev),
        },
        None => log::warning!("no linux-dmabuf: the DRM device could not be named"),
    }
    // Import sync timelines on the display device whose syncobjs every driver on it shares.
    match tty.device.fd().try_clone_to_owned() {
        Ok(device) => state.offer_explicit_sync(device),
        Err(error) => log::warning!("no explicit sync: {error}"),
    }
    state.watch(tty.session.borrow().fd(), SOURCE_SESSION)?;
    state.watch(tty.device.fd(), SOURCE_DRM)?;
    state.watch(tty.input.fd(), SOURCE_INPUT)?;
    state.watch(tty.uevents.fd(), SOURCE_UEVENT)?;
    state.set_backend(tty);
    Ok(())
}

impl Tty {
    fn scan_displays(&mut self, state: &mut State) {
        self.scan(state);
        for card in &mut self.mirrors {
            card.scan(!self.monitors.is_empty());
        }
    }

    fn alloc_fence_source(&mut self) -> u64 {
        const MAX_SOURCE: u64 = (1 << 56) - 1;
        loop {
            let source = self.next_fence_source;
            self.next_fence_source = if source >= MAX_SOURCE {
                SOURCE_FENCE_BASE
            } else {
                source + 1
            };
            if !self.fences.contains_key(&source) {
                return source;
            }
        }
    }

    fn watch_release_fence(
        &mut self,
        state: &State,
        output: Option<u64>,
        fence: OwnedFd,
        draw_started: Instant,
        fence_created: Option<Instant>,
        sampled: Vec<Rc<GpuContent>>,
    ) {
        let track_completion = output.is_some_and(|id| state.output_is_paced(id)) || crate::timing::is_active();
        if sampled.is_empty() && !track_completion {
            return;
        }
        if sync_file_ready(fence.as_fd()) {
            crate::timing::record_gpu_fence_wait(fence_created);
            for gpu in &sampled {
                debug_assert!(Rc::strong_count(gpu) > 1);
            }
            return;
        }
        let source = self.alloc_fence_source();
        if let Err(error) = state.watch(fence.as_fd(), source) {
            log::warning!("could not watch GPU release fence: {error}");
            let _ = wait_sync_file(fence.as_fd());
            crate::timing::record_gpu_fence_wait(fence_created);
            for gpu in &sampled {
                debug_assert!(Rc::strong_count(gpu) > 1);
            }
            return;
        }
        self.fences.insert(
            source,
            FenceWait::Release {
                output,
                fence,
                draw_started,
                fence_created,
                sampled,
            },
        );
    }

    fn apply_commit_success(
        device: &Device,
        monitor: &mut Monitor,
        back: usize,
        has_framebuffer: bool,
        wrote_cursor: bool,
        wanted_cursor: Option<CursorShown>,
    ) {
        if has_framebuffer {
            monitor.front = back;
        }
        if let Some(retired) = monitor.retired.take() {
            release(device, retired);
        }
        if let Some(plane) = &mut monitor.cursor {
            if wrote_cursor {
                plane.front = 1 - plane.front;
            }
            plane.state.committed(wanted_cursor);
        }
        monitor.needs_modeset = false;
        monitor.initial_fallbacks.clear();
        monitor.flip_pending = true;
    }

    fn fence_ready(&mut self, state: &mut State, source: u64) {
        let Some(wait) = self.fences.remove(&source) else {
            return;
        };
        match wait {
            FenceWait::Release {
                output,
                fence,
                draw_started,
                fence_created,
                sampled,
            } => {
                state.unwatch(fence.as_fd());
                drop(fence);
                state.record_gpu_frame_finished(output, draw_started, fence_created);
                state.release_gpu_content(sampled);
            }
            FenceWait::Commit(pending) => {
                state.unwatch(pending.fence.as_fd());
                drop(pending.fence);
                state.record_gpu_frame_finished(Some(pending.output), pending.draw_started, pending.fence_created);
                state.release_gpu_content(pending.sampled);
                let Some(index) = self
                    .monitors
                    .iter()
                    .position(|monitor| monitor.output == pending.output)
                else {
                    return;
                };
                self.monitors[index].pending_fence = None;
                if !self.session.borrow().active {
                    let monitor = &mut self.monitors[index];
                    invalidate_gpu_damage(monitor);
                    monitor.flip_pending = false;
                    state.frame_cancelled(pending.output);
                    return;
                }
                let commit_start = crate::timing::start();
                match self.device.commit(&pending.changes, pending.modeset, false) {
                    Ok(()) => {
                        crate::timing::record_kms_commit(commit_start, true);
                        let monitor = &mut self.monitors[index];
                        if pending.refused_in_fence && monitor.in_fence_supported {
                            monitor.in_fence_supported = false;
                            log::info!(
                                "{} refused IN_FENCE_FD; waiting on GPU fences in the event loop",
                                monitor.name
                            );
                        }
                        Self::apply_commit_success(
                            &self.device,
                            monitor,
                            pending.back,
                            true,
                            pending.wrote_cursor,
                            pending.wanted_cursor,
                        );
                    }
                    Err(error) => {
                        let monitor = &mut self.monitors[index];
                        monitor.commit_failed(state, &error);
                        invalidate_gpu_damage(monitor);
                        monitor.flip_pending = false;
                        state.frame_cancelled(pending.output);
                    }
                }
            }
        }
    }

    fn session_events(&mut self, state: &mut State) {
        let events = match self.session.borrow_mut().dispatch() {
            Ok(events) => events,
            Err(error) => {
                log::error!("lost the seat: {error}");
                state.stop();
                return;
            }
        };
        for event in events {
            self.session_event(state, event);
        }
    }

    fn session_event(&mut self, state: &mut State, event: SessionEvent) {
        match event {
            SessionEvent::Disabled => {
                state.defer_idle_art();
                log::info!("the session is paused: another virtual terminal is showing");
                // No display shows an ask now, so its wait starts afresh.
                state.ask_set_covered(true);
                self.input.remove_all();
                for event in self.input.dispatch() {
                    self.handle_input(state, event);
                }
                let pending_fences: Vec<u64> = self
                    .monitors
                    .iter_mut()
                    .filter_map(|monitor| monitor.pending_fence.take())
                    .collect();
                for source in pending_fences {
                    cancel_pending_commit(&mut self.fences, state, source);
                }
                for monitor in &mut self.monitors {
                    monitor.needs_modeset = true;
                    // What the display shows when it comes back is not known.
                    if let Some(cursor) = &mut monitor.cursor {
                        cursor.state.reset();
                    }
                    if std::mem::take(&mut monitor.flip_pending) {
                        state.frame_cancelled(monitor.output);
                    } else {
                        state.clear_output_pacing_phase(monitor.output);
                    }
                }
                for card in &mut self.mirrors {
                    card.pause();
                }
                if let Err(error) = self.session.borrow_mut().acknowledge_disable() {
                    log::warning!("could not tell seatd the session is paused: {error}");
                }
            }
            SessionEvent::Enabled => {
                log::info!("the session is back");
                state.ask_set_covered(false);
                self.session.borrow_mut().active = true;
                // Re-enumerate input devices on VT resume in case hardware changed while away.
                let refused = add_input_devices(&mut self.input);
                log::debug!("libinput did not take {} input devices", refused.len());
                for event in self.input.dispatch() {
                    self.handle_input(state, event);
                }
                for monitor in &mut self.monitors {
                    monitor.needs_modeset = true;
                    state.clear_output_pacing_phase(monitor.output);
                }
                self.scan_displays(state);
                state.queue_redraw_all();
            }
        }
    }
}

impl Backend for Tty {
    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        if !self.session.borrow().active {
            return Drawn::Nothing;
        }
        let Some(index) = self.monitors.iter().position(|monitor| monitor.output == output) else {
            return Drawn::Nothing;
        };
        if index == 0 {
            for card in &mut self.mirrors {
                card.resume_after_draw();
            }
        }
        if self.monitors[index].flip_pending
            || (self.monitors[index].needs_modeset
                && state
                    .outputs()
                    .iter()
                    .find(|o| o.number == output)
                    .and_then(|o| o.trial.as_ref())
                    .is_some_and(|trial| trial.phase == TrialPhase::RestoreRefused))
        {
            return Drawn::Nothing;
        }
        let back = 1 - self.monitors[index].front;
        let pointer = state.pointer_image(output);
        let on_plane: Option<Option<CursorShown>> = {
            let monitor = &self.monitors[index];
            let cursor = monitor.cursor.as_ref().filter(|plane| plane.state.active());
            match (cursor, pointer, &monitor.buffers) {
                (Some(plane), PointerImage::Own { cursor, at }, Buffers::Gpu(_))
                    if cursor.image.width as u32 <= plane.size.0 && cursor.image.height as u32 <= plane.size.1 =>
                {
                    Some(Some((cursor, at)))
                }
                (Some(_), PointerImage::None, Buffers::Gpu(_)) => Some(None),
                _ => None,
            }
        };
        let draw_started = Instant::now();
        let (framebuffer, mut fence, fence_created, mut sampled) = {
            let monitor = &mut self.monitors[index];
            let due = monitor.needs_modeset || monitor.cursor.as_ref().is_some_and(|plane| !plane.state.active());
            match &mut monitor.buffers {
                Buffers::Dumb(buffers) => {
                    let Some(scene) = state.scene_with_cursor(output) else {
                        return Drawn::Nothing;
                    };
                    let gpu = self.gpu.as_mut();
                    let Some(image) = monitor.damage.picture(state, &scene, due, |scene| match gpu {
                        Some(gpu) => gpu.renderer.draw_to_image(state, scene).ok(),
                        None => Some(state.draw_scene(scene)),
                    }) else {
                        return Drawn::Nothing;
                    };
                    buffers[back].write(&image.pixels, image.width as u32);
                    (Some(buffers[back].framebuffer), None, None, Vec::new())
                }
                Buffers::Gpu(buffers) => {
                    let scene = if on_plane.is_some() {
                        state.scene(output)
                    } else {
                        state.scene_with_cursor(output)
                    };
                    let (Some(scene), Some(gpu)) = (scene, self.gpu.as_mut()) else {
                        return Drawn::Nothing;
                    };
                    if due || monitor.damage.changes(state, &scene) {
                        let buffer = &mut buffers[back];
                        let age = match buffer.holds {
                            Some(held) if !monitor.needs_modeset => (monitor.frames + 1 - held) as usize,
                            _ => 0,
                        };
                        let damage = monitor.damage.damage(state, &scene, age);
                        let (mut fence, mut sampled) = gpu.renderer.draw_frame(state, &scene, &buffer.target, &damage);
                        let fence_created = fence.as_ref().and_then(|_| crate::timing::start());
                        if fence.as_ref().is_some_and(|fd| sync_file_ready(fd.as_fd())) {
                            crate::timing::record_gpu_fence_wait(fence_created);
                            fence = None;
                            for gpu in &sampled {
                                debug_assert!(Rc::strong_count(gpu) > 1);
                            }
                            sampled.clear();
                        }
                        monitor.frames += 1;
                        buffer.holds = Some(monitor.frames);
                        (Some(buffer.framebuffer), fence, fence_created, sampled)
                    } else {
                        (None, None, None, Vec::new())
                    }
                }
            }
        };
        let mut changes: Vec<Change> = Vec::new();
        let wanted = on_plane.flatten();
        let (plane, in_fence_prop, in_fence_supported, needs_modeset, wrote) = {
            let monitor = &mut self.monitors[index];
            if let Some(framebuffer) = framebuffer {
                changes.push((
                    monitor.scanout.plane,
                    monitor.scanout.props.plane_fb,
                    u64::from(framebuffer),
                ));
            }
            if monitor.needs_modeset {
                let size = (u32::from(monitor.mode.hdisplay), u32::from(monitor.mode.vdisplay));
                changes.extend(drm::modeset(&monitor.scanout, size, monitor.mode_blob));
            }
            let crtc = monitor.scanout.crtc;
            let mut wrote = false;
            if let Some(plane) = &mut monitor.cursor
                && !plane.state.shows(wanted.as_ref())
            {
                wrote = plane.changes(crtc, wanted.as_ref(), &mut changes);
            }
            (
                monitor.scanout.plane,
                monitor.scanout.props.plane_in_fence_fd,
                monitor.in_fence_supported,
                monitor.needs_modeset,
                wrote,
            )
        };
        if changes.is_empty() {
            return Drawn::Nothing;
        }
        if let Some(fence_fd) = fence.take() {
            let mut refused_in_fence = false;
            if in_fence_supported && let Some(prop) = in_fence_prop {
                changes.push((plane, prop, fence_fd.as_raw_fd() as u64));
                let commit_start = crate::timing::start();
                match self.device.commit(&changes, needs_modeset, false) {
                    Ok(()) => {
                        crate::timing::record_kms_commit(commit_start, true);
                        Self::apply_commit_success(&self.device, &mut self.monitors[index], back, true, wrote, wanted);
                        self.watch_release_fence(state, Some(output), fence_fd, draw_started, fence_created, sampled);
                        return Drawn::Flip;
                    }
                    Err(error) if is_in_fence_refusal(&error) => {
                        changes.pop();
                        refused_in_fence = !needs_modeset;
                    }
                    Err(error) => {
                        let monitor = &mut self.monitors[index];
                        monitor.commit_failed(state, &error);
                        invalidate_gpu_damage(monitor);
                        self.watch_release_fence(state, None, fence_fd, draw_started, fence_created, sampled);
                        return Drawn::Nothing;
                    }
                }
            }
            let source = self.alloc_fence_source();
            match state.watch(fence_fd.as_fd(), source) {
                Ok(()) => {
                    let monitor = &mut self.monitors[index];
                    monitor.flip_pending = true;
                    monitor.pending_fence = Some(source);
                    self.fences.insert(
                        source,
                        FenceWait::Commit(PendingCommit {
                            output,
                            fence: fence_fd,
                            draw_started,
                            fence_created,
                            changes,
                            modeset: needs_modeset,
                            refused_in_fence,
                            back,
                            wrote_cursor: wrote,
                            wanted_cursor: wanted,
                            sampled,
                        }),
                    );
                    return Drawn::Flip;
                }
                Err(error) => {
                    log::warning!("could not watch GPU fence on {}: {error}", self.monitors[index].name);
                    let _ = wait_sync_file(fence_fd.as_fd());
                    crate::timing::record_gpu_fence_wait(fence_created);
                    drop(fence_fd);
                    for gpu in &sampled {
                        debug_assert!(Rc::strong_count(gpu) > 1);
                    }
                    sampled.clear();
                }
            }
        }
        let commit_start = crate::timing::start();
        match self.device.commit(&changes, needs_modeset, false) {
            Ok(()) => {
                crate::timing::record_kms_commit(commit_start, framebuffer.is_some());
                Self::apply_commit_success(
                    &self.device,
                    &mut self.monitors[index],
                    back,
                    framebuffer.is_some(),
                    wrote,
                    wanted,
                );
                if framebuffer.is_some() {
                    Drawn::Flip
                } else {
                    Drawn::CursorFlip
                }
            }
            Err(error) => {
                let monitor = &mut self.monitors[index];
                monitor.commit_failed(state, &error);
                if framebuffer.is_some() {
                    invalidate_gpu_damage(monitor);
                }
                Drawn::Nothing
            }
        }
    }

    fn mirrors_show_lock(&self) -> bool {
        self.mirrors.iter().all(mirror::Mirror::locked)
    }

    fn mode_ready(&self, output: u64) -> bool {
        self.monitors
            .iter()
            .any(|monitor| monitor.output == output && !monitor.needs_modeset)
    }

    fn preferred_mode(&self, output: u64) -> Option<(i32, i32, i32)> {
        self.monitors
            .iter()
            .find(|monitor| monitor.output == output)?
            .modes
            .iter()
            .find(|mode| mode.preferred())
            .map(drm::mode_triple)
    }

    /// Shows a monitor in another of its modes: new buffers of its size,
    /// set with the next frame's commit. A mode the kernel would refuse is an
    /// error, and the monitor keeps the mode it shows.
    fn set_mode(&mut self, state: &mut State, output: u64, wanted: (i32, i32, i32)) -> Result<(), String> {
        let Some(index) = self.monitors.iter().position(|monitor| monitor.output == output) else {
            return Err("no such monitor".into());
        };
        let fallback = consume_fallback(&mut self.monitors[index].initial_fallbacks, wanted);
        let mode = self.monitors[index]
            .modes
            .iter()
            .find(|mode| {
                (
                    i32::from(mode.hdisplay),
                    i32::from(mode.vdisplay),
                    mode.refresh_millihertz(),
                ) == wanted
            })
            .copied()
            .ok_or("the monitor has no such mode")?;
        let (width, height) = (u32::from(mode.hdisplay), u32::from(mode.vdisplay));
        let monitor = &self.monitors[index];
        let (buffers, blob) = self
            .prepare_mode(&monitor.scanout, &monitor.name, &mode, monitor.cursor.as_ref())
            .map_err(|error| {
                format!(
                    "{} cannot show {width}x{height} at {} mHz: {error}",
                    monitor.name, wanted.2
                )
            })?;
        if let Some(source) = self.monitors[index].pending_fence.take() {
            cancel_pending_commit(&mut self.fences, state, source);
            self.monitors[index].flip_pending = false;
            state.frame_cancelled(output);
        }
        let monitor = &mut self.monitors[index];
        if let Some(unused) = stage_mode_buffers(&mut monitor.buffers, &mut monitor.retired, buffers) {
            release(&self.device, unused);
        }
        if !fallback {
            monitor.initial_fallbacks.clear();
        }
        monitor.mode = mode;
        self.device.destroy_blob(monitor.mode_blob);
        monitor.mode_blob = blob;
        monitor.needs_modeset = true;
        monitor.front = 1;
        monitor.damage = DamageTracker::default();
        monitor.frames = 0;
        log::info!(
            "output mode name={} size={width}x{height} refresh={}",
            monitor.name,
            wanted.2
        );
        Ok(())
    }

    fn capture_scene_gpu(&mut self, state: &State, scene: &crate::model::scene::Scene) -> Option<crate::image::Image> {
        let gpu = self.gpu.as_mut()?;
        gpu.renderer.draw_to_image(state, scene).ok()
    }

    fn render_scene_to_target(
        &mut self,
        state: &State,
        scene: &crate::model::scene::Scene,
        target: &Target,
        damage: &[crate::geometry::Rect],
    ) -> bool {
        let Some(gpu) = self.gpu.as_mut() else {
            return false;
        };
        gpu.renderer.draw(state, scene, target, damage);
        true
    }

    fn ready(&mut self, state: &mut State, source: u64) {
        match source {
            SOURCE_SESSION => self.session_events(state),
            SOURCE_MIRROR => {
                let source = self
                    .monitors
                    .first()
                    .filter(|_| self.session.borrow().active)
                    .map(|monitor| monitor.output);
                mirror::present(
                    &mut self.mirrors,
                    state,
                    source,
                    self.gpu.as_mut().map(|gpu| &mut gpu.renderer),
                );
            }
            SOURCE_DRM => {
                let flips = self.device.read_flips().unwrap_or_default();
                for flip in flips {
                    if let Some(monitor) = self
                        .monitors
                        .iter_mut()
                        .find(|monitor| monitor.scanout.crtc == flip.crtc)
                    {
                        if !monitor.flip_pending || monitor.pending_fence.is_some() {
                            continue;
                        }
                        monitor.finish_flip(&self.device);
                        if !monitor.needs_modeset {
                            state.output_mode_shown(monitor.output);
                        }
                        let shown = crate::presentation::Shown::flip(flip.seconds, flip.microseconds, flip.sequence);
                        let pace = matches!(monitor.buffers, Buffers::Gpu(_));
                        let output = monitor.output;
                        state.frame_shown_at(output, shown, pace);
                        if self.monitors.first().is_some_and(|m| m.output == output) {
                            for card in &mut self.mirrors {
                                card.changed();
                            }
                        }
                    }
                }
            }
            SOURCE_INPUT => {
                for event in self.input.dispatch() {
                    self.handle_input(state, event);
                }
            }
            SOURCE_UEVENT => {
                for event in self.uevents.read() {
                    let subsystem = event.get("SUBSYSTEM").unwrap_or_default();
                    if subsystem == "drm" && event.get("HOTPLUG") == Some("1") {
                        log::info!(
                            "udev says the DRM device changed name={}",
                            event.get("DEVNAME").unwrap_or("unknown")
                        );
                        if self.session.borrow().active {
                            self.scan_displays(state);
                        }
                    } else if subsystem == "input"
                        && let Some(name) = event.get("DEVNAME").filter(|name| name.starts_with("input/event"))
                    {
                        let path = Path::new("/dev").join(name);
                        let sysname = name.trim_start_matches("input/").to_string();
                        match event.action.as_str() {
                            "add" if !self.input.has_device(&sysname) => {
                                if !self.input.add_device(&path) {
                                    log::warning!("libinput did not take {}", path.display());
                                }
                            }
                            "remove" => self.input.remove_device(&sysname),
                            _ => {}
                        }
                        for event in self.input.dispatch() {
                            self.handle_input(state, event);
                        }
                    }
                }
            }
            source if source >= SOURCE_FENCE_BASE => self.fence_ready(state, source),
            _ => {}
        }
        // Drain seatd events buffered during synchronous requests because the socket is already empty and will not wake epoll.
        while self.session.borrow().has_queued() {
            self.session_events(state);
        }
    }
}

fn main_card<T>(cards: &[T], connected: impl Fn(&T) -> bool) -> Option<usize> {
    cards
        .iter()
        .position(connected)
        .or_else(|| (!cards.is_empty()).then_some(0))
}

fn consume_fallback(fallbacks: &mut Vec<(i32, i32, i32)>, wanted: (i32, i32, i32)) -> bool {
    let Some(index) = fallbacks.iter().position(|candidate| *candidate == wanted) else {
        return false;
    };
    fallbacks.drain(..=index);
    true
}

fn stage_mode_buffers<T>(buffers: &mut T, retired: &mut Option<T>, next: T) -> Option<T> {
    let old = std::mem::replace(buffers, next);
    if retired.is_some() {
        Some(old)
    } else {
        *retired = Some(old);
        None
    }
}

fn invalidate_gpu_damage(monitor: &mut Monitor) {
    monitor.damage = DamageTracker::default();
    if let Buffers::Gpu(buffers) = &mut monitor.buffers {
        for buffer in buffers {
            buffer.holds = None;
        }
    }
}

fn is_in_fence_refusal(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported)
        || error.raw_os_error() == Some(rustix::io::Errno::RANGE.raw_os_error())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_first_connected_card_in_preference_order_wins_or_the_first_card_waits_for_hotplug() {
        for mask in 0u8..16 {
            let cards = [1, 2, 4, 8].map(|bit| mask & bit != 0);
            let index = super::main_card(&cards, |connected| *connected).unwrap();
            if mask == 0 {
                assert_eq!(index, 0);
            } else {
                assert!(cards[index]);
                assert!(!cards[..index].contains(&true));
            }
        }
        assert_eq!(super::main_card::<bool>(&[], |connected| *connected), None);
    }

    use std::os::unix::net::UnixStream;

    use rustix::event::{EventfdFlags, eventfd};

    use super::*;
    use crate::{
        client::Client,
        identity::Identity,
        model::{
            shm::{Buffer, Source},
            surface::Content,
        },
    };

    #[test]
    fn a_fallback_is_consumed_even_when_its_test_commit_is_refused() {
        let first = (1280, 720, 60_000);
        let preferred = (3840, 2160, 60_000);
        let mut fallbacks = vec![preferred, first];
        assert!(!consume_fallback(&mut fallbacks, (6144, 2560, 120_000)));
        assert_eq!(fallbacks, [preferred, first]);
        assert!(consume_fallback(&mut fallbacks, preferred));
        assert_eq!(fallbacks, [first]);
        assert!(consume_fallback(&mut fallbacks, first));
        assert!(fallbacks.is_empty());
        assert!(!consume_fallback(&mut fallbacks, preferred));
    }

    #[test]
    fn a_revert_before_the_first_frame_keeps_the_displayed_buffers_until_commit() {
        let mut buffers = 0;
        let mut retired = None;
        for next in 1..=4 {
            let unused = stage_mode_buffers(&mut buffers, &mut retired, next);
            assert_eq!(unused, (next > 1).then_some(next - 1));
            assert_eq!(buffers, next);
            assert_eq!(retired, Some(0));
        }
        assert_eq!(retired.take(), Some(0));
        assert_eq!(stage_mode_buffers(&mut buffers, &mut retired, 5), None);
        assert_eq!(retired, Some(4));
    }

    #[test]
    fn is_in_fence_refusal_classifies_driver_errors() {
        assert!(is_in_fence_refusal(&io::Error::from_raw_os_error(
            rustix::io::Errno::INVAL.raw_os_error()
        )));
        assert!(is_in_fence_refusal(&io::Error::from_raw_os_error(
            rustix::io::Errno::OPNOTSUPP.raw_os_error()
        )));
        assert!(is_in_fence_refusal(&io::Error::from_raw_os_error(
            rustix::io::Errno::RANGE.raw_os_error()
        )));
        assert!(!is_in_fence_refusal(&io::Error::from_raw_os_error(
            rustix::io::Errno::ACCESS.raw_os_error()
        )));
        assert!(!is_in_fence_refusal(&io::Error::from_raw_os_error(
            rustix::io::Errno::BUSY.raw_os_error()
        )));
    }

    #[test]
    fn cancel_pending_commit_preserves_unsignalled_sampled_buffers_and_releases_signalled_ones() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let texture = Rc::new(gles.upload(4, 4, &[0xff20_4080; 16]).unwrap());
        let mut state = State::new().unwrap();
        let (server, _peer) = UnixStream::pair().unwrap();
        state.clients.insert(1, Client::new(1, server, Identity::App).unwrap());
        let buf_id = state.next_resource();
        state.buffers.insert(
            buf_id,
            Buffer::new(
                1,
                88,
                Source::Gpu {
                    texture,
                    fourcc: fulcrum_sys::drm::FORMAT_XRGB8888,
                    modifier: 0,
                    capture_target: None,
                    dmabuf_fds: Vec::new(),
                },
                0,
                (4, 4),
                16,
                crate::image::format::XRGB8888,
            ),
        );
        let Content::Gpu(gpu) = state.take_content(buf_id, None, &mut None).unwrap() else {
            panic!("expected GPU content");
        };

        let mut fences: HashMap<u64, FenceWait> = HashMap::new();
        cancel_pending_commit(&mut fences, &mut state, SOURCE_FENCE_BASE + 99);
        assert!(fences.is_empty());

        let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let trigger = fence.try_clone().unwrap();
        let source = SOURCE_FENCE_BASE;
        state.watch(fence.as_fd(), source).unwrap();
        fences.insert(
            source,
            FenceWait::Commit(PendingCommit {
                output: 1,
                fence,
                draw_started: Instant::now(),
                fence_created: None,
                changes: Vec::new(),
                modeset: false,
                refused_in_fence: false,
                back: 0,
                wrote_cursor: false,
                wanted_cursor: None,
                sampled: vec![gpu.clone()],
            }),
        );
        state.let_go(Some(Content::Gpu(gpu)));
        assert_eq!(state.buffers[&buf_id].held, 1);

        cancel_pending_commit(&mut fences, &mut state, source);
        assert!(matches!(
            fences.get(&source),
            Some(FenceWait::Release { output: None, .. })
        ));
        assert_eq!(state.buffers[&buf_id].held, 1);

        let Some(FenceWait::Release { fence, sampled, .. }) = fences.remove(&source) else {
            panic!("expected Release wait");
        };
        rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
        fences.insert(
            source,
            FenceWait::Commit(PendingCommit {
                output: 1,
                fence,
                draw_started: Instant::now(),
                fence_created: None,
                changes: Vec::new(),
                modeset: false,
                refused_in_fence: false,
                back: 0,
                wrote_cursor: false,
                wanted_cursor: None,
                sampled,
            }),
        );
        cancel_pending_commit(&mut fences, &mut state, source);
        assert!(fences.is_empty());
        assert_eq!(state.buffers[&buf_id].held, 0);
    }
}
