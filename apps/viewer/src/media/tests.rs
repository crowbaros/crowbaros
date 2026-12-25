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
        let near = if ext == "wav" { 0.25 } else { 0.11 };
        let path = fixture(root.path(), ext);
        let (player, rx) = Playback::start(path.clone(), false).unwrap();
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
                && (u.state.position.unwrap() - 1.5).abs() < near
                && u.image.as_ref().is_none_or(|image| image.as_bytes(0).unwrap()[0] > 200)
        });
        if ext != "wav" {
            assert_eq!(info.chapters.len(), 2);
            assert_eq!(info.chapters[1].tags.title.as_deref(), Some("Blue"));
            let captured = |time| decode(&player.frames.capture(time, None).unwrap().recv().unwrap().unwrap()).unwrap();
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
        drop(player);
        assert!(rx.is_closed());
    }
}

#[test]
fn stepping_immediately_after_a_chapter_seek_uses_the_new_frame() {
    let root = tempfile::tempdir().unwrap();
    let (player, updates) = Playback::start(fixture(root.path(), "mp4"), false).unwrap();
    until(&updates, |u| u.state.paused);
    for (start, forward, expected) in [(1000, true, 1100), (1600, false, 1500)] {
        player.send(Control::Seek(start)).unwrap();
        player.send(Control::FrameStep(forward)).unwrap();
        let frame = until(&updates, |u| {
            u.state.paused && u.state.position.and_then(milliseconds) == Some(expected)
        });
        assert!(frame.image.unwrap().as_bytes(0).unwrap()[0] > 200);
    }
}

#[test]
fn a_full_preview_queue_cannot_block_an_explicit_frame_capture() {
    let (frames, _readers) = Frames::new();
    let mut previews = Vec::new();
    while let Ok(preview) = frames.preview() {
        previews.push(preview);
        assert!(previews.len() <= 2);
    }
    assert!(!previews.is_empty());
    assert!(frames.capture(1.5, None).is_ok());
}

#[test]
fn a_quote_captures_a_frame_while_previews_are_waiting_and_skips_expired_work() {
    let dir = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let source = Source::open(&fixture(dir.path(), "mp4"), &stop).unwrap();
    let (frames, readers) = Frames::new();
    let waiting = frames.preview().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    thread::scope(|scope| {
        let worker = scope.spawn(|| readers.capture(&source, &stop));
        let result = frames.capture(1.5, Some(deadline)).unwrap();
        let png = result.recv_timeout(Duration::from_secs(35));
        frames.captures.close();
        worker.join().unwrap();
        let frame = decode(&png.unwrap().unwrap()).unwrap();
        assert_eq!(frame.dimensions(), (96, 64));
        assert!(frame[(0, 0)][2] > 200);
        assert!(waiting.is_empty());
    });
    for at in [0., 1.5] {
        let expired = source.still(at, crowbar_ui::quote::MAX_EDGE, Instant::now(), &stop);
        assert_eq!(expired.unwrap_err(), "Could not capture the frame in time.");
    }
}

#[test]
fn large_quote_attachments_keep_the_frame_and_aspect_ratio_without_resizing_saved_frames() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.mkv");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=2048x1024:r=1:d=1,format=yuv420p10le",
            "-c:v",
            "ffv1",
            "-threads",
            "1",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let stop = AtomicBool::new(false);
    let source = Source::open(&path, &stop).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let png = source.still(0., crowbar_ui::quote::MAX_EDGE, deadline, &stop).unwrap();
    assert_eq!(image::load_from_memory(&png).unwrap().color(), image::ColorType::Rgba8);
    let attachment = decode(&png).unwrap();
    assert_eq!(attachment.dimensions(), (1920, 960));
    assert!(attachment[(0, 0)][2] > 200);
    let original = decode(&source.frame(0., &stop).unwrap()).unwrap();
    assert_eq!(original.dimensions(), (2048, 1024));
    assert!(original[(0, 0)][2] > 200);
}

