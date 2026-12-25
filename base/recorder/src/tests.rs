// SPDX-License-Identifier: MIT

#[path = "../tests/fulcrum/mod.rs"]
pub(crate) mod fulcrum;
#[path = "../tests/tools/mod.rs"]
pub(crate) mod tools;

use crate::bubble::Worn;
use crate::camera::Places;
use crate::capture::Errand;
use crate::encode::{Attempt, BUFFERS, Memory, Offer, Plan, Route};
use crate::ffmpeg::Encoder;
use crate::footage::Disk;
use crate::gpu::Plane;
use crate::graphics::Fitting;
use crate::pace::By;
use crate::recording::{Controls, Options, Outcome, Progress, record, wait_out_a_pause};
use crate::sound::Feed;
use crowbar_protocol::recorder::{Ending, Refusal, START_LIMIT, Target};
use fulcrum::{DISPLAY, Do, Fulcrum, Refuses, Scene, Seen, WINDOW};
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

pub(crate) const SCENE: Scene = Scene {
    size: (64, 64),
    changes: Some(Duration::from_millis(20)),
    locked: false,
    turned_away: 2,
    gpu: None,
    refuses: Refuses::Nothing,
};

pub(crate) fn fitting(plan: Plan, output: File, feed: Arc<Feed>) -> Box<dyn Route> {
    Box::new(Fitting::new(plan, output, feed))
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
    routes: fn(Plan, File, Arc<Feed>) -> Box<dyn Route>,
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
        thread_files: None,
        disk,
        devices: folder.path().join("dev"),
        cameras: Places::nowhere(),
        routes,
        start_limit: START_LIMIT,
    };
    let outcome = std::thread::scope(|scope| {
        record(
            &options,
            &Errand::Persons(target.clone()),
            true,
            (&Arc::default(), &|| None),
            &Controls::default(),
            &|progress| {
                if matches!(progress, Progress::Started(_)) {
                    scope.spawn(|| once_started(&fulcrum));
                }
            },
        )
    });
    let files = std::fs::read_dir(folder.path().join("Videos/Recordings"))
        .unwrap()
        .count();
    (outcome, files, fulcrum.seen())
}

/// Memory that Fulcrum is told is a GPU's, whose first frame fails.
struct Broken(Plan);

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

    fn next(&self) -> Option<Plan> {
        self.0.clone().next()
    }

    fn wear(&mut self, _: Option<Worn>) {}

    fn show(&mut self, _: usize) -> io::Result<()> {
        Ok(())
    }

    fn emit(&mut self, _: By<'_>) -> io::Result<()> {
        Err(io::Error::other("the first frame failed"))
    }

    fn finish(self: Box<Self>, _: By<'_>) -> io::Result<()> {
        Ok(())
    }
}

const OFFERED: (u64, u32, u64) = (0, 1, 2);

fn broken(plan: Plan, _: File, _: Arc<Feed>) -> Box<dyn Route> {
    Box::new(Broken(plan))
}

fn broken_gpu(plan: Plan, output: File, feed: Arc<Feed>) -> Box<dyn Route> {
    match plan.attempt {
        Attempt::Memory => fitting(plan, output, feed),
        _ => broken(plan, output, feed),
    }
}

/// A route through ordinary memory that goes wrong at some frame.
struct Wrong {
    inner: Box<dyn Route>,
    plan: Plan,
    output: File,
    frames: u64,
    how: How,
    _going: Going,
}

#[derive(Clone, Copy)]
enum How {
    /// The head of the video is written, and then the encoder is gone.
    AfterTheHead,
    /// As that, and the encoder goes only once this is set.
    SlowToGo(&'static AtomicBool),
    /// Something that plays is written, and then the file cannot be read.
    Unreadable,
    /// It panics when it is to make buffers.
    PanicAtOnce,
    /// It panics two seconds in.
    PanicLater,
    /// It waits as long as it may for its first frame.
    Hang,
}

impl Route for Wrong {
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>> {
        assert!(!matches!(self.how, How::PanicAtOnce), "a panic the test asked for");
        self.inner.allocate(offer)
    }

    fn next(&self) -> Option<Plan> {
        let after = self.plan.hardware.get(1..).map(<[Encoder]>::to_vec);
        self.plan.clone().past(after)
    }

    fn wear(&mut self, bubble: Option<Worn>) {
        self.inner.wear(bubble);
    }

    fn show(&mut self, buffer: usize) -> io::Result<()> {
        self.inner.show(buffer)
    }

