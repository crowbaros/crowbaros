// SPDX-License-Identifier: MIT
//! What is left in the folder when a save goes wrong at each of its steps.

use super::{
    footage::{self, Kind, PLAIN},
    saving::{SMALL, job, names, run},
    *,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const NAME: &str = "recording.mp4";
const TRIMMED: &str = "recording-trimmed.mp4";
const CHILD: &str = "VIEWER_TRIM_CHILD";
const FOLDER: &str = "VIEWER_TRIM_FOLDER";

/// A program in `dir` that stands in for FFmpeg. Another process writes it, since a
/// file that this one has open to write, or a child it is just starting, cannot be run.
pub(super) fn writer(dir: &Path, script: &str) -> Writer {
    let programs = dir.join("programs");
    fs::create_dir_all(&programs).unwrap();
    let program = programs.join("ffmpeg");
    let written = Command::new("sh")
        .args([
            "-c",
            "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
            script,
        ])
        .arg(&program)
        .status();
    assert!(written.unwrap().success());
    Writer {
        programs: format!("{}:/usr/bin:/bin", programs.display()),
        ..Writer::default()
    }
}

struct Place {
    _root: tempfile::TempDir,
    videos: PathBuf,
    trash: PathBuf,
    path: PathBuf,
    original: Vec<u8>,
}

impl Place {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let videos = root.path().join("videos");
        fs::create_dir(&videos).unwrap();
        let path = footage::make(&videos, PLAIN, SMALL, (1., 4.));
        Self {
            trash: root.path().join("data/Trash"),
            original: fs::read(&path).unwrap(),
            videos,
            path,
            _root: root,
        }
    }

    fn job(&self, replaces: bool) -> Job {
        job(&self.path, 60, 239, replaces.then_some(self.trash.as_path()))
    }

    fn writer(&self, script: &str) -> Writer {
        writer(self.videos.parent().unwrap(), script)
    }

    fn assert_only_the_original(&self, case: &str) {
        assert_eq!(names(&self.videos), [NAME], "{case}");
        assert_eq!(fs::read(&self.path).unwrap(), self.original, "{case}");
        assert!(!self.trash.join("files").exists(), "{case}");
    }

    fn trashed(&self) -> Vec<u8> {
        fs::read(self.trash.join("files").join(NAME)).unwrap()
    }
}

#[test]
fn a_writer_that_fails_or_stands_still_leaves_only_the_original() {
    let place = Place::new();
    for (case, script, says) in [
        ("fails halfway", "head -c 300000 /dev/zero; exit 1", "Could not write"),
        (
            "ends early and well",
            "head -c 300000 /dev/zero",
            "did not come out as chosen",
        ),
        ("stands still", "head -c 300000 /dev/zero; exec sleep 60", "no progress"),
    ] {
        for replaces in [false, true] {
            let mut job = place.job(replaces);
            job.writer = place.writer(script);
            job.writer.stalled = Duration::from_millis(600);
            let began = Instant::now();
            let error = run(&job).unwrap_err();
            assert!(error.contains(says), "{case}: {error}");
            assert!(began.elapsed() < Duration::from_secs(20), "{case}");
            place.assert_only_the_original(case);
        }
    }
    let mut job = place.job(false);
    job.writer.programs = "/nonexistent".into();
    assert!(run(&job).unwrap_err().contains("Could not start"));
    place.assert_only_the_original("no writer");
}

