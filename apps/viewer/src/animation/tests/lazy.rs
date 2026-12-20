// SPDX-License-Identifier: MIT

use super::*;
use crate::image_document::load_image;
use std::io::{Seek, SeekFrom};

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn webp(pairs: usize) -> Vec<u8> {
    let pixel = PixelRect {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    regions::animated_webp((1, 1), &[(pixel, RED, 2), (pixel, BLUE, 2)].repeat(pairs))
}

#[test]
fn the_frame_totals_are_exact_only_after_the_end_is_known() {
    let gif = gif(&[(RED, 100), (BLUE, 100)].repeat(1025), 1, 1);
    for bytes in [gif, webp(1025)] {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), &bytes).unwrap();
        let start = Arc::new(load_image(file.path()).unwrap());
        let summary = start.animation.as_ref().unwrap().summary;
        assert!(!summary.complete && summary.count < 2050);
        assert!(
            start
                .metadata
                .iter()
                .all(|(key, _)| key != "Frames" && key != "Duration")
        );
        assert_eq!(start.rgba, RED);
        let next = start.clone().at_frame(Target::Step(2048), Arc::default()).unwrap();
        assert_eq!(next.rgba, RED);
        assert!(!next.animation.as_ref().unwrap().summary.complete);
        assert!(
            next.metadata
                .iter()
                .all(|(key, _)| key != "Frames" && key != "Duration")
        );
        let last = next.at_frame(Target::Step(1), Arc::default()).unwrap();
        assert_eq!(last.rgba, BLUE);
        assert!(last.animation.as_ref().unwrap().summary.complete);
        let first = last.clone().at_frame(Target::Step(1), Arc::default()).unwrap();
        assert_eq!(first.rgba, start.rgba);
        assert_eq!(first.animation.as_ref().unwrap().index, 0);
        for frame in [first, last] {
            assert!(frame.metadata.contains(&("Frames".into(), "2050".into())));
            assert!(frame.metadata.contains(&("Duration".into(), "205.00 s".into())));
            assert_eq!(frame.metadata.len(), start.metadata.len() + 2);
        }
        assert_eq!(std::fs::read(file.path()).unwrap(), bytes);
    }
}

#[test]
fn cancelling_an_index_scan_reopens_the_cursor_on_the_same_file() {
    for (kind, bytes) in [
        (Kind::Gif, gif(&[(RED, 100), (BLUE, 100)].repeat(1025), 1, 1)),
        (Kind::WebP, webp(1025)),
    ] {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        let job = Job::default();
        let input = Input::new(&file, job.token()).unwrap();
        let mut timeline = Timeline::inspect(&input, kind).unwrap().unwrap();
        job.cancel();
        assert!(
            timeline
                .resolve(&input, kind, 0, Target::Step(-1))
                .unwrap_err()
                .contains("cancelled")
        );
        input.start(Arc::default()).unwrap();
        assert_eq!(timeline.resolve(&input, kind, 0, Target::Step(-1)).unwrap(), 2049);
        assert!(timeline.summary.complete);
        assert_eq!(timeline.summary.duration, Duration::from_secs(205));
    }
}

#[test]
fn indexing_delays_never_decodes_a_later_damaged_webp_frame() {
    let mut bytes = webp(2);
    let frame = bytes.windows(4).rposition(|s| s == b"VP8L").unwrap();
    bytes[frame + 9] = 1;
    let (first, pixels) = from_bytes(&bytes, Kind::WebP, limits()).unwrap().unwrap();
    assert_eq!(pixels, RED);
    assert_eq!(first.summary.count, 4);
    assert_eq!(first.summary.duration, Duration::from_millis(400));
    let (last_good, pixels) = first.frame(2, Arc::default()).unwrap();
    assert_eq!(pixels, RED);
    assert!(matches!(
        last_good.frame(3, Arc::default()),
        Err(error) if error.contains("does not match its dimensions")
    ));
    assert_eq!(last_good.frame(1, Arc::default()).unwrap().1, BLUE);
}

#[test]
fn webp_limits_the_frame_payload_without_counting_trailing_chunks() {
    let padding = 96u32 << 20;
    let mut bytes = webp(1);
    let frame = bytes.windows(4).position(|s| s == b"ANMF").unwrap();
    let next = bytes.windows(4).rposition(|s| s == b"ANMF").unwrap();
    let total = bytes.len() as u32 + padding;
    bytes[4..8].copy_from_slice(&total.to_le_bytes());
    bytes[frame + 4..frame + 8].copy_from_slice(&((next - frame) as u32 + padding).to_le_bytes());
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&bytes[..next]).unwrap();
    file.write_all(b"JUNK").unwrap();
    file.write_all(&padding.to_le_bytes()).unwrap();
    file.seek(SeekFrom::Current(i64::from(padding))).unwrap();
    file.write_all(&bytes[next..]).unwrap();
    let (first, pixels) = decode(&file, Kind::WebP, limits(), Arc::default()).unwrap().unwrap();
    assert_eq!(pixels, RED);
    assert_eq!(first.frame(1, Arc::default()).unwrap().1, BLUE);

    let payload = bytes.windows(4).position(|s| s == b"VP8L").unwrap();
    file.seek(SeekFrom::Start((payload + 4) as u64)).unwrap();
    file.write_all(&((next - payload) as u32 + padding).to_le_bytes())
        .unwrap();
    assert!(decode(&file, Kind::WebP, limits(), Arc::default()).is_err());
}