    fn emit(&mut self, by: By<'_>) -> io::Result<()> {
        self.frames += 1;
        assert!(
            !matches!(self.how, How::PanicLater) || self.frames < 120,
            "a panic the test asked for"
        );
        match self.how {
            How::AfterTheHead | How::SlowToGo(_) if self.frames == 1 => {
                self.output.write_all(b"\0\0\0\x08ftyp\0\0\0\x08moov")
            }
            How::Unreadable if self.frames == 1 => {
                self.output.write_all(b"\0\0\0\x08moov\0\0\0\x08moof\0\0\0\x08mdat")?;
                self.output.set_permissions(PermissionsExt::from_mode(0o000))
            }
            How::AfterTheHead | How::SlowToGo(_) | How::Unreadable => Err(io::Error::other("the encoder is gone")),
            How::Hang => {
                while Instant::now() < by() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(io::ErrorKind::TimedOut.into())
            }
            How::PanicAtOnce | How::PanicLater => self.inner.emit(by),
        }
    }

    fn finish(self: Box<Self>, by: By<'_>) -> io::Result<()> {
        self.inner.finish(by)
    }
}

/// Goes once it is let go, if there is something to wait for.
struct Going {
    let_go: Option<&'static AtomicBool>,
}

impl Drop for Going {
    fn drop(&mut self) {
        if let Some(let_go) = self.let_go {
            comes(|| let_go.load(Ordering::Acquire));
        }
    }
}

/// Waits until something is so, and gives whether it was in time.
pub(crate) fn comes(there: impl Fn() -> bool) -> bool {
    let by = Instant::now() + Duration::from_secs(20);
    while !there() {
        if Instant::now() >= by {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

fn wrong(plan: Plan, output: File, feed: Arc<Feed>, how: How) -> Box<dyn Route> {
    let memory = Plan {
        attempt: Attempt::Memory,
        hardware: Vec::new(),
    };
    Box::new(Wrong {
        inner: fitting(memory, output.try_clone().unwrap(), feed),
        plan,
        output,
        frames: 0,
        how,
        _going: Going {
            let_go: match how {
                How::SlowToGo(let_go) => Some(let_go),
                _ => None,
            },
        },
    })
}

fn all_but_the_last(plan: Plan, output: File, feed: Arc<Feed>, how: How) -> Box<dyn Route> {
    if plan.attempt == Attempt::Memory && plan.hardware.is_empty() {
        fitting(plan, output, feed)
    } else {
        wrong(plan, output, feed, how)
    }
}

fn a_while_later(fulcrum: &Fulcrum) {
    std::thread::sleep(Duration::from_millis(1500));
    fulcrum.tell(Do::Lock);
}

#[test]
fn an_encoder_gone_after_the_head_of_the_file_gives_way_and_the_recording_goes_on() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    for (routes, sessions, starts) in [
        (
            (|plan, output, feed| all_but_the_last(plan, output, feed, How::AfterTheHead))
                as fn(Plan, File, Arc<Feed>) -> Box<dyn Route>,
            3,
            3,
        ),
        (
            |plan, output, feed| all_but_the_last(plan, output, feed, How::PanicAtOnce),
            3,
            1,
        ),
    ] {
        let started = AtomicU64::new(0);
        let (outcome, files, seen) = recorded_by(routes, SCENE, &display(), Disk::PERSONS, |fulcrum| {
            started.fetch_add(1, Ordering::Relaxed);
            a_while_later(fulcrum);
        });
        assert!(
            matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::Locked),
            "{outcome:?}"
        );
        assert_eq!((files, seen.sessions), (1, sessions));
        assert_eq!(started.into_inner(), starts);
    }
}

#[test]
fn what_ends_a_recording_while_a_failed_encoder_goes_is_not_missed() {
    static LET_GO: AtomicBool = AtomicBool::new(false);
    for order in [Do::Lock, Do::RemoveDisplay] {
        LET_GO.store(false, Ordering::Release);
        let routes = |plan, output, feed| all_but_the_last(plan, output, feed, How::SlowToGo(&LET_GO));
        let (outcome, files, seen) = recorded_by(routes, SCENE, &display(), Disk::PERSONS, |fulcrum| {
            let failed = comes(|| fulcrum.seen().session_ended);
            fulcrum.tell(order);
            LET_GO.store(true, Ordering::Release);
            assert!(failed, "the encoder never failed");
        });
        assert!(matches!(outcome, Outcome::Lost(..)), "{order:?}: {outcome:?}");
        assert_eq!((files, seen.sessions), (0, 1), "{order:?}");
    }
}

#[test]
fn windows_that_come_and_go_leave_nothing_in_fulcrum() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let (_, files, seen) = recorded_by(fitting, SCENE, &window(), Disk::PERSONS, |fulcrum| {
        fulcrum.tell(Do::PassingWindow);
        fulcrum.tell(Do::PassingWindow);
        comes(|| fulcrum.seen().windows_destroyed >= 2);
        fulcrum.tell(Do::CloseWindow);
    });
    assert_eq!(files, 1);
    assert!(seen.windows_destroyed >= 2, "{seen:?}");
}

#[test]
fn a_file_that_cannot_be_read_is_kept_and_no_other_encoder_gets_it() {
    let routes = |plan, output, feed| wrong(plan, output, feed, How::Unreadable);
    let (outcome, files, seen) = recorded_by(routes, SCENE, &display(), Disk::PERSONS, |_| {});
    assert!(
        matches!(&outcome, Outcome::Lost(_, message) if message.contains("It is kept")),
        "{outcome:?}"
    );
    assert_eq!((files, seen.sessions), (1, 1));
}

#[test]
fn a_panic_after_the_start_keeps_what_plays() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let routes = |plan, output, feed| wrong(plan, output, feed, How::PanicLater);
    let (outcome, files, seen) = recorded_by(routes, SCENE, &display(), Disk::PERSONS, |_| {});
    assert!(
        matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::Failed),
        "{outcome:?}"
    );
    assert_eq!((files, seen.sessions), (1, 1));
}

