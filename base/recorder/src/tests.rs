// SPDX-License-Identifier: MIT

#[path = "../tests/fulcrum/mod.rs"]
mod fulcrum;

use crate::footage::Disk;
use crate::recording::{Options, Outcome, Progress, Stop, record};
use crowbar_protocol::recorder::{Ending, Refusal, Target};
use fulcrum::{DISPLAY, Do, Fulcrum, Scene, WINDOW};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const PLENTY: u64 = u64::MAX;
const SOME: u64 = Disk::PERSONS.start - 1;
static FREE: AtomicU64 = AtomicU64::new(PLENTY);

fn display() -> Target {
    Target::Display { output: DISPLAY.into() }
}

fn window() -> Target {
    Target::Window { id: WINDOW.into() }
}

fn recorded(target: &Target, disk: Disk, once_started: impl Fn(&Fulcrum) + Sync) -> (Outcome, usize) {
    recorded_from(None, (64, 64), target, disk, once_started)
}

fn recorded_from(
    gpu: Option<(u64, u32, u64)>,
    size: (u32, u32),
    target: &Target,
    disk: Disk,
    once_started: impl Fn(&Fulcrum) + Sync,
) -> (Outcome, usize) {
    let folder = tempfile::tempdir().unwrap();
    let scene = Scene {
        size,
        changes: Some(Duration::from_millis(20)),
        locked: false,
        turned_away: 2,
        gpu,
    };
    let fulcrum = Fulcrum::start(folder.path(), scene);
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        disk,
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
    if matches!(outcome, Outcome::Saved(_)) {
        let seen = fulcrum.seen();
        assert!(seen.pictures > 0 && seen.pointer && seen.region.is_none());
        assert_eq!(seen.in_gpu, gpu.is_some());
        assert!(gpu.is_none() || seen.pictures > 10, "{seen:?}");
        assert_eq!(seen.window, matches!(target, Target::Window { .. }));
    }
    (outcome, files)
}

#[test]
fn a_notice_waits_while_the_desktop_is_locked_or_away() {
    let folder = tempfile::tempdir().unwrap();
    for locked in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let scene = Scene {
            size: (64, 64),
            changes: None,
            locked,
            turned_away: 0,
            gpu: None,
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
    if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("skipped: ffmpeg is not installed");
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
    let size = crate::picture::Size {
        width: 320,
        height: 240,
    };
    let buffer = gpu.allocate(size, &gpu.formats()).unwrap();
    let offered = (device, buffer.fourcc(), buffer.modifier());
    let (outcome, files) = recorded_from(Some(offered), (320, 240), &window(), Disk::PERSONS, |fulcrum| {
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
}