#[test]
fn a_noisy_ten_bit_frame_uses_the_shared_retry_and_its_exact_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("noise.mkv");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=gray:s=2048x1024:r=1:d=1,format=yuv444p10le,noise=alls=100:allf=u:all_seed=42",
            "-pix_fmt",
            "yuv444p10le",
            "-c:v",
            "ffv1",
            "-threads",
            "1",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let stop = AtomicBool::new(false);
    let source = Source::open(&path, &stop).unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let frame = source.still(0., crowbar_ui::quote::MAX_EDGE, deadline, &stop).unwrap();
    let pixels = decode(&frame).unwrap();
    assert_eq!(pixels.dimensions(), (1920, 960));
    let selected = crowbar_ui::quote::png(&pixels, "Video frame").unwrap();
    let preview = crowbar_ui::quote::preview(image::DynamicImage::ImageRgba8(pixels)).unwrap();
    assert!(preview.width < 1920 && preview.height * 2 == preview.width);
    assert!(preview.png_base64 == selected.data_base64);
    let bytes =
        selected.data_base64.len() / 4 * 3 - selected.data_base64.chars().rev().take_while(|c| *c == '=').count();
    assert!(bytes <= 2 * 1024 * 1024);
    assert_eq!(
        decode(&source.frame(0., &stop).unwrap()).unwrap().dimensions(),
        (2048, 1024)
    );
}