#[test]
fn a_start_is_answered_within_its_limit_though_nothing_encodes_or_fulcrum_is_away() {
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), SCENE);
    let limit = Duration::from_secs(2);
    let devices = folder.path().join("dev");
    std::fs::create_dir_all(devices.join("dri")).unwrap();
    File::create(devices.join("nvidiactl")).unwrap();
    File::create(devices.join("dri/renderD128")).unwrap();
    for socket in [fulcrum.socket.clone(), folder.path().join("missing")] {
        let options = Options {
            fulcrum: Arc::new(crate::capture::Fulcrum::new(socket)),
            home: folder.path().to_owned(),
            thread_files: None,
            disk: Disk::PERSONS,
            devices: devices.clone(),
            cameras: Places::nowhere(),
            routes: |plan, output, feed| wrong(plan, output, feed, How::Hang),
            start_limit: limit,
        };
        let asked = Instant::now();
        let outcome = record(
            &options,
            &Errand::Persons(display()),
            true,
            (&Arc::default(), &|| None),
            &Controls::default(),
            &|progress| {
                assert!(matches!(progress, Progress::Done(_)), "it started");
            },
        );
        assert!(
            matches!(outcome, Outcome::Refused(Refusal::Unavailable, _)),
            "{outcome:?}"
        );
        assert!(asked.elapsed() < limit * 2, "{:?}", asked.elapsed());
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
                matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::Locked),
                "{refuses:?}: {outcome:?}"
            );
            assert_eq!((files, seen.sessions), (1, 3), "{refuses:?}");
        }
    }
}

#[test]
fn a_threads_recording_goes_on_with_its_grant_from_one_route_to_the_next_until_that_ends() {
    use std::os::unix::fs::DirBuilderExt;
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let scene = Scene {
        gpu: Some(OFFERED),
        ..SCENE
    };
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), scene);
    let recordings = folder.path().join("threads/t-1/recordings");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&recordings)
        .unwrap();
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        thread_files: Some(folder.path().join("threads")),
        disk: Disk::PERSONS,
        devices: folder.path().join("dev"),
        cameras: Places::nowhere(),
        routes: broken_gpu,
        start_limit: START_LIMIT,
    };
    fulcrum.allows(
        "ticket",
        fulcrum::Allowed {
            thread: "t-1".into(),
            window: true,
            desktop_sound: false,
            seconds: 60,
            microphone: None,
        },
    );
    let grant = options
        .fulcrum
        .redeem("ticket", Instant::now() + Duration::from_secs(5))
        .unwrap();
    assert_eq!(grant.target, window());
    let outcome = std::thread::scope(|scope| {
        record(
            &options,
            &Errand::Threads(grant, "20261222-120000".into()),
            true,
            (&Arc::default(), &|| None),
            &Controls::default(),
            &|progress| {
                if matches!(progress, Progress::Started(_)) {
                    scope.spawn(|| fulcrum.tell(Do::EndGrant(0)));
                }
            },
        )
    });
    assert!(
        matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::ShareEnded),
        "{outcome:?}"
    );
    assert_eq!(fulcrum.seen().sessions, 3);
    assert_eq!(std::fs::read_dir(&recordings).unwrap().count(), 1);
    assert!(!folder.path().join("Videos").exists());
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
fn every_connection_hears_whether_the_desktop_is_locked() {
    let folder = tempfile::tempdir().unwrap();
    let scene = Scene {
        changes: None,
        turned_away: 0,
        ..SCENE
    };
    let fulcrum = Fulcrum::start(folder.path(), scene);
    let desktop = crate::capture::Fulcrum::new(fulcrum.socket.clone());
    assert!(desktop.unlocked());
    fulcrum.tell(Do::Lock);
    assert!(comes(|| !desktop.unlocked()));
    for _ in 0..20 {
        assert!(!desktop.unlocked());
    }
    fulcrum.tell(Do::Unlock);
    assert!(comes(|| desktop.unlocked()));
    for _ in 0..20 {
        assert!(desktop.unlocked());
    }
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
                    matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == ending),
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
        matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::LowDisk),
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
            matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::WindowClosed),
            "{outcome:?}"
        );
        assert_eq!(files, 1);
        assert!(seen.in_gpu && seen.pictures > 10, "{seen:?}");
        assert_eq!(seen.sessions == 1, refuses == Refuses::Nothing, "{seen:?}");
    }
}

