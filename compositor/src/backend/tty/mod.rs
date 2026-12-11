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
    io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    rc::Rc,
};

use fulcrum_sys::{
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
    model::damage::DamageTracker,
    state::{Backend, Drawn},
};

const SOURCE_SESSION: u64 = 1;
const SOURCE_DRM: u64 = 2;
const SOURCE_INPUT: u64 = 3;
const SOURCE_UEVENT: u64 = 4;

mod drm;
mod input;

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

pub struct Tty {
    session: Rc<RefCell<Session>>,
    device: Device,
    device_path: PathBuf,
    monitors: Vec<Monitor>,
    input: Input,
    uevents: Uevents,
    /// The keys held, for the backend's own chords.
    modifiers: Vec<u32>,
    /// Where Ctrl+Alt+Del is said, if anywhere.
    ctrl_alt_del: Option<PathBuf>,
    /// The GPU, if it draws the frames.
    gpu: Option<Gpu>,
}

/// Every `/dev/dri/card*`, in order.
fn cards() -> Vec<PathBuf> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/dev/dri").map_or_default(|entries| {
        entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("card"))
            })
            .collect()
    });
    cards.sort();
    cards
}

/// Starts the TTY backend: opens the seat, the first DRM device that has a
/// monitor, and every input device, and lights each connected monitor.
/// Ctrl+Alt+Del is said at `ctrl_alt_del`, where it is named.
pub fn init(state: &mut State, ctrl_alt_del: Option<PathBuf>) -> io::Result<()> {
    let session = Rc::new(RefCell::new(Session::open()?));
    log::info!("session opened through seatd seat={}", session.borrow().seat);

    let mut chosen = None;
    for path in cards() {
        let fd = match session.borrow_mut().open_device(&path) {
            Ok(fd) => fd,
            Err(error) => {
                log::warning!("could not open {}: {error}", path.display());
                continue;
            }
        };
        match Device::new(fd) {
            Ok(device) => {
                let has_monitor = device.resources().is_ok_and(|(_, connectors)| {
                    connectors
                        .iter()
                        .any(|id| device.connector(*id).is_ok_and(|connector| connector.connected))
                });
                if has_monitor || chosen.is_none() {
                    chosen = Some((path, device));
                }
                if has_monitor {
                    break;
                }
            }
            Err(error) => log::warning!("{} is not a display device: {error}", path.display()),
        }
    }
    let (device_path, device) = chosen.ok_or_else(|| io::Error::other("no DRM device with dumb buffers"))?;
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
                log::info!("renderer=gles gpu={}", gpu.renderer.gles().renderer());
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
        device_path,
        monitors: Vec::new(),
        input,
        uevents,
        modifiers: Vec::new(),
        ctrl_alt_del,
        gpu,
    };
    tty.scan(state);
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
                log::info!("the session is paused: another virtual terminal is showing");
                // No display shows an ask now, so its wait starts afresh.
                state.ask_set_covered(true);
                self.input.remove_all();
                for event in self.input.dispatch() {
                    self.handle_input(state, event);
                }
                for monitor in &mut self.monitors {
                    monitor.needs_modeset = true;
                    // What the display shows when it comes back is not known.
                    if let Some(cursor) = &mut monitor.cursor {
                        cursor.showing = None;
                    }
                    if std::mem::take(&mut monitor.flip_pending) {
                        state.frame_cancelled(monitor.output);
                    } else {
                        state.clear_output_pacing_phase(monitor.output);
                    }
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
                self.scan(state);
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
        let Some(monitor) = self.monitors.iter_mut().find(|monitor| monitor.output == output) else {
            return Drawn::Nothing;
        };
        if monitor.flip_pending {
            return Drawn::Nothing;
        }
        let back = 1 - monitor.front;
        // Put compositor pointers on the cursor plane to avoid frame redraws; composite client cursors in-frame.
        let pointer = state.pointer_image(output);
        let on_plane: Option<Option<CursorShown>> = match (&monitor.cursor, pointer, &monitor.buffers) {
            (Some(plane), PointerImage::Own { cursor, at }, Buffers::Gpu(_))
                if cursor.image.width as u32 <= plane.size.0 && cursor.image.height as u32 <= plane.size.1 =>
            {
                Some(Some((cursor, at)))
            }
            (Some(_), PointerImage::None, Buffers::Gpu(_)) => Some(None),
            _ => None,
        };
        let framebuffer = match &mut monitor.buffers {
            Buffers::Dumb(buffers) => {
                // Render GPU-only dma-bufs via the GPU when present alongside dumb buffers, then copy on CPU.
                let image = match self.gpu.as_mut() {
                    Some(gpu) => state
                        .scene_with_cursor(output)
                        .and_then(|scene| gpu.renderer.draw_to_image(state, &scene).ok()),
                    None => state.render_output_with_cursor(output),
                };
                let Some(image) = image else {
                    return Drawn::Nothing;
                };
                buffers[back].write(&image.pixels, image.width as u32);
                Some(buffers[back].framebuffer)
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
                if monitor.needs_modeset || monitor.damage.changes(state, &scene) {
                    let buffer = &mut buffers[back];
                    let age = match buffer.holds {
                        Some(held) if !monitor.needs_modeset => (monitor.frames + 1 - held) as usize,
                        _ => 0,
                    };
                    let damage = monitor.damage.damage(state, &scene, age);
                    gpu.renderer.draw_frame(state, &scene, &buffer.target, &damage);
                    monitor.frames += 1;
                    buffer.holds = Some(monitor.frames);
                    Some(buffer.framebuffer)
                } else {
                    None
                }
            }
        };
        let mut changes: Vec<Change> = Vec::new();
        if let Some(framebuffer) = framebuffer {
            changes.push((monitor.plane, monitor.props.plane_fb, u64::from(framebuffer)));
        }
        if monitor.needs_modeset {
            let size = (u32::from(monitor.mode.hdisplay), u32::from(monitor.mode.vdisplay));
            changes.extend(drm::modeset(monitor, size, monitor.mode_blob));
        }
        let wanted = on_plane.flatten();
        let crtc = monitor.crtc;
        let mut wrote = false;
        if let Some(plane) = &mut monitor.cursor
            && !plane.shows(wanted.as_ref())
        {
            wrote = plane.changes(crtc, wanted.as_ref(), &mut changes);
        }
        if changes.is_empty() {
            return Drawn::Nothing;
        }
        let commit_start = crate::timing::start();
        match self.device.commit(&changes, monitor.needs_modeset, false) {
            Ok(()) => {
                crate::timing::record_kms_commit(commit_start, framebuffer.is_some());
                if framebuffer.is_some() {
                    monitor.front = back;
                }
                if let Some(retired) = monitor.retired.take() {
                    release(&self.device, retired);
                }
                if let Some(plane) = &mut monitor.cursor {
                    if wrote {
                        plane.front = 1 - plane.front;
                    }
                    plane.showing = wanted;
                }
                monitor.needs_modeset = false;
                monitor.flip_pending = true;
                if framebuffer.is_some() {
                    Drawn::Flip
                } else {
                    Drawn::CursorFlip
                }
            }
            Err(error) => {
                log::warning!("could not show a frame on {}: {error}", monitor.name);
                // Drop the cursor plane permanently on commit failure unless PermissionDenied indicates an inactive VT.
                if error.kind() != io::ErrorKind::PermissionDenied && monitor.cursor.take().is_some() {
                    log::warning!("the pointer is drawn with the frame on {}", monitor.name);
                }
                Drawn::Nothing
            }
        }
    }

    /// Shows a monitor in another of its modes: new buffers of its size,
    /// set with the next frame's commit. A mode the kernel would refuse is an
    /// error, and the monitor keeps the mode it shows.
    fn set_mode(&mut self, state: &mut State, output: u64, wanted: (i32, i32, i32)) -> Result<(), String> {
        let Some(index) = self.monitors.iter().position(|monitor| monitor.output == output) else {
            return Err("no such monitor".into());
        };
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
        let buffers = match self.gpu.as_ref().map(|gpu| gpu.buffers(&self.device, width, height)) {
            Some(Ok(buffers)) => Buffers::Gpu(buffers),
            _ => Buffers::Dumb([
                self.device
                    .dumb_buffer(width, height)
                    .map_err(|error| error.to_string())?,
                self.device
                    .dumb_buffer(width, height)
                    .map_err(|error| error.to_string())?,
            ]),
        };
        let blob = match self.device.mode_blob(&mode) {
            Ok(blob) => blob,
            Err(error) => {
                release(&self.device, buffers);
                return Err(error.to_string());
            }
        };
        let monitor = &self.monitors[index];
        let mut trial = vec![(monitor.plane, monitor.props.plane_fb, u64::from(buffers.framebuffer(0)))];
        trial.extend(drm::modeset(monitor, (width, height), blob));
        if let Err(error) = self.device.commit(&trial, true, true)
            && error.kind() != io::ErrorKind::PermissionDenied
        {
            release(&self.device, buffers);
            self.device.destroy_blob(blob);
            return Err(format!(
                "{} cannot show {width}x{height} at {} mHz: {error}",
                monitor.name, wanted.2
            ));
        }
        let monitor = &mut self.monitors[index];
        let old = std::mem::replace(&mut monitor.buffers, buffers);
        if let Some(older) = monitor.retired.replace(old) {
            release(&self.device, older);
        }
        let monitor = &mut self.monitors[index];
        monitor.mode = mode;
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
        state.set_output_mode(output, wanted);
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
            SOURCE_DRM => {
                let flips = self.device.read_flips().unwrap_or_default();
                for flip in flips {
                    if let Some(monitor) = self.monitors.iter_mut().find(|monitor| monitor.crtc == flip.crtc) {
                        monitor.flip_pending = false;
                        let shown = crate::presentation::Shown::flip(flip.seconds, flip.microseconds, flip.sequence);
                        let pace = matches!(monitor.buffers, Buffers::Gpu(_));
                        state.frame_shown_at(monitor.output, shown, pace);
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
                        log::info!("udev says the DRM device changed path={}", self.device_path.display());
                        self.scan(state);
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
            _ => {}
        }
        // Drain seatd events buffered during synchronous requests because the socket is already empty and will not wake epoll.
        while self.session.borrow().has_queued() {
            self.session_events(state);
        }
    }
}
