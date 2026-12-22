// SPDX-License-Identifier: MIT

#[path = "../tests/fulcrum/mod.rs"]
mod fulcrum;
#[path = "../tests/tools/mod.rs"]
pub(crate) mod tools;

use crate::encode::{Attempt, BUFFERS, By, Memory, Offer, Route};
use crate::footage::Disk;
use crate::gpu::Plane;
use crate::graphics::Fitting;
use crate::recording::{Options, Outcome, Progress, Stop, record};
use crowbar_protocol::recorder::{Ending, Refusal, Target};
use fulcrum::{DISPLAY, Do, Fulcrum, Refuses, Scene, Seen, WINDOW};
use std::fs::File;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const PLENTY: u64 = u64::MAX;
const SOME: u64 = Disk::PERSONS.start - 1;
static FREE: AtomicU64 = AtomicU64::new(PLENTY);

fn display() -> Target {
    Target::Display { output: DISPLAY.into() }
}

fn window() -> Target {
    Target::Window { id: WINDOW.into() }
}

const SCENE: Scene = Scene {
    size: (64, 64),
    changes: Some(Duration::from_millis(20)),
    locked: false,
    turned_away: 2,
    gpu: None,
    refuses: Refuses::Nothing,
};

fn fitting(from: Attempt, output: File) -> Box<dyn Route> {
    Box::new(Fitting::new(from, output))
}

fn recorded(target: &Target, disk: Disk, once_started: impl Fn(&Fulcrum) + Sync) -> (Outcome, usize) {
    let (outcome, files, seen) = recorded_by(fitting, SCENE, target, disk, once_started);
    if matches!(outcome, Outcome::Saved(_)) {
        assert!(seen.pictures > 0 && seen.pointer && seen.region.is_none() && !seen.in_gpu);
        assert_eq!(seen.window, matches!(target, Target::Window { .. }));
        assert_eq!(seen.listed, seen.window);
    }
    (outcome, files)
}

fn recorded_by(
    routes: fn(Attempt, File) -> Box<dyn Route>,
    scene: Scene,
    target: &Target,
    disk: Disk,
    once_started: impl Fn(&Fulcrum) + Sync,
) -> (Outcome, usize, Seen) {
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), scene);
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        disk,
        routes,
    };
    let outcome = std::thread::scope(|scope| {
        record(&options, target, true, &Stop::default(), &|progress| {
            if matches!(progress, Progress::Started(_)) {
                scope.spawn(|| once_started(&fulcrum));
            }
        })
    });
    let files = std::fs::read_dir(folder.path().join("Videos/Recordings"))
        .unwrap()
        .count();
    (outcome, files, fulcrum.seen())
}

/// Memory that Fulcrum is told is a GPU's, whose first frame fails.
struct Broken(Attempt);

impl Route for Broken {
    fn allocate(&mut self, _: &Offer) -> io::Result<Vec<Memory>> {
        (0..BUFFERS)
            .map(|_| {
                Ok(Memory::Dmabuf {
                    planes: vec![Plane {
                        descriptor: File::open("/dev/null")?.into(),
                        offset: 0,
                        stride: 256,
                    }],
                    format: OFFERED.1,
                    modifier: OFFERED.2,
                })
            })
            .collect()
    }

    fn attempt(&self) -> Option<Attempt> {
        Some(self.0)
    }

    fn show(&mut self, _: usize) -> io::Result<()> {
        Ok(())
    }

    fn emit(&mut self) -> io::Result<()> {
        Err(io::Error::other("the first frame failed"))
    }

    fn finish(self: Box<Self>, _: By<'_>) -> io::Result<()> {
        Ok(())
    }
}

const OFFERED: (u64, u32, u64) = (0, 1, 2);

fn broken(from: Attempt, _: File) -> Box<dyn Route> {
    Box::new(Broken(from))
}

fn broken_gpu(from: Attempt, output: File) -> Box<dyn Route> {
    match from {
        Attempt::Memory => fitting(from, output),
        from => broken(from, output),
    }
}

