use std::{
    io,
    os::fd::{AsFd, OwnedFd},
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use fulcrum_sys::drm::Device;
use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};

use super::{
    SOURCE_MIRROR,
    scanout::{Mirrors, Snapshot},
};
use crate::{
    State,
    geometry::Rect,
    image::Image,
    log,
    model::{
        redraw::Redraw,
        render::Renderer,
        scene::{Scene, fit},
    },
};

enum Request {
    Scan(bool),
    Frame(Arc<Snapshot>, bool),
    Pause(mpsc::Sender<()>),
    Stop,
}

struct Status {
    spare: Option<Snapshot>,
    serial: u64,
    modes: Vec<(i32, i32)>,
    ready: bool,
    locked: bool,
}

struct Channel<T> {
    sender: mpsc::Sender<T>,
    wake: Arc<OwnedFd>,
}

impl<T> Channel<T> {
    fn new() -> io::Result<(Self, mpsc::Receiver<T>)> {
        let (sender, receiver) = mpsc::channel();
        let wake = Arc::new(eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?);
        Ok((Self { sender, wake }, receiver))
    }

    fn send(&self, value: T) {
        if self.sender.send(value).is_ok() {
            notify(&self.wake);
        }
    }
}

fn notify(fd: &OwnedFd) {
    let _ = rustix::io::write(fd, &1u64.to_ne_bytes());
}

fn drain(fd: &OwnedFd) {
    let _ = rustix::io::read(fd, &mut [0u8; 8]);
}

fn report_until_stopped(
    status: Channel<Status>,
    worker: impl FnOnce(&Channel<Status>) -> io::Result<()>,
) -> io::Result<()> {
    let _stopped = WakeOnExit(status.wake.clone());
    let report = status;
    worker(&report)
}

struct WakeOnExit(Arc<OwnedFd>);

impl Drop for WakeOnExit {
    fn drop(&mut self) {
        notify(&self.0);
    }
}

#[derive(Default)]
struct Demand {
    spare: Option<Snapshot>,
    serial: u64,
    modes: Vec<(i32, i32)>,
    ready: bool,
    dirty: bool,
    deferred: bool,
    locked: bool,
}

impl Demand {
    fn submit(&mut self, unlocked_frame: bool) -> u64 {
        if unlocked_frame {
            self.locked = false;
        }
        self.serial += 1;
        self.ready = false;
        self.dirty = false;
        self.deferred = false;
        self.serial
    }

    fn update(&mut self, status: Status) {
        if status.serial == self.serial {
            if status.modes.is_empty() {
                self.spare = None;
            } else if status.spare.is_some() {
                self.spare = status.spare;
            }
            self.dirty |= self.modes != status.modes;
            self.modes = status.modes;
            self.ready = status.ready;
            self.locked = status.locked;
        }
    }

    fn due(&self) -> bool {
        self.dirty && self.ready
    }
}

pub(super) struct Mirror {
    requests: Channel<(u64, Request)>,
    reports: mpsc::Receiver<Status>,
    wake: Arc<OwnedFd>,
    demand: Demand,
}

impl Mirror {
    pub(super) fn start(state: &State, path: PathBuf, device: Device) -> io::Result<Self> {
        let (requests, inbox) = Channel::new()?;
        let (report, reports) = Channel::new()?;
        let wake = report.wake.clone();
        state.watch(wake.as_fd(), SOURCE_MIRROR)?;
        let commands = requests.wake.clone();
        thread::Builder::new().name("mirror".into()).spawn(move || {
            if let Err(error) =
                report_until_stopped(report, |status| run(Mirrors::new(device), commands, inbox, status))
            {
                log::warning!("mirror stopped path={}: {error}", path.display());
            }
        })?;
        Ok(Self {
            requests,
            reports,
            wake,
            demand: Demand::default(),
        })
    }

    fn send(&mut self, request: Request) {
        self.requests
            .send((self.demand.submit(matches!(request, Request::Frame(_, false))), request));
    }

    pub(super) fn resume_after_draw(&self) {
        if self.demand.deferred && self.demand.due() {
            notify(&self.wake);
        }
    }

    pub(super) fn changed(&mut self) {
        if !self.demand.dirty {
            self.demand.dirty = true;
            if self.demand.ready {
                notify(&self.wake);
            }
        }
    }