#[test]
fn an_encoder_that_fails_in_a_pause_is_followed_by_another_only_once_the_recording_goes_on() {
    for (resumes, order, ending) in [
        (true, None, None),
        (false, None, Some(Ending::Stopped)),
        (false, Some(Do::Lock), Some(Ending::Locked)),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let fulcrum = Fulcrum::start(
            folder.path(),
            Scene {
                turned_away: 0,
                ..SCENE
            },
        );
        let socket = crate::capture::Fulcrum::new(fulcrum.socket.clone());
        let controls = Controls::default();
        assert_eq!(
            wait_out_a_pause(&socket, &controls, |_| panic!("it is not paused")),
            None
        );
        controls.wish(|wishes| wishes.paused = true);
        let looked = AtomicU64::new(0);
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| {
                wait_out_a_pause(&socket, &controls, |wishes| {
                    assert!(wishes.paused);
                    looked.fetch_add(1, Ordering::Relaxed);
                })
            });
            let looked_on = comes(|| looked.load(Ordering::Relaxed) > 1);
            assert!(!waits.is_finished());
            match order {
                Some(order) => fulcrum.tell(order),
                None if resumes => _ = controls.wish(|wishes| wishes.paused = false),
                None => controls.ask(Ending::Stopped),
            }
            assert_eq!((looked_on, waits.join().unwrap()), (true, ending));
        });
        assert_eq!(fulcrum.seen().sessions, 0);
    }
}

#[test]
fn a_discard_that_comes_after_something_else_ended_the_recording_leaves_it_saved() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), SCENE);
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        thread_files: None,
        disk: Disk::PERSONS,
        devices: folder.path().join("dev"),
        cameras: Places::nowhere(),
        routes: fitting,
        start_limit: START_LIMIT,
    };
    let controls = Controls::default();
    let late = AtomicU64::new(0);
    let outcome = std::thread::scope(|scope| {
        record(
            &options,
            &Errand::Persons(display()),
            true,
            (&Arc::default(), &|| None),
            &controls,
            &|progress| match progress {
                Progress::Started(_) => {
                    scope.spawn(|| a_while_later(&fulcrum));
                }
                Progress::Saving => {
                    controls.discard(Ending::Stopped);
                    late.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            },
        )
    });
    assert!(
        matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::Locked),
        "{outcome:?}"
    );
    assert_eq!(late.into_inner(), 1);
}