/// A file that plays and is not what was asked for is not saved.
#[test]
fn a_whole_file_that_is_not_what_was_chosen_is_refused() {
    let place = Place::new();
    let made = place.videos.parent().unwrap().join("made");
    fs::create_dir(&made).unwrap();
    let cut = |first, last, name: &str| {
        let saved = run(&job(&place.path, first, last, None)).unwrap();
        let path = made.join(name);
        fs::rename(saved.path, &path).unwrap();
        path
    };
    let right = cut(60, 239, "right.mp4");
    let changed = |name: &str, options: &[&str]| {
        let path = made.join(name);
        let mut args = vec!["-i", right.to_str().unwrap()];
        args.extend(options);
        args.push(path.to_str().unwrap());
        footage::ffmpeg(args);
        path
    };
    let copy = ["-c", "copy"];
    for (file, taken) in [
        (right.clone(), true),
        (cut(61, 239, "late.mp4"), false),
        (cut(60, 238, "short.mp4"), false),
        (cut(59, 239, "long.mp4"), false),
        (changed("silent.mp4", &[&["-an"][..], &copy].concat()), false),
        (
            changed("other-parameters.mp4", &["-crf", "30", "-bf", "0", "-c:a", "copy"]),
            false,
        ),
        (
            changed("sound-that-goes-on.mp4", &["-af", "apad=pad_dur=1", "-c:v", "copy"]),
            false,
        ),
    ] {
        let mut job = place.job(true);
        let script = format!(
            "case \"$*\" in *faststart*) exec cat '{}';; esac; exec /usr/bin/ffmpeg \"$@\"",
            file.display()
        );
        job.writer = place.writer(&script);
        let name = file.file_name().unwrap().to_str().unwrap();
        if taken {
            job.replace = None;
            fs::remove_file(run(&job).unwrap().path).unwrap();
        } else {
            assert!(run(&job).unwrap_err().contains("did not come out as chosen"), "{name}");
        }
        place.assert_only_the_original(name);
    }
}

/// Ordinary work resets the limit, so a long save is not taken for one that stands still.
#[test]
fn a_slow_writer_that_goes_on_is_let_finish() {
    let place = Place::new();
    let mut job = place.job(false);
    job.writer = place.writer("for n in 1 2 3 4 5 6 7 8; do echo out_time_us=$n >> progress; sleep 0.2; done; rm progress; exec /usr/bin/ffmpeg \"$@\"");
    job.writer.stalled = Duration::from_millis(900);
    assert_eq!(run(&job).unwrap().path, place.videos.join(TRIMMED));
}