    pub(super) fn pause(&mut self) {
        let (send, recv) = mpsc::channel();
        self.send(Request::Pause(send));
        if let Err(mpsc::RecvTimeoutError::Timeout) = recv.recv_timeout(Duration::from_millis(500)) {
            log::warning!("mirror did not pause before the seat changed");
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.send(Request::Stop);
    }
}

fn run(
    mut displays: Mirrors,
    commands: Arc<OwnedFd>,
    inbox: mpsc::Receiver<(u64, Request)>,
    report: &Channel<Status>,
) -> io::Result<()> {
    let mut current = None;
    let mut serial = 0;
    let mut locked_since = None;
    let mut paused = false;
    loop {
        let fd = displays.fd();
        let mut fds = [PollFd::new(&commands, PollFlags::IN), PollFd::new(&fd, PollFlags::IN)];
        let count = if paused { 1 } else { 2 };
        if let Err(error) = poll(&mut fds[..count], None) {
            if error == rustix::io::Errno::INTR {
                continue;
            }
            return Err(error.into());
        }
        let mut spare = None;
        let flips = !fds[1].revents().is_empty();
        if !fds[0].revents().is_empty() {
            drain(&commands);
            for (number, request) in inbox.try_iter() {
                serial = number;
                match request {
                    Request::Scan(active) => {
                        paused = false;
                        current = None;
                        if active {
                            displays.scan();
                        } else {
                            displays.blank();
                        }
                    }
                    Request::Frame(image, locked) => {
                        spare = current.replace(image).and_then(Arc::into_inner);
                        locked_since = locked.then_some(locked_since.unwrap_or(serial));
                    }
                    Request::Pause(ack) => {
                        paused = true;
                        current = None;
                        displays.pause();
                        let _ = ack.send(());
                    }
                    Request::Stop => return Ok(()),
                }
            }
        }
        if !paused && flips {
            displays.flips()?;
        }
        if let Some(image) = &current {
            displays.present(image, serial);
        }
        if displays.shown(serial) {
            spare = current.take().and_then(Arc::into_inner);
        }
        report.send(Status {
            spare,
            serial,
            modes: displays.modes(),
            ready: displays.ready(),
            locked: !displays.connected() || locked_since.is_some_and(|start| displays.shown(start)),
        });
    }
}

impl Mirror {
    pub(super) fn scan(&mut self, active: bool) {
        self.send(Request::Scan(active));
        self.changed();
    }

    pub(super) fn locked(&self) -> bool {
        self.demand.locked
    }
}

pub(super) fn present(cards: &mut Vec<Mirror>, state: &State, output: Option<u64>, renderer: Option<&mut Renderer>) {
    cards.retain_mut(|card| {
        drain(&card.wake);
        loop {
            match card.reports.try_recv() {
                Ok(status) => card.demand.update(status),
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    state.unwatch(card.wake.as_fd());
                    return false;
                }
            }
        }
    });
    if !cards.iter().any(|card| card.demand.due()) {
        return;
    }
    let Some(output) = output.and_then(|number| state.outputs().iter().find(|o| o.number == number)) else {
        return;
    };
    let pending = matches!(
        output.redraw,
        Redraw::Scheduled | Redraw::Queued | Redraw::Waiting { again: true }
    );
    if pending
        && renderer.is_some()
        && !state.locked()
        && !cards.iter().any(|card| card.demand.due() && card.demand.deferred)
    {
        for card in cards.iter_mut().filter(|card| card.demand.due()) {
            card.demand.deferred = true;
        }
        return;
    }
    let Some(scene) = state.mirror_scene(output.number) else {
        return;
    };
    let source = scene.size;
    let Some(mode) = cards
        .iter()
        .filter(|card| card.demand.due())
        .flat_map(|card| card.demand.modes.iter().copied())
        .max_by_key(|&mode| {
            let area = fit(source, mode);
            (area.width, area.height)
        })
    else {
        return;
    };
    let scene = scene.fitted(mode);
    let mut snapshot = cards
        .iter_mut()
        .filter(|card| card.demand.due())
        .find_map(|card| card.demand.spare.take())
        .unwrap_or_else(|| Snapshot {
            image: Image::new(0, 0),
            damage: Default::default(),
            source,
        });
    snapshot.source = source;
    match renderer {
        Some(renderer) => {
            if let Err(error) = snapshot.draw(renderer, state, &scene) {
                log::warning!("could not draw mirror, blanking it: {error}");
                snapshot.damage = Default::default();
                snapshot.image = Image::new(scene.size.0, scene.size.1);
            }
        }
        None => {
            snapshot.damage = Default::default();
            snapshot.image = state.draw_scene(&scene);
        }
    }
    let image = Arc::new(snapshot);
    for card in cards.iter_mut().filter(|card| card.demand.due()) {
        card.send(Request::Frame(image.clone(), state.locked()));
        if pending {
            card.changed();
        }
    }
}

