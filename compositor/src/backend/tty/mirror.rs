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
    SOURCE_MIRROR, Tty,
    scanout::{Mirrors, Snapshot},
};
use crate::{State, image::Image, log};

enum Request {
    Scan(bool),
    Frame(Arc<Snapshot>, bool),
    Pause(mpsc::Sender<()>),
    Stop,
}

struct Status {
    serial: u64,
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

#[derive(Default)]
struct Demand {
    serial: u64,
    ready: bool,
    dirty: bool,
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
        self.serial
    }

    fn update(&mut self, status: Status) {
        if status.serial == self.serial {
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
            if let Err(error) = run(Mirrors::new(device), commands, inbox, report) {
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
        if recv.recv_timeout(Duration::from_millis(500)).is_err() {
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
    report: Channel<Status>,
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
                        current = Some(image);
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
        report.send(Status {
            serial,
            ready: displays.ready(),
            locked: !displays.connected() || locked_since.is_some_and(|start| displays.shown(start)),
        });
    }
}

impl Tty {
    pub(super) fn scan_displays(&mut self, state: &mut State) {
        self.scan(state);
        for card in &mut self.mirrors {
            card.send(Request::Scan(!self.monitors.is_empty()));
            card.changed();
        }
    }

    pub(super) fn mirror_ready(&mut self, state: &State) {
        for card in &mut self.mirrors {
            drain(&card.wake);
            for status in card.reports.try_iter() {
                card.demand.update(status);
            }
        }
        if !self.session.borrow().active || !self.mirrors.iter().any(|card| card.demand.due()) {
            return;
        }
        let Some(scene) = self
            .monitors
            .first()
            .and_then(|monitor| state.mirror_scene(monitor.output))
        else {
            return;
        };
        let source = scene.size;
        let scene = scene.fitted((1920, 1080));
        let frame = match &mut self.gpu {
            Some(gpu) => gpu.renderer.draw_to_image(state, &scene).unwrap_or_else(|error| {
                log::warning!("could not draw mirror, blanking it: {error}");
                Image::new(scene.size.0, scene.size.1)
            }),
            None => state.draw_scene(&scene),
        };
        let image = Arc::new(Snapshot { image: frame, source });
        for card in self.mirrors.iter_mut().filter(|card| card.demand.due()) {
            card.send(Request::Frame(image.clone(), state.locked()));
        }
    }

    pub(super) fn mirrors_locked(&self) -> bool {
        self.mirrors.iter().all(|card| card.demand.locked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_mirror_takes_only_the_latest_change_and_preserves_the_last_one() {
        let mut demand = Demand::default();
        let first = demand.submit(false);
        for _ in 0..120 {
            demand.dirty = true;
            assert!(!demand.due());
        }
        demand.update(Status {
            serial: first,
            ready: true,
            locked: false,
        });
        assert!(demand.due());
        let next = demand.submit(false);
        demand.update(Status {
            serial: first,
            ready: true,
            locked: true,
        });
        assert!(!demand.ready && !demand.locked);
        demand.update(Status {
            serial: next,
            ready: true,
            locked: true,
        });
        assert!(demand.locked);
        assert!(!demand.due());
        demand.submit(true);
        assert!(!demand.locked);
        demand.update(Status {
            serial: next,
            ready: true,
            locked: true,
        });
        assert!(!demand.locked);
    }
}