#[test]
fn a_pause_that_meets_a_failing_encoder_is_told_and_nothing_is_captured_until_it_ends() {
    static LET_GO: AtomicBool = AtomicBool::new(false);
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), SCENE);
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        thread_files: None,
        disk: Disk::PERSONS,
        devices: folder.path().join("dev"),
        cameras: Places::nowhere(),
        routes: |plan, output, feed| all_but_the_last(plan, output, feed, How::SlowToGo(&LET_GO)),
        start_limit: START_LIMIT,
    };
    let controls = Controls::default();
    let (starts, pauses) = (AtomicU64::new(0), AtomicU64::new(0));
    let outcome = std::thread::scope(|scope| {
        record(
            &options,
            &Errand::Persons(display()),
            true,
            (&Arc::default(), &|| None),
            &controls,
            &|progress| match progress {
                Progress::Started(_) if starts.fetch_add(1, Ordering::Relaxed) == 0 => {
                    scope.spawn(|| {
                        assert!(comes(|| fulcrum.seen().session_ended), "the encoder never failed");
                        controls.wish(|wishes| wishes.paused = true);
                        LET_GO.store(true, Ordering::Release);
                        let told = comes(|| pauses.load(Ordering::Relaxed) > 0);
                        std::thread::sleep(Duration::from_millis(500));
                        let counts = [&pauses, &starts].map(|count| count.load(Ordering::Relaxed));
                        let sessions = fulcrum.seen().sessions;
                        controls.wish(|wishes| wishes.paused = false);
                        assert_eq!((told, counts, sessions), (true, [1, 1], 1));
                    });
                }
                Progress::Started(_) if fulcrum.seen().sessions == 3 => {
                    scope.spawn(|| a_while_later(&fulcrum));
                }
                Progress::Turned(clock) => {
                    assert!(clock.is_paused());
                    pauses.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            },
        )
    });
    assert!(
        matches!(&outcome, Outcome::Saved(kept) if kept.saved.ending == Ending::Locked),
        "{outcome:?}"
    );
}

#[test]
fn what_is_asked_is_done_once_that_is_told() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), SCENE);
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        thread_files: None,
        disk: Disk::PERSONS,
        devices: folder.path().join("dev"),
        cameras: Places::nowhere(),
        routes: fitting,
        start_limit: START_LIMIT,
    };
    let controls = Controls::default();
    let (done, paused) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|scope| {
        record(
            &options,
            &Errand::Persons(display()),
            true,
            (&Arc::default(), &|| None),
            &controls,
            &|progress| match progress {
                Progress::Started(_) => {
                    scope.spawn(|| {
                        for turn in 1..=12_u64 {
                            let revision = controls.wish(|wishes| wishes.paused = turn % 2 == 1);
                            assert_eq!(revision, turn);
                            let asked = Instant::now();
                            while done.load(Ordering::Acquire) < revision {
                                assert!(asked.elapsed() < Duration::from_secs(5));
                                std::thread::yield_now();
                            }
                            assert_eq!(paused.load(Ordering::Acquire), turn % 2);
                        }
                        controls.ask(Ending::Stopped);
                    });
                }
                Progress::Turned(clock) => paused.store(u64::from(clock.is_paused()), Ordering::Release),
                Progress::Done(revision) => done.store(revision, Ordering::Release),
                _ => {}
            },
        );
    });
}

#[test]
fn a_pause_that_comes_as_another_encoder_begins_is_done_only_once_nothing_more_is_captured() {
    if !tools::installed(&["ffmpeg"]) {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let fulcrum = Fulcrum::start(folder.path(), SCENE);
    let options = Options {
        fulcrum: Arc::new(crate::capture::Fulcrum::new(fulcrum.socket.clone())),
        home: folder.path().to_owned(),
        thread_files: None,
        disk: Disk::PERSONS,
        devices: folder.path().join("dev"),
        cameras: Places::nowhere(),
        routes: |plan, output, feed| {
            if plan.attempt == Attempt::Memory {
                std::thread::sleep(Duration::from_millis(600));
            }
            all_but_the_last(plan, output, feed, How::AfterTheHead)
        },
        start_limit: START_LIMIT,
    };
    let controls = Controls::default();
    let (starts, done) = (AtomicU64::new(0), AtomicU64::new(0));
    let paused = AtomicBool::new(false);
    let until = |there: &dyn Fn() -> bool| {
        let from = Instant::now();
        while !there() {
            assert!(from.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
        }
    };
    std::thread::scope(|scope| {
        record(
            &options,
            &Errand::Persons(display()),
            true,
            (&Arc::default(), &|| None),
            &controls,
            &|progress| match progress {
                Progress::Started(_) if starts.fetch_add(1, Ordering::Relaxed) == 0 => {
                    scope.spawn(|| {
                        until(&|| fulcrum.seen().sessions == 3);
                        let pauses = controls.wish(|wishes| wishes.paused = true);
                        until(&|| done.load(Ordering::Acquire) >= pauses);
                        let told = paused.load(Ordering::Acquire);
                        let pictures = fulcrum.seen().pictures;
                        std::thread::sleep(Duration::from_millis(500));
                        let more = fulcrum.seen().pictures - pictures;
                        controls.ask(Ending::Stopped);
                        assert_eq!((told, more), (true, 0));
                    });
                }
                Progress::Turned(clock) => paused.store(clock.is_paused(), Ordering::Release),
                Progress::Done(revision) => done.store(revision, Ordering::Release),
                _ => {}
            },
        );
    });
}