impl Snapshot {
    fn draw(&mut self, renderer: &mut Renderer, state: &State, scene: &Scene) -> io::Result<()> {
        let whole = Rect::new(0, 0, scene.size.0, scene.size.1);
        let damage = self.damage.damage(state, scene, 1);
        let area = damage.iter().fold(Rect::default(), |area, rect| area.union(rect));
        if area.is_empty() {
            return Ok(());
        }
        let area = if area.width > whole.width / 2 && area.height > whole.height / 2 {
            whole
        } else {
            area
        };
        let target = renderer.gles().offscreen(whole.width, whole.height)?;
        renderer.draw(state, scene, &target, &[area]);
        let frame = renderer.gles().frame(&target);
        let rect = (area.x, area.y, area.width, area.height);
        if area == whole {
            self.image = Image {
                width: whole.width,
                height: whole.height,
                pixels: frame.read_reusing(rect, std::mem::take(&mut self.image.pixels)),
            };
        } else {
            let pixels = frame.read(rect);
            for (y, row) in pixels.chunks_exact(area.width as usize).enumerate() {
                let start = (area.y as usize + y) * whole.width as usize + area.x as usize;
                self.image.pixels[start..start + row.len()].copy_from_slice(row);
            }
        }
        frame.finish();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mirror() -> (Mirror, mpsc::Receiver<(u64, Request)>, Channel<Status>) {
        let (requests, inbox) = Channel::new().unwrap();
        let (report, reports) = Channel::new().unwrap();
        let card = Mirror {
            requests,
            reports,
            wake: report.wake.clone(),
            demand: Demand::default(),
        };
        (card, inbox, report)
    }

    #[test]
    fn the_shared_copy_matches_the_largest_visible_picture_up_to_the_source_size() {
        let mut state = State::new().unwrap();
        let source = (6144, 2560);
        let output = state.add_output("HEADLESS-1", source, 60_000);
        for (modes, expected) in [
            (vec![(7680, 4320)], source),
            (vec![source], source),
            (vec![(1280, 720)], (1280, 533)),
            (vec![(3840, 2160)], (3840, 1600)),
            (vec![(2160, 3840), (2560, 1080)], (2560, 1067)),
        ] {
            let (card, inbox, report) = mirror();
            report.send(Status {
                spare: None,
                serial: 0,
                modes,
                ready: true,
                locked: false,
            });
            present(&mut vec![card], &state, Some(output), None);
            let (_, Request::Frame(snapshot, _)) = inbox.try_recv().unwrap() else {
                panic!();
            };
            assert_eq!(snapshot.source, source);
            assert_eq!((snapshot.image.width, snapshot.image.height), expected);
        }
    }

    #[test]
    fn a_returned_mirror_buffer_tracks_its_own_pixels_across_partial_and_whole_draws() {
        use crate::model::scene::Element;
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let source = (64, 40);
        let output = state.add_output("HEADLESS-1", source, 60_000);
        let mut scene = state.mirror_scene(output).unwrap();
        let mut snapshot = Snapshot {
            image: Image::new(0, 0),
            damage: Default::default(),
            source,
        };
        snapshot.draw(&mut renderer, &state, &scene).unwrap();
        let pixels = snapshot.image.pixels.as_ptr();
        for x in [-2, 1, 1, 5, 59, 64] {
            scene.elements.push(Element::Solid {
                rect: Rect::new(x, 9, 7, 5),
                colour: 0xff12_3456,
            });
            snapshot.draw(&mut renderer, &state, &scene).unwrap();
            assert_eq!(snapshot.image.pixels.as_ptr(), pixels);
            assert_eq!(snapshot.image, renderer.draw_to_image(&state, &scene).unwrap());
            scene.elements.pop();
        }
        scene.background = 0xff65_4321;
        snapshot.draw(&mut renderer, &state, &scene).unwrap();
        assert_eq!(snapshot.image.pixels.as_ptr(), pixels);
        assert_eq!(snapshot.image, renderer.draw_to_image(&state, &scene).unwrap());
        let scene = scene.fitted((32, 25));
        snapshot.draw(&mut renderer, &state, &scene).unwrap();
        assert_eq!(snapshot.image, renderer.draw_to_image(&state, &scene).unwrap());
        state.lock("test");
        let locked = state.mirror_scene(output).unwrap().fitted((32, 25));
        snapshot.draw(&mut renderer, &state, &locked).unwrap();
        assert_eq!(snapshot.image, renderer.draw_to_image(&state, &locked).unwrap());
    }

    #[test]
    fn a_scaled_surface_update_includes_the_pixels_that_filter_its_edges() {
        use std::os::unix::net::UnixStream;

        use crate::{
            identity::Identity,
            image::format,
            model::{
                scene::{Element, OutputView},
                surface::Content,
            },
        };
        use fulcrum_wire::{
            NewId, ObjectId,
            protocol::wayland::{wl_compositor, wl_surface},
        };

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let (server, _peer) = UnixStream::pair().unwrap();
        state.add_client(server, Identity::App, None);
        state
            .compositor_request(1, 6, wl_compositor::Request::CreateSurface { id: NewId(2) })
            .unwrap();
        let id = state.checked_surface(1, ObjectId(2));
        let mut image = Image::new(16, 16);
        image.pixels.fill(0xff00_0000);
        let current = &mut state.surface_mut(id).current;
        current.content = Some(Content::Copied(image, format::XRGB8888));
        current.content_serial = 1;
        let source = (32, 32);
        let scene = Scene {
            output: Some(OutputView::Mirror(1)),
            size: source,
            background: 0xff00_0000,
            elements: vec![Element::Surface {
                surface: id,
                rect: Rect::new(0, 0, 32, 32),
                clip: None,
            }],
        }
        .fitted((20, 20));
        let mut snapshot = Snapshot {
            image: Image::new(0, 0),
            damage: Default::default(),
            source,
        };
        snapshot.draw(&mut renderer, &state, &scene).unwrap();
        let current = &mut state.surface_mut(id).current;
        let Some(Content::Copied(image, _)) = &mut current.content else {
            panic!()
        };
        for y in 0..16 {
            image.pixels[y * 16 + 4] = 0xffff_ffff;
        }
        current.content_serial += 1;
        state
            .surface_request(
                1,
                2,
                6,
                id,
                wl_surface::Request::DamageBuffer {
                    x: 4,
                    y: 0,
                    width: 1,
                    height: 16,
                },
            )
            .unwrap();
        state.surface_request(1, 2, 6, id, wl_surface::Request::Commit).unwrap();
        snapshot.draw(&mut renderer, &state, &scene).unwrap();
        let full = renderer.draw_to_image(&state, &scene).unwrap();
        assert_ne!(full.pixels[4], 0xff00_0000);
        assert_eq!(snapshot.image, full);
    }

    #[test]
    fn a_mode_fallback_replaces_the_first_copy_even_on_an_idle_desktop() {
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (800, 600), 60_000);
        let (small, small_frames, small_status) = mirror();
        let (large, large_frames, large_status) = mirror();
        let mut cards = vec![small, large];
        let ready = |serial, mode| Status {
            spare: None,
            serial,
            modes: vec![mode],
            ready: true,
            locked: false,
        };
        small_status.send(ready(0, (320, 240)));
        large_status.send(ready(0, (640, 480)));
        present(&mut cards, &state, Some(output), None);
        let (_, Request::Frame(first, _)) = small_frames.try_recv().unwrap() else {
            panic!();
        };
        let (serial, Request::Frame(second, _)) = large_frames.try_recv().unwrap() else {
            panic!();
        };
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.image.width, 640);
        large_status.send(ready(serial, (400, 300)));
        present(&mut cards, &state, Some(output), None);
        let (_, Request::Frame(replacement, _)) = large_frames.try_recv().unwrap() else {
            panic!();
        };
        assert_eq!(replacement.image.width, 400);
        assert!(small_frames.try_recv().is_err());
    }

    #[test]
    fn a_readback_waits_for_one_source_draw_even_when_the_pointer_keeps_moving() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (320, 200), 60_000);
        state.pointer_moved(100.0, 50.0);
        state.run_due_draws();
        let (card, inbox, report) = mirror();
        let mut cards = vec![card];
        report.send(Status {
            spare: None,
            serial: 0,
            modes: vec![(320, 200)],
            ready: true,
            locked: false,
        });
        state.pointer_moved(150.0, 50.0);
        present(&mut cards, &state, Some(output), Some(&mut renderer));
        assert!(inbox.try_recv().is_err());
        state.pointer_moved(100.0, 50.0);
        state.run_due_draws();
        cards[0].resume_after_draw();
        assert_eq!(rustix::io::read(&cards[0].wake, &mut [0; 8]).unwrap(), 8);
        state.pointer_moved(200.0, 50.0);
        present(&mut cards, &state, Some(output), Some(&mut renderer));
        let (_, Request::Frame(snapshot, _)) = inbox.try_recv().unwrap() else {
            panic!();
        };
        let latest = state.mirror_scene(output).unwrap();
        assert_eq!(snapshot.image, renderer.draw_to_image(&state, &latest).unwrap());
    }

    #[test]
    fn a_pointer_returning_before_the_source_draw_corrects_the_mirror_without_a_flip() {
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (320, 200), 60_000);
        state.pointer_moved(100.0, 50.0);
        state.run_due_draws();
        let original = state.render_output_with_cursor(output).unwrap();
        let (card, inbox, report) = mirror();
        let mut cards = vec![card];
        cards[0].changed();
        let ready = |serial| {
            report.send(Status {
                spare: None,
                serial,
                modes: vec![(320, 200)],
                ready: true,
                locked: false,
            });
        };
        ready(0);
        state.pointer_moved(150.0, 50.0);
        present(&mut cards, &state, Some(output), None);
        let (serial, Request::Frame(transient, _)) = inbox.try_recv().unwrap() else {
            panic!();
        };
        assert_ne!(transient.image, original);
        state.pointer_moved(100.0, 50.0);
        state.run_due_draws();
        ready(serial);
        present(&mut cards, &state, Some(output), None);
        let (serial, Request::Frame(corrected, _)) = inbox.try_recv().unwrap() else {
            panic!();
        };
        assert_eq!(corrected.image, original);
        ready(serial);
        present(&mut cards, &state, Some(output), None);
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn a_stopped_worker_no_longer_holds_the_lock_reply() {
        let state = State::new().unwrap();
        let (mut card, inbox, report) = mirror();
        card.demand.submit(true);
        assert!(!card.locked());
        let mut cards = vec![card];
        let result = report_until_stopped(report, |status| {
            status.send(Status {
                spare: None,
                serial: 1,
                modes: Vec::new(),
                ready: false,
                locked: false,
            });
            drop(inbox);
            present(&mut cards, &state, None, None);
            assert_eq!(cards.len(), 1);
            assert!(!cards[0].locked());
            Err(io::Error::other("mirror unavailable"))
        });
        assert!(result.is_err());
        assert_eq!(rustix::io::read(&cards[0].wake, &mut [0; 8]).unwrap(), 8);
        present(&mut cards, &state, None, None);
        assert!(cards.is_empty());
    }

    #[test]
    fn a_card_that_lost_its_last_display_releases_the_returned_copy() {
        let mut demand = Demand::default();
        let serial = demand.submit(true);
        demand.update(Status {
            spare: Some(Snapshot {
                image: Image::new(320, 200),
                damage: Default::default(),
                source: (320, 200),
            }),
            serial,
            modes: Vec::new(),
            ready: false,
            locked: true,
        });
        assert!(demand.spare.is_none());
    }

    #[test]
    fn a_busy_mirror_takes_only_the_latest_change_and_preserves_the_last_one() {
        let mut demand = Demand::default();
        let first = demand.submit(false);
        for _ in 0..120 {
            demand.dirty = true;
            assert!(!demand.due());
        }
        demand.update(Status {
            spare: None,
            serial: first,
            modes: vec![(320, 200)],
            ready: true,
            locked: false,
        });
        assert!(demand.due());
        let next = demand.submit(false);
        demand.update(Status {
            spare: None,
            serial: first,
            modes: vec![(320, 200)],
            ready: true,
            locked: true,
        });
        assert!(!demand.ready && !demand.locked);
        demand.update(Status {
            spare: None,
            serial: next,
            modes: vec![(320, 200)],
            ready: true,
            locked: true,
        });
        assert!(demand.locked);
        assert!(!demand.due());
        demand.submit(true);
        assert!(!demand.locked);
        demand.update(Status {
            spare: None,
            serial: next,
            modes: vec![(320, 200)],
            ready: true,
            locked: true,
        });
        assert!(!demand.locked);
    }
}
