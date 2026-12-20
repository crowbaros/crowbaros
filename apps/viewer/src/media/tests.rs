// SPDX-License-Identifier: MIT
use super::*;
use crate::media_worker::{decode, milliseconds};
use std::{fs, process::Command};

#[test]
fn media_detection_keeps_images_and_documents_on_their_existing_path() {
    assert!(is_media(Path::new("clip.MP4")));
    assert!(is_media(Path::new("song.flac")));
    assert!(is_media(Path::new("camera.MTS")));
    assert!(is_media(Path::new("recording.wma")));
    assert!(!is_media(Path::new("poster.png")));
    assert!(!is_media(Path::new("paper.pdf")));
}

pub(crate) fn fixture(root: &Path, ext: &str) -> PathBuf {
    let path = root.join(format!("a clip.{ext}"));
    let chapters = root.join("chapters");
    fs::write(
        &chapters,
        concat!(
            ";FFMETADATA1\n",
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Red\n",
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=3000\ntitle=Blue\n"
        ),
    )
    .unwrap();
    let mut command = Command::new("ffmpeg");
    command.args([
        "-nostdin",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=3",
    ]);
    if ext != "wav" {
        command
            .args([
                "-f",
                "lavfi",
                "-i",
                concat!(
                    "color=red:s=96x64:r=10:d=1[r];color=blue:s=96x64:r=10:d=1.9[b];",
                    "color=lime:s=96x64:r=10:d=0.1[g];[r][b][g]concat=n=3:v=1:a=0"
                ),
                "-i",
            ])
            .arg(chapters)
            .args([
                "-map",
                "1:v",
                "-map",
                "0:a",
                "-map_chapters",
                "2",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-threads",
                "1",
            ]);
    }
    assert!(command.arg(&path).status().unwrap().success());
    path
}

fn until(rx: &Updates, condition: impl Fn(&Update) -> bool) -> Update {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match rx.try_recv() {
            Ok(Ok(update)) if condition(&update) => return update,
            Ok(Err(error)) => panic!("{error}"),
            Err(async_channel::TryRecvError::Closed) => panic!("Playback closed"),
            _ => {}
        }
        assert!(Instant::now() < deadline, "Missing playback event");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn plays_pauses_and_seeks_local_media_with_no_display_or_audio_device() {
    let root = tempfile::tempdir().unwrap();
    for ext in ["mp4", "mkv", "wav"] {
        let path = fixture(root.path(), ext);
        let (player, rx) = Playback::start(path.clone()).unwrap();
        let first = until(&rx, |u| u.state.paused);
        let info = &first.source.info;
        assert!(info.streams.iter().any(|s| s.codec_type == "audio"));
        assert_eq!(first.image.is_some(), ext != "wav");
        if let Some(image) = &first.image {
            assert!(image.as_bytes(0).unwrap()[2] > 200);
        }
        fs::remove_file(&path).unwrap();
        player.send(Control::Pause(false)).unwrap();
        until(&rx, |u| !u.state.paused && u.state.position.unwrap() > 0.15);
        player.send(Control::Pause(true)).unwrap();
        until(&rx, |u| u.state.paused);
        player.send(Control::Seek(1500)).unwrap();
        let sought = until(&rx, |u| {
            u.state.paused
                && (u.state.position.unwrap() - 1.5).abs() < 0.11
                && u.image.as_ref().is_none_or(|image| image.as_bytes(0).unwrap()[0] > 200)
        });
        if ext != "wav" {
            assert_eq!(info.chapters.len(), 2);
            assert_eq!(info.chapters[1].tags.title.as_deref(), Some("Blue"));
            let captured =
                |time| decode(&player.frames.capture(time).unwrap().recv_blocking().unwrap().unwrap()).unwrap();
            assert!(captured(0.5)[(0, 0)][0] > 200);
            let blue = captured(sought.state.position.unwrap());
            assert_eq!(blue.dimensions(), (96, 64));
            assert!(blue[(0, 0)][2] > 200);
            let strip = player.frames.preview().unwrap().recv_blocking().unwrap().unwrap();
            assert!(strip.len() >= 3);
            assert!(strip[0].1[(0, 0)][0] > 200 && strip[2].1[(0, 0)][2] > 200);
            player.send(Control::Seek(2750)).unwrap();
            until(&rx, |u| u.state.position.unwrap() >= 2.7);
            player.send(Control::Pause(false)).unwrap();
            let last = until(&rx, |u| u.state.ended);
            assert_eq!(last.state.position.and_then(milliseconds), info.duration(), "{ext}");
            assert!(captured(last.state.position.unwrap())[(0, 0)][1] > 200);
            assert!(captured(2.999)[(0, 0)][1] > 200);
            player.send(Control::Pause(true)).unwrap();
            player.send(Control::Seek(0)).unwrap();
            let replay = until(&rx, |u| {
                !u.state.ended
                    && u.state.position.unwrap() < 0.2
                    && u.image.as_ref().unwrap().as_bytes(0).unwrap()[2] > 200
            });
            assert!(captured(replay.state.position.unwrap())[(0, 0)][0] > 200);
            let _pending = player.frames.preview().unwrap();
        }
        let closing = Instant::now();
        drop(player);
        assert!(closing.elapsed() < Duration::from_secs(4));
        assert!(rx.is_closed());
    }
}

#[test]
fn grid_thumbnails_are_scaled_by_the_reader_and_honor_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let path = fixture(root.path(), "mp4");
    let source = Source::open(&path, &stop).unwrap();
    let image = source.thumbnail(48, &stop).unwrap();
    assert_eq!(image.dimensions(), (48, 32));
    assert!(image[(0, 0)][0] > 200);
    stop.store(true, Ordering::Release);
    assert_eq!(source.thumbnail(48, &stop).unwrap_err(), "Reading stopped.");
}