#[test]
fn closing_playback_releases_queued_readers_even_if_an_offer_still_exists() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), "mp4");
    let (player, updates) = Playback::start(path, false).unwrap();
    until(&updates, |u| u.state.paused);
    let frames = player.frames.clone();
    let strip = frames.preview().unwrap();
    let capture = frames.capture(1.5, None).unwrap();
    drop(player);
    assert!(frames.preview().is_err() && frames.capture(0., None).is_err());
    assert!(strip.is_closed());
    assert!(!matches!(capture.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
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
fn a_jump_is_answered_once_its_seek_has_landed_and_playback_is_paused() {
    let root = tempfile::tempdir().unwrap();
    let path = fixture(root.path(), "mp4");
    let source = Arc::new(Source::open(&path, &AtomicBool::new(false)).unwrap());
    let state = State {
        position: Some(1.6),
        paused: true,
        ..Default::default()
    };
    let mut update = Update::new(source, state, None, 0, None);
    let number = update.state.seeking.send();
    assert!(!update.reached());
    update.state.seeking.replied(number);
    assert!(!update.reached());
    update.state.seeking.began();
    assert!(!update.reached());
    update.state.seeking.restarted();
    assert!(update.reached());
    update.state.paused = false;
    assert!(!update.reached());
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
    let position = |state| {
        Update::new(source.clone(), state, None, 0, None)
            .state
            .position
            .unwrap()
    };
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

#[test]
fn the_boost_is_bounded_and_an_unavailable_output_does_not_stop_playback() {
    let root = tempfile::tempdir().unwrap();
    let (player, rx) = Playback::start(fixture(root.path(), "wav"), false).unwrap();
    until(&rx, |u| u.state.paused);
    player.send(Control::SetVolume(170.)).unwrap();
    until(&rx, |u| u.state.gain == Some(150.));
    player.send(Control::SetVolume(65.)).unwrap();
    let lower = until(&rx, |u| u.state.gain != Some(150.));
    assert_eq!(lower.state.volume, 65.);
    assert_eq!(lower.state.gain, Some(65.));
    player.send(Control::Pause(false)).unwrap();
    let playing = until(&rx, |u| !u.state.paused && u.state.position.unwrap() > 0.15);
    assert_eq!(playing.state.volume, 65.);
}

pub(crate) fn captioned_movie(root: &Path, video: &Path) -> PathBuf {
    let subtitle = root.join("movie.en.srt");
    fs::write(&subtitle, b"1\n00:00:00,000 --> 00:00:02,999\nCaptions\n").unwrap();
    let movie = root.join("movie.mkv");
    assert!(
        Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(video)
            .arg("-i")
            .arg(&subtitle)
            .args([
                "-map",
                "0:v",
                "-map",
                "0:a",
                "-map",
                "0:a",
                "-map",
                "1:s",
                "-c",
                "copy",
                "-metadata:s:a:0",
                "language=jpn",
                "-metadata:s:a:1",
                "language=eng",
                "-metadata:s:s:0",
                "language=fra"
            ])
            .arg(&movie)
            .status()
            .unwrap()
            .success()
    );
    movie
}

#[test]
fn the_player_keeps_the_open_subtitle_until_teardown() {
    let root = tempfile::tempdir().unwrap();
    let path = fixture(root.path(), "mp4");
    let subtitle = path.with_extension("en.srt");
    fs::write(
        &subtitle,
        b"1
00:00:00,000 --> 00:00:02,999
Captions
",
    )
    .unwrap();
    let file = crate::playback_state::sibling_subtitles(&path).pop().unwrap();
    let descriptor = Arc::downgrade(&file.file);
    fs::remove_file(subtitle).unwrap();
    let (player, rx) = Playback::start(path, false).unwrap();
    until(&rx, |u| u.state.paused);
    player.send(Control::AddSubtitle(file)).unwrap();
    until(&rx, |u| {
        assert_eq!(u.state.subtitle_failures, 0);
        u.state.subtitle == Some(1)
    });
    assert!(descriptor.upgrade().is_some());
    drop(player);
    assert!(descriptor.upgrade().is_none());
}

#[test]
fn a_subtitle_that_outgrows_its_limit_before_selection_cannot_be_loaded() {
    let root = tempfile::tempdir().unwrap();
    let path = fixture(root.path(), "mp4");
    let subtitle = path.with_extension("en.srt");
    fs::write(&subtitle, b"1\n00:00:00,000 --> 00:00:02,999\nCaptions\n").unwrap();
    let track = crate::playback_state::sibling_subtitles(&path).pop().unwrap();
    let (player, rx) = Playback::start(path, false).unwrap();
    until(&rx, |u| u.state.paused);
    fs::OpenOptions::new()
        .write(true)
        .open(&subtitle)
        .unwrap()
        .set_len((8 << 20) + 1)
        .unwrap();
    player.send(Control::AddSubtitle(track)).unwrap();
    let failed = until(&rx, |u| u.state.subtitle_failures > 0 || u.state.subtitle.is_some());
    assert_eq!(failed.state.subtitle, None);
    assert_eq!(failed.state.subtitle_failures, 1);
    player.send(Control::Seek(1500)).unwrap();
    until(&rx, |u| u.state.paused && u.state.position.unwrap() >= 1.4);
}

#[test]
fn each_unreadable_subtitle_reports_a_failure() {
    let root = tempfile::tempdir().unwrap();
    let (player, rx) = Playback::start(fixture(root.path(), "mp4"), false).unwrap();
    until(&rx, |u| u.state.paused);
    for count in 1..=2 {
        let unreadable = crate::playback_state::SubtitleFile {
            file: Arc::new(fs::File::open(root.path()).unwrap()),
            demuxer: "srt",
            language: None,
        };
        player.send(Control::AddSubtitle(unreadable)).unwrap();
        until(&rx, |u| u.state.subtitle_failures == count);
    }
}

#[test]
fn embedded_and_sibling_subtitles_select_once_and_can_be_disabled() {
    let root = tempfile::tempdir().unwrap();
    let movie = captioned_movie(root.path(), &fixture(root.path(), "mp4"));
    let subtitle = root.path().join("movie.en.srt");
    for ext in ["ass", "vtt"] {
        assert!(
            Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(&subtitle)
                .arg(movie.with_extension(ext))
                .status()
                .unwrap()
                .success()
        );
    }
    let subtitles = crate::playback_state::sibling_subtitles(&movie);
    assert_eq!(subtitles.len(), 3);
    fs::remove_file(subtitle).unwrap();
    let (player, rx) = Playback::start(movie, false).unwrap();
    let first = until(&rx, |u| u.state.paused);
    assert_eq!(first.state.subtitle, None);
    let info = &first.source.info;
    assert_eq!(
        info.audio_tracks()
            .next()
            .and_then(crate::media_worker::Info::stream_language),
        Some("jpn")
    );
    assert_eq!(
        info.subtitle_tracks()
            .next()
            .and_then(crate::media_worker::Info::stream_language),
        Some("fra")
    );
    for _ in 0..2 {
        player.send(Control::SubtitleTrack(Some(1))).unwrap();
        until(&rx, |u| u.state.subtitle == Some(1));
        for (index, subtitle) in subtitles.iter().enumerate() {
            player.send(Control::AddSubtitle(subtitle.clone())).unwrap();
            until(&rx, |u| {
                assert_eq!(
                    u.state.subtitle_failures, 0,
                    "{} subtitle load failed",
                    subtitle.demuxer
                );
                u.state.subtitle == Some(index as i64 + 2)
            });
        }
        player.send(Control::SubtitleTrack(None)).unwrap();
        until(&rx, |u| u.state.subtitle.is_none());
    }
}

mod seeking {
    use crate::mpv_ffi::Seeking;
    use proptest::prelude::*;

    #[test]
    fn the_restart_of_an_earlier_seek_does_not_land_the_newest() {
        let mut seeking = Seeking::default();
        assert!(seeking.landed());
        let first = seeking.send();
        seeking.replied(first);
        seeking.began();
        let second = seeking.send();
        seeking.restarted();
        assert!(!seeking.landed());
        seeking.replied(first);
        seeking.began();
        seeking.restarted();
        assert!(!seeking.landed());
        seeking.replied(second);
        seeking.restarted();
        assert!(!seeking.landed());
        seeking.began();
        seeking.restarted();
        assert!(seeking.landed());
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Step {
        Send,
        Reply { behind: u64 },
        Begin,
        Restart,
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            Just(Step::Send),
            (0..3_u64).prop_map(|behind| Step::Reply { behind }),
            Just(Step::Begin),
            Just(Step::Restart),
        ]
    }

    proptest! {
        #[test]
        fn a_seek_lands_only_after_its_reply_then_a_seek_then_a_restart(
            steps in proptest::collection::vec(step(), 0..40),
        ) {
            let mut seeking = Seeking::default();
            let mut newest = 0_u64;
            let mut since = None::<Vec<Step>>;
            for step in steps {
                match step {
                    Step::Send => newest = seeking.send(),
                    Step::Reply { behind } => seeking.replied(newest.saturating_sub(behind)),
                    Step::Begin => seeking.began(),
                    Step::Restart => seeking.restarted(),
                }
                if step == Step::Send {
                    since = Some(Vec::new());
                } else if let Some(since) = &mut since {
                    since.push(step);
                }
                let landed = since.as_ref().is_none_or(|since| {
                    let mut heard = since.iter();
                    [Step::Reply { behind: 0 }, Step::Begin, Step::Restart]
                        .iter()
                        .all(|wanted| heard.any(|step| step == wanted))
                });
                prop_assert_eq!(seeking.landed(), landed);
            }
        }
    }
}

mod waiting {
    use super::super::{Commands, Control, Frame};
    use proptest::prelude::*;

    fn frame(start: u64) -> Frame {
        Frame {
            before: 0,
            start,
            end: 9,
            key: false,
            enter: 0,
        }
    }

    fn command() -> impl Strategy<Value = Control> {
        prop_oneof![
            any::<bool>().prop_map(Control::Pause),
            (0..9_u64).prop_map(Control::Seek),
            (0..9_u64).prop_map(|start| Control::Show(frame(start))),
            (-3..3_i64).prop_map(Control::Relative),
            any::<bool>().prop_map(Control::FrameStep),
            any::<bool>().prop_map(Control::SetLoop),
            proptest::option::of(0..9_u64).prop_map(|start| Control::EndWith(start.map(frame))),
            (0..100_u8).prop_map(|level| Control::SetVolume(f64::from(level))),
        ]
    }

    #[derive(Debug, Default, PartialEq)]
    struct Left {
        paused: Option<bool>,
        looped: Option<bool>,
        end: Option<Option<u64>>,
        picture: Option<(u64, bool)>,
    }

    /// What a player that did all of these is left with.
    fn left(commands: &[Control]) -> Left {
        let mut left = Left::default();
        for command in commands {
            match command {
                Control::Pause(paused) => left.paused = Some(*paused),
                Control::SetLoop(looped) => left.looped = Some(*looped),
                Control::EndWith(last) => left.end = Some(last.map(|last| last.start)),
                Control::Seek(at) => left.picture = Some((*at, false)),
                Control::Show(frame) => left.picture = Some((frame.start, true)),
                _ => {}
            }
        }
        left
    }

    proptest! {
        #[test]
        fn a_player_that_is_held_up_still_gets_the_last_range_picture_and_state(
            sent in proptest::collection::vec(command(), 0..200),
        ) {
            let waiting = Commands::default();
            for command in &sent {
                let always = !matches!(command, Control::Relative(_) | Control::FrameStep(_) | Control::SetVolume(_));
                prop_assert!(waiting.push(command.clone()).is_ok() || !always);
            }
            let arrived: Vec<_> = std::iter::from_fn(|| waiting.next()).collect();
            prop_assert!(arrived.len() <= Commands::WAITING + 4);
            prop_assert_eq!(left(&arrived), left(&sent));
        }
    }
}