#[test]
fn stopping_a_save_leaves_only_the_original() {
    let place = Place::new();
    for replaces in [false, true] {
        let mut job = place.job(replaces);
        job.writer = place.writer("case \"$*\" in *faststart*) echo out_time_us=1000000 > progress; exec sleep 60;; esac; exec /usr/bin/ffmpeg \"$@\"");
        let course = Course::default();
        std::thread::scope(|scope| {
            let saving = scope.spawn(|| job.save(&course));
            let began = Instant::now();
            while course.written() == 0 {
                assert!(began.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(course.stop() && !course.goes_through());
            assert_eq!(saving.join().unwrap().unwrap_err(), "Saving stopped.");
        });
        place.assert_only_the_original("stopped");
    }
}

#[test]
fn progress_only_rises_and_ends_with_all_that_is_kept() {
    let place = Place::new();
    for (first, last) in [(60, 239), (125, 230)] {
        let job = job(&place.path, first, last, None);
        let kept = job.last.end - job.first.start;
        let course = Course::default();
        std::thread::scope(|scope| {
            let saving = scope.spawn(|| job.save(&course));
            let mut before = 0;
            while !saving.is_finished() {
                let now = course.written();
                assert!(now >= before && now <= kept, "{before} then {now} of {kept}");
                before = now;
                std::thread::sleep(Duration::from_millis(1));
            }
            saving.join().unwrap().unwrap();
        });
        assert_eq!(course.written(), kept);
        assert!(course.finishing());
    }
}

#[test]
fn a_folder_that_takes_no_file_says_so() {
    let place = Place::new();
    let job = place.job(true);
    fs::set_permissions(&place.videos, fs::Permissions::from_mode(0o555)).unwrap();
    let refused = fs::write(place.videos.join("probe"), b"").is_err();
    let result = run(&job);
    fs::set_permissions(&place.videos, fs::Permissions::from_mode(0o755)).unwrap();
    if refused {
        assert!(result.unwrap_err().contains("cannot save in this video's folder"));
        place.assert_only_the_original("read-only folder");
    }
}

#[test]
fn an_original_that_changes_while_it_is_saved_stays_as_it_became() {
    for (case, change) in [
        ("written to", "printf more >> \"$1\""),
        (
            "written to with its time put back",
            "touch -r \"$1\" \"$1.t\"; printf X | dd of=\"$1\" bs=1 seek=9000 conv=notrunc 2>/dev/null; touch -r \"$1.t\" \"$1\"; rm \"$1.t\"",
        ),
        ("replaced", "printf other > \"$1.new\"; mv \"$1.new\" \"$1\""),
    ] {
        for replaces in [false, true] {
            let place = Place::new();
            let mut job = place.job(replaces);
            let script = format!(
                "/usr/bin/ffmpeg \"$@\" || exit 1; case \"$*\" in *faststart*) set -- '{}'; {change};; esac",
                place.path.display()
            );
            job.writer = place.writer(&script);
            assert!(run(&job).unwrap_err().contains("changed"), "{case}");
            assert_eq!(names(&place.videos), [NAME], "{case}");
            assert_ne!(
                fs::read(&place.path).unwrap(),
                place.original,
                "{case}: the change is kept"
            );
            assert!(!place.trash.join("files").exists(), "{case}");
        }
    }
}

#[test]
fn an_original_that_goes_while_it_is_saved_does_not_take_the_work_along() {
    for (go, others) in [
        ("rm \"$1\"", &[][..]),
        ("mv \"$1\" \"$1.moved\"", &["recording.mp4.moved"]),
    ] {
        for replaces in [false, true] {
            let place = Place::new();
            let mut job = place.job(replaces);
            let script = format!(
                "/usr/bin/ffmpeg \"$@\" || exit 1; case \"$*\" in *faststart*) set -- '{}'; {go};; esac",
                place.path.display()
            );
            job.writer = place.writer(&script);
            let saved = run(&job).unwrap();
            assert_eq!(saved.original, Original::Gone);
            assert_eq!(saved.path, place.videos.join(TRIMMED));
            assert_eq!(names(&place.videos), [&[TRIMMED], others].concat());
        }
    }
}

#[test]
fn replacing_puts_the_original_in_the_trash_and_takes_its_name() {
    let place = Place::new();
    fs::set_permissions(&place.path, fs::Permissions::from_mode(0o640)).unwrap();
    let saved = run(&place.job(true)).unwrap();
    assert_eq!((&saved.path, &saved.original), (&place.path, &Original::Replaced));
    assert_eq!(names(&place.videos), [NAME]);
    assert_eq!(footage::numbers(&place.path, &[], ""), (60..=239).collect::<Vec<_>>());
    assert_eq!(fs::metadata(&place.path).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(place.trashed(), place.original);
    let back = crowbar_fs::restore_from_trash_in(&place.trash.join("files").join(NAME), &place.trash).unwrap();
    assert_eq!(fs::read(back).unwrap(), place.original);
    assert_eq!(
        fs::read_dir(&place.videos).unwrap().count(),
        2,
        "the original comes back beside it"
    );
}

#[test]
fn no_file_that_has_a_name_is_ever_replaced() {
    let place = Place::new();
    for name in [TRIMMED, "recording-trimmed (copy).mp4"] {
        fs::write(place.videos.join(name), name).unwrap();
    }
    let saved = run(&place.job(false)).unwrap();
    assert_eq!(saved.path, place.videos.join("recording-trimmed (copy 2).mp4"));
    for name in [TRIMMED, "recording-trimmed (copy).mp4"] {
        assert_eq!(fs::read_to_string(place.videos.join(name)).unwrap(), name);
    }

    let place = Place::new();
    let film = place.videos.join("recording.mov");
    fs::rename(&place.path, &film).unwrap();
    fs::write(&place.path, b"another").unwrap();
    let saved = run(&job(&film, 60, 239, Some(&place.trash))).unwrap();
    assert_eq!(
        (&saved.path, &saved.original),
        (&place.videos.join(TRIMMED), &Original::NameTaken)
    );
    assert_eq!(fs::read(&place.path).unwrap(), b"another");
    assert_eq!(
        fs::read(place.trash.join("files/recording.mov")).unwrap(),
        place.original
    );
    assert!(said(&saved).contains("its name taken by another file"));
}

/// The new file is still at its path and is written to while the original goes.
#[test]
fn a_new_file_that_someone_writes_to_does_not_take_the_originals_name() {
    use std::io::Write;
    for early in [true, false] {
        let place = Place::new();
        let job = place.job(true);
        let course = Course::default();
        let (whole, _) = job.write_whole(&course).unwrap();
        let (named, standing) = job.publish(whole, &course).unwrap();
        let new = named.path.clone();
        let meddle = || {
            let mut file = fs::File::options().append(true).open(&new).unwrap();
            file.write_all(b"more").unwrap();
        };
        let (path, original) = if early {
            meddle();
            job.settle(named, standing)
        } else {
            job.discard_original(&place.trash).unwrap();
            meddle();
            job.take_its_name(named)
        };
        assert_eq!((path, place.path.exists()), (new, early));
        assert_eq!(
            original,
            if early {
                Original::KeptAlone
            } else {
                Original::InTrashAlone
            }
        );
    }
}

/// Someone moves the new file away, or puts another in its place, before the end.
#[test]
fn only_the_file_that_was_made_takes_the_originals_name() {
    for (another, early) in [(false, true), (true, true), (false, false), (true, false)] {
        let place = Place::new();
        let job = place.job(true);
        let course = Course::default();
        let (whole, _) = job.write_whole(&course).unwrap();
        let (named, standing) = job.publish(whole, &course).unwrap();
        let new = named.path.clone();
        let meddle = || {
            fs::rename(&new, place.videos.join("elsewhere.mp4")).unwrap();
            if another {
                fs::write(&new, b"another").unwrap();
            }
        };
        let (path, original) = if early {
            meddle();
            job.settle(named, standing)
        } else {
            job.discard_original(&place.trash).unwrap();
            meddle();
            job.take_its_name(named)
        };
        assert_eq!(path, new);
        assert_eq!(
            original,
            if early {
                Original::KeptAlone
            } else {
                Original::InTrashAlone
            }
        );
        assert_eq!(
            place.path.exists(),
            early,
            "the original's name is given to nothing else"
        );
        if early {
            assert_eq!(fs::read(&place.path).unwrap(), place.original);
        } else {
            assert_eq!(place.trashed(), place.original);
        }
        assert_eq!(fs::read(&new).ok(), another.then(|| b"another".to_vec()));
        assert!(place.videos.join("elsewhere.mp4").exists());
    }
}

#[test]
fn a_save_is_either_stopped_or_goes_through_and_never_both() {
    for _ in 0..500 {
        let course = Course::default();
        let (stopped, through) = std::thread::scope(|scope| {
            let stop = scope.spawn(|| course.stop());
            let through = scope.spawn(|| course.go_through());
            (stop.join().unwrap(), through.join().unwrap())
        });
        assert!(stopped != through);
        assert_eq!((course.was_stopped(), course.goes_through()), (stopped, through));
        assert_eq!(
            (course.stop(), course.go_through()),
            (stopped, through),
            "it stays decided"
        );
    }
}

#[test]
fn a_long_name_is_cut_short_between_letters_and_leaves_room_for_a_copy() {
    for letter in ["a", "é", "語", "🎬"] {
        let place = Place::new();
        let film = place.videos.join(format!("{}.mov", letter.repeat(240 / letter.len())));
        fs::rename(&place.path, &film).unwrap();
        for replaces in [false, false, true] {
            let saved = run(&job(&film, 60, 239, replaces.then_some(place.trash.as_path()))).unwrap();
            let name = saved
                .path
                .file_name()
                .unwrap()
                .to_str()
                .expect("whole letters")
                .to_owned();
            assert!(name.starts_with(&letter.repeat(200 / letter.len())), "{name}");
            if replaces {
                assert_eq!(saved.original, Original::Replaced);
                let whole = format!("{}.mp4", film.file_stem().unwrap().to_str().unwrap());
                assert_eq!(name, whole, "a name that fits is not cut");
            } else {
                assert!(name.contains("-trimmed"), "{name}");
            }
        }
        assert_eq!(fs::read_dir(&place.videos).unwrap().count(), 3);
    }
}

#[test]
fn a_trash_that_refuses_the_original_leaves_both_files() {
    let place = Place::new();
    fs::write(place.trash.parent().unwrap(), b"in the way").unwrap();
    let saved = run(&place.job(true)).unwrap();
    assert!(matches!(saved.original, Original::NotMoved(_)), "{saved:?}");
    assert_eq!(names(&place.videos), [TRIMMED, NAME]);
    assert_eq!(fs::read(&place.path).unwrap(), place.original);
}

fn child(test: &str, stage: &str, folder: &Path, inside: Option<&[&str]>) -> Command {
    let exe = std::env::current_exe().unwrap();
    let mut command = match inside {
        Some([program, args @ ..]) => {
            let mut command = Command::new(program);
            command.args(args).arg(exe);
            command
        }
        _ => Command::new(exe),
    };
    command
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, stage)
        .env(FOLDER, folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Ends this program at once, with nothing it holds dropped.
fn killed() -> ! {
    let pid = std::process::id().to_string();
    let _ = Command::new("kill").args(["-KILL", &pid]).status();
    unreachable!("it was killed");
}

/// The program goes away between two steps, as when the power does.
#[test]
fn a_crash_after_any_step_loses_neither_the_original_nor_a_whole_file() {
    const TEST: &str = "trim::tests::safety::a_crash_after_any_step_loses_neither_the_original_nor_a_whole_file";
    if let Ok(stage) = std::env::var(CHILD) {
        let root = PathBuf::from(std::env::var_os(FOLDER).unwrap());
        let job = job(&root.join("videos").join(NAME), 60, 239, Some(&root.join("data/Trash")));
        let going = Course::default();
        let (whole, _) = job.write_whole(&going).unwrap();
        if stage == "written" {
            killed();
        }
        job.publish(whole, &going).unwrap();
        if stage == "published" {
            killed();
        }
        job.discard_original(&root.join("data/Trash")).unwrap();
        killed();
    }
    for (stage, left) in [
        ("written", &[NAME][..]),
        ("published", &[TRIMMED, NAME]),
        ("discarded", &[TRIMMED]),
    ] {
        let place = Place::new();
        let ended = child(TEST, stage, place.videos.parent().unwrap(), None)
            .status()
            .unwrap();
        assert_eq!(ended.code(), None, "{stage}: it was cut short");
        assert_eq!(names(&place.videos), left, "{stage}");
        if left.contains(&NAME) {
            assert_eq!(fs::read(&place.path).unwrap(), place.original, "{stage}");
        } else {
            assert_eq!(place.trashed(), place.original, "{stage}");
        }
        if left.contains(&TRIMMED) {
            let new = place.videos.join(TRIMMED);
            assert_eq!(
                footage::numbers(&new, &[], ""),
                (60..=239).collect::<Vec<_>>(),
                "{stage}"
            );
        }
    }
}

#[test]
fn killing_viewer_during_a_save_ends_the_writer_and_leaves_only_the_original() {
    const TEST: &str = "trim::tests::safety::killing_viewer_during_a_save_ends_the_writer_and_leaves_only_the_original";
    if std::env::var_os(CHILD).is_some() {
        let root = PathBuf::from(std::env::var_os(FOLDER).unwrap());
        let mut job = job(&root.join("videos").join(NAME), 125, 200, None);
        job.writer.programs = format!("{}:/usr/bin:/bin", root.join("programs").display());
        let _ = run(&job);
        return;
    }
    let place = Place::new();
    let root = place.videos.parent().unwrap();
    let noted = root.join("pid");
    place.writer(&format!(
        "echo $$ > '{}.new'; mv '{0}.new' '{0}'; head -c 300000 /dev/zero; exec sleep 60",
        noted.display()
    ));
    let mut viewer = child(TEST, "killed", root, None).spawn().unwrap();
    let began = Instant::now();
    while !noted.exists() {
        assert!(began.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    viewer.kill().unwrap();
    viewer.wait().unwrap();
    let pid = fs::read_to_string(noted).unwrap();
    let state = || fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
    while !(state().is_empty() || state().contains(") Z ")) {
        assert!(
            began.elapsed() < Duration::from_secs(25),
            "the writer goes on without Viewer"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    place.assert_only_the_original("killed");
}

/// Runs inside a namespace where a small disk can be mounted without being root.
#[test]
fn a_full_disk_leaves_only_the_original_and_another_disk_takes_it_to_the_trash() {
    const TEST: &str =
        "trim::tests::safety::a_full_disk_leaves_only_the_original_and_another_disk_takes_it_to_the_trash";
    if std::env::var_os(CHILD).is_some() {
        let root = PathBuf::from(std::env::var_os(FOLDER).unwrap());
        let videos = root.join("videos");
        let mounted = Command::new("mount")
            .args(["-t", "tmpfs", "-o", "size=96m", "tmpfs"])
            .arg(&videos)
            .status()
            .unwrap();
        assert!(mounted.success());
        let noisy = Kind {
            options: &[
                "-preset",
                "veryfast",
                "-vf",
                "noise=alls=70:allf=t,setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,format=yuv420p",
            ],
            ..PLAIN
        };
        let path = footage::make(&videos, noisy, ("640x360", 60, 5.), (1., 4.));
        let original = fs::read(&path).unwrap();
        assert!(original.len() > 8 << 20, "{}", original.len());
        let trash = root.join("data/Trash");
        let filler = videos.join("filler");
        let volume = rustix::fs::statvfs(&videos).unwrap();
        let free = volume.f_bavail * volume.f_frsize;
        for room in [2_u64 << 20, 1 << 19, 0] {
            fs::write(&filler, vec![0; (free - room) as usize]).unwrap();
            for (first, last) in [(60, 239), (125, 230)] {
                let error = run(&job(&path, first, last, Some(&trash))).unwrap_err();
                assert!(error.contains("disk is full"), "{room}: {error}");
                assert_eq!(names(&videos), ["filler", NAME]);
                assert_eq!(fs::read(&path).unwrap(), original);
                assert!(!trash.exists());
            }
        }
        fs::remove_file(filler).unwrap();
        let saved = run(&job(&path, 60, 239, Some(&trash))).unwrap();
        assert_eq!((saved.path, saved.original), (path, Original::Replaced));
        assert_eq!(names(&videos), [NAME]);
        assert_eq!(fs::read(trash.join("files").join(NAME)).unwrap(), original);
        fs::write(root.join("done"), b"").unwrap();
        return;
    }
    let apart = ["unshare", "--user", "--map-root-user", "--mount"];
    let allowed = Command::new(apart[0]).args(&apart[1..]).arg("true").status();
    if !allowed.is_ok_and(|status| status.success()) {
        eprintln!("skipped: this system lets no one mount a small disk without root");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("videos")).unwrap();
    let mut inside = child(TEST, "disk", root.path(), Some(&apart));
    let ended = inside.stderr(Stdio::piped()).output().unwrap();
    assert!(
        root.path().join("done").exists(),
        "{}",
        String::from_utf8_lossy(&ended.stderr)
    );
}