fn sparse_webp() -> tempfile::NamedTempFile {
    let mut pairs = webp(3);
    let start = pairs.windows(4).position(|chunk| chunk == b"ANIM").unwrap();
    pairs[start + 12..start + 14].copy_from_slice(&2u16.to_le_bytes());
    let padding = 65u32 << 20;
    let mut file = tempfile::Builder::new().suffix(".webp").tempfile().unwrap();
    file.write_all(&pairs[..4]).unwrap();
    file.write_all(&(padding + u32::try_from(pairs.len()).unwrap()).to_le_bytes())
        .unwrap();
    file.write_all(&pairs[8..start]).unwrap();
    file.write_all(b"JUNK").unwrap();
    file.write_all(&padding.to_le_bytes()).unwrap();
    file.seek(SeekFrom::Current(i64::from(padding))).unwrap();
    file.write_all(&pairs[start..]).unwrap();
    file
}

#[gpui::test]
fn stepping_and_finite_playback_cross_the_indexed_prefix(cx: &mut gpui::TestAppContext) {
    let file = sparse_webp();
    cx.update(crate::init);
    for motion in [false, true] {
        let (view, win) = cx.add_window_view(|w, cx| {
            let mut viewer = crate::app::Viewer::new(None, w, cx);
            viewer.motion = if motion { || true } else { || false };
            viewer
        });
        win.simulate_keystrokes("ctrl-o");
        win.simulate_path_prompt_response(|_| Some(vec![file.path().to_owned()]));
        win.run_until_parked();
        let state = |win: &mut gpui::VisualTestContext| {
            win.update(|_, cx| {
                let viewer = view.read(cx);
                let playback = viewer.playback.unwrap();
                let Some(crate::app::Document::Image(loaded, _)) = &viewer.document else {
                    panic!()
                };
                assert_eq!(loaded.animation.as_ref().unwrap().index, playback.displayed());
                assert_eq!(
                    loaded.rgba,
                    if playback.displayed().is_multiple_of(2) {
                        RED
                    } else {
                        BLUE
                    }
                );
                assert!(loaded.metadata.contains(&(
                    "File size".into(),
                    format!("{} bytes", file.as_file().metadata().unwrap().len())
                )));
                (playback.position(playback.displayed()), playback.playing())
            })
        };
        assert_eq!(state(win), ("1 / …".into(), motion));
        if motion {
            for tick in 1..=12 {
                win.executor().advance_clock(Duration::from_millis(100));
                win.run_until_parked();
                let total = if tick < 5 { "…" } else { "6" };
                let index = tick.min(11) % 6;
                assert_eq!(state(win), (format!("{} / {total}", index + 1), tick < 12));
            }
        } else {
            win.update(|_, cx| {
                view.update(cx, |s, cx| {
                    for forward in [true, true, true, false] {
                        s.step_frame(forward, cx);
                    }
                });
            });
            win.run_until_parked();
            assert_eq!(state(win), ("3 / …".into(), false));
            win.simulate_keystrokes(", , ,");
            win.run_until_parked();
            assert_eq!(state(win), ("6 / 6".into(), false));
            win.simulate_keystrokes(".");
            win.run_until_parked();
            assert_eq!(state(win), ("1 / 6".into(), false));
        }
    }
}

proptest! {
    #[test]
    fn pending_manual_steps_wrap_only_at_the_real_end(
        steps in proptest::collection::vec(any::<bool>(), 1..50),
    ) {
        let file = sparse_webp();
        let image = load_image(file.path()).unwrap();
        let animation = image.animation.unwrap();
        let mut playback = Playback::start(animation.summary, false);
        let mut expected = 0i32;
        for forward in steps {
            playback.step(forward);
            expected += if forward {1} else {-1};
        }
        let (selected, _) = animation.frame(playback.target(), Arc::default()).unwrap();
        playback.show(&selected);
        prop_assert_eq!(playback.displayed(), expected.rem_euclid(6) as usize);
        prop_assert!(!playback.pending());
        prop_assert!(!playback.playing());
    }
}