#[test]
fn a_route_that_fails_before_the_recording_starts_gives_way_to_the_next() {
    for refuses in [Refuses::Nothing, Refuses::Import, Refuses::Drawing] {
        let scene = Scene {
            gpu: Some(OFFERED),
            refuses,
            ..SCENE
        };
        let began = Instant::now();
        let (outcome, files, seen) = recorded_by(broken, scene, &display(), Disk::PERSONS, |_| panic!("it started"));
        assert!(
            matches!(outcome, Outcome::Refused(Refusal::Unavailable, _)),
            "{outcome:?}"
        );
        assert_eq!((files, seen.sessions), (0, 3), "{refuses:?}");
        assert!(began.elapsed() < Duration::from_secs(15), "{:?}", began.elapsed());
        if tools::installed(&["ffmpeg"]) {
            let (outcome, files, seen) = recorded_by(broken_gpu, scene, &display(), Disk::PERSONS, |fulcrum| {
                fulcrum.tell(Do::Lock);
            });
            assert!(
                matches!(&outcome, Outcome::Saved(saved) if saved.ending == Ending::Locked),
                "{refuses:?}: {outcome:?}"
            );
            assert_eq!((files, seen.sessions), (1, 3), "{refuses:?}");
        }
    }
}

#[test]
fn a_notice_waits_while_the_desktop_is_locked_or_away() {
    let folder = tempfile::tempdir().unwrap();
    for locked in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let scene = Scene {
            changes: None,
            locked,
            turned_away: 0,
            ..SCENE
        };
        let fulcrum = Fulcrum::start(folder.path(), scene);
        assert_eq!(crate::capture::Fulcrum::new(fulcrum.socket.clone()).unlocked(), !locked);
    }
    assert!(!crate::capture::Fulcrum::new(folder.path().join("missing")).unlocked());
}

#[test]
fn a_nearly_full_disk_starts_no_recording() {
    let disk = Disk {
        measure: |_| Ok(SOME),
        ..Disk::PERSONS
    };
    let (outcome, files) = recorded(&display(), disk, |_| panic!("it started"));
    assert!(matches!(outcome, Outcome::Refused(Refusal::LowDisk, _)), "{outcome:?}");
    assert_eq!(files, 0);
}

#[test]
fn a_recording_ends_with_its_reason_and_keeps_its_file() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let disk = Disk {
        measure: |_| Ok(FREE.load(Ordering::Relaxed)),
        ..Disk::PERSONS
    };
    std::thread::scope(|scope| {
        for (target, order, ending) in [
            (display(), Do::Lock, Ending::Locked),
            (window(), Do::CloseWindow, Ending::WindowClosed),
            (display(), Do::RemoveDisplay, Ending::DisplayRemoved),
            (window(), Do::HangUp, Ending::Failed),
        ] {
            scope.spawn(move || {
                let (outcome, files) = recorded(&target, Disk::PERSONS, |fulcrum| fulcrum.tell(order));
                assert!(
                    matches!(&outcome, Outcome::Saved(saved) if saved.ending == ending),
                    "{outcome:?}"
                );
                assert_eq!(files, 1);
            });
        }
    });
    let (outcome, files) = recorded(&display(), disk, |fulcrum| {
        fulcrum.tell(Do::Resize(32, 90));
        FREE.store(Disk::PERSONS.stop - 1, Ordering::Relaxed);
    });
    assert!(
        matches!(&outcome, Outcome::Saved(saved) if saved.ending == Ending::LowDisk),
        "{outcome:?}"
    );
    assert_eq!(files, 1);
}

#[test]
fn a_recording_is_made_in_the_memory_of_the_gpu_that_fulcrum_offers() {
    let Some((gpu, device)) = crate::gpu::tests::gpu_and_device() else {
        return;
    };
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let size = crate::picture::Size {
        width: 320,
        height: 240,
    };
    let buffer = gpu.allocate(size, &gpu.formats()).unwrap();
    let offered = (device, buffer.fourcc(), buffer.modifier());
    for refuses in [Refuses::Nothing, Refuses::Import] {
        let scene = Scene {
            size: (320, 240),
            gpu: Some(offered),
            refuses,
            ..SCENE
        };
        let (outcome, files, seen) = recorded_by(fitting, scene, &window(), Disk::PERSONS, |fulcrum| {
            for order in [Do::Resize(200, 260), Do::CloseWindow] {
                std::thread::sleep(Duration::from_millis(300));
                fulcrum.tell(order);
            }
        });
        assert!(
            matches!(&outcome, Outcome::Saved(saved) if saved.ending == Ending::WindowClosed),
            "{outcome:?}"
        );
        assert_eq!(files, 1);
        assert!(seen.in_gpu && seen.pictures > 10, "{seen:?}");
        assert_eq!(seen.sessions == 1, refuses == Refuses::Nothing, "{seen:?}");
    }
}