#[test]
fn end_of_file_selects_the_last_frame_even_before_the_final_clock_event() {
    let root = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let path = fixture(root.path(), "mp4");
    let source = Arc::new(Source::open(&path, &stop).unwrap());
    let mut state = State {
        position: Some(2.8),
        ..Default::default()
    };
    let position = |state| Update::new(source.clone(), state, None).state.position.unwrap();
    assert_eq!(position(state), 2.8);
    state.ended = true;
    let end = position(state);
    assert_eq!(end, 3.0);
    assert!(decode(&source.frame(end, &stop).unwrap()).unwrap()[(0, 0)][1] > 200);
    state.ended = false;
    state.position = Some(0.);
    assert_eq!(position(state), 0.);
}

#[test]
fn a_capture_between_timestamps_keeps_the_frame_still_on_screen() {
    let root = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let path = fixture(root.path(), "mp4");
    let source = Source::open(&path, &stop).unwrap();
    for (ms, channel) in [(999, 0), (1000, 2), (2899, 2), (2900, 1), (2999, 1)] {
        let png = source.frame(f64::from(ms) / 1000., &stop).unwrap();
        let color = decode(&png).unwrap()[(0, 0)];
        assert!(color[channel] > 200, "at {ms} ms: {color:?}");
    }
}

#[test]
fn a_30_fps_capture_includes_a_rounded_timestamp_and_the_last_frame() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fractional.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=96x64:r=30:d=3,drawbox=c=lime:t=fill:enable='eq(n,2)+eq(n,89)'",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let stop = AtomicBool::new(false);
    let source = Source::open(&path, &stop).unwrap();
    for (at, channel) in [
        (0.066, 0),
        (2. / 30., 1),
        (0.067, 1),
        (0.1, 0),
        (2.96, 0),
        (89. / 30., 1),
        (3., 1),
    ] {
        let pixel = decode(&source.frame(at, &stop).unwrap()).unwrap()[(0, 0)];
        assert!(pixel[channel] > 200, "{at}: {pixel:?}");
    }
}

#[test]
fn a_priming_offset_is_a_ready_first_frame_even_after_a_seek() {
    let mut state = State::default();
    state.observe_position(f64::NAN);
    assert!(state.position.is_none());
    for at in [-0.007, 46., -0.001] {
        state.observe_position(at);
        assert_eq!(state.position, Some(at.max(0.)));
    }
    state.observe_position(f64::INFINITY);
    assert_eq!(state.position, Some(0.));
}

#[test]
fn refuses_nonregular_inputs_and_playlist_content() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("list.mp4");
    fs::write(&path, b"#EXTM3U\nmissing.mp4\n").unwrap();
    for target in [root.path(), &path] {
        assert!(Source::open(target, &AtomicBool::new(false)).is_err());
    }
}

proptest::proptest! {
    #[test]
    fn valid_times_round_trip_through_milliseconds(ms in 0..9_000_000_000_000_u64) {
        proptest::prop_assert_eq!(milliseconds(ms as f64/1000.),Some(ms));
    }
}
