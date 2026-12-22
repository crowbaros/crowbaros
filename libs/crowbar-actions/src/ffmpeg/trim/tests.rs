// SPDX-License-Identifier: MIT
use super::*;
use proptest::prelude::*;
use serde_json::{Value, json};

fn info(video: Value, more: &[Value], start: &str) -> Info {
    let mut streams = vec![video];
    streams.extend_from_slice(more);
    let data = json!({
        "streams": streams,
        "format": {"format_name": "mov,mp4", "duration": "30", "start_time": start},
    });
    Info::parse(data.to_string().as_bytes()).unwrap()
}

fn recorded() -> Value {
    json!({
        "index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080, "pix_fmt": "yuv420p",
        "has_b_frames": 0, "time_base": "1/15360", "avg_frame_rate": "60/1",
    })
}

fn sound(index: u32, language: &str) -> Value {
    json!({
        "index": index, "codec_type": "audio", "codec_name": "aac", "channels": 2, "time_base": "1/48000", "sample_fmt": "fltp",
        "tags": {"language": language}, "disposition": {"default": u8::from(index == 1)},
    })
}

fn words(args: &[OsString]) -> Vec<&str> {
    args.iter().map(|arg| arg.to_str().unwrap()).collect()
}

fn after<'a>(args: &'a [OsString], option: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == option)?;
    args.get(at + 1)?.to_str()
}

const KEPT: Kept = Kept {
    start: 2_416_667,
    end: 8_733_333,
};
const CUT: Cut = Cut {
    first: Frame {
        before: 2_400_000,
        start: KEPT.start,
        end: 2_433_333,
        key: false,
        enter: 2_000_000,
    },
    last: Frame {
        before: 8_700_000,
        start: 8_716_667,
        end: KEPT.end,
        key: false,
        enter: 8_000_000,
    },
};
const KEY: Frame = Frame {
    before: 3_983_333,
    start: 4_000_000,
    end: 4_016_667,
    key: true,
    enter: 4_000_000,
};

proptest! {
    #[test]
    fn the_frames_read_follow_each_other_from_a_key_frame_and_none_is_one_the_file_hides(
        lasts in proptest::collection::vec((1_000..90_000_u64, any::<bool>(), any::<bool>()), 1..60),
        order in any::<u64>(), to in 0..2_000_000_u64, from in prop_oneof![Just(0_u64), Just(1)], origin in prop_oneof![Just(0_i64), 1..5_000_000_i64],
    ) {
        let start = seconds(origin);
        let info = info(recorded(), &[], &start);
        let mut at = 0;
        let mut lines = Vec::new();
        let mut shown = Vec::new();
        for &(lasts, key, hidden) in &lasts {
            let flags = format!("{}{}_", if key { "K" } else { "_" }, if hidden { "D" } else { "_" });
            lines.push(format!("{},{},{flags}", seconds(origin + at as i64), seconds(lasts as i64)));
            shown.push((at, key, hidden));
            at += lasts;
        }
        let turn = order as usize % lines.len();
        lines.rotate_left(turn);
        lines.push("N/A,N/A,K__".into());
        let frames = info.frames((lines.join("\n") + "\n").as_bytes(), from, to, Listing::Packets);
        let expected: Vec<_> = shown
            .iter()
            .skip_while(|frame| from > 0 && !frame.1)
            .filter(|frame| !frame.2)
            .take_while(|frame| frame.0 <= to)
            .map(|frame| (frame.0, frame.1))
            .collect();
        prop_assert_eq!(frames.iter().map(|frame| (frame.start, frame.key)).collect::<Vec<_>>(), expected);
        for pair in frames.windows(2) {
            prop_assert_eq!((pair[0].end, pair[1].before), (pair[1].start, pair[0].start));
        }
        prop_assert!(frames.iter().all(|frame| frame.end > frame.start));
        for (n, frame) in frames.iter().enumerate() {
            let key = frames[..=n].iter().rev().find(|frame| frame.key).map_or(0, |key| key.start);
            prop_assert_eq!(frame.enter, key);
        }
    }

    #[test]
    fn the_last_whole_report_counts(times in proptest::collection::vec(0..u64::from(u32::MAX), 1..5), cut in 0..80_usize) {
        let report: String = times.iter().map(|time| format!("frame=1\nout_time_us={time}\nprogress=continue\n")).collect();
        let short = &report[..report.len().saturating_sub(cut)];
        let expected = times.iter().rev().find(|time| short.rfind('\n').is_some_and(|end| short[..end].contains(&format!("out_time_us={time}\n")) || short[..end].ends_with(&format!("out_time_us={time}"))));
        prop_assert_eq!(written(short), expected.copied());
    }
}

#[test]
fn a_report_before_the_first_frame_says_nothing() {
    for report in ["", "out_time_us=5", "out_time_us=N/A\nprogress=continue\n", "frame=0\n"] {
        assert_eq!(written(report), None, "{report:?}");
    }
}

#[test]
fn only_what_the_recorder_could_have_written_is_joined() {
    assert!(info(recorded(), &[sound(1, "und")], "0").joins());
    for (field, value) in [
        ("codec_name", json!("hevc")),
        ("pix_fmt", json!("yuv420p10le")),
        ("pix_fmt", json!("yuvj420p")),
        ("has_b_frames", json!(2)),
        ("index", json!(3)),
        ("time_base", json!("1001/30000")),
        ("side_data_list", json!([{"rotation": 90}])),
    ] {
        let mut video = recorded();
        video[field] = value;
        assert!(!info(video, &[], "0").joins(), "{field}");
    }
    assert!(!info(recorded(), &[], "0.5").joins());
}

#[test]
fn a_writer_reads_the_open_file_alone_and_writes_only_to_its_output() {
    let info = info(recorded(), &[sound(1, "eng"), sound(2, "deu;x=1")], "0");
    let head = Cut {
        last: Frame {
            start: KEY.before,
            end: KEY.start,
            ..KEY
        },
        ..CUT
    };
    let whole = info.encode_args(CUT, 4, "progress").unwrap();
    let join = info.join_args(CUT, "list.txt", "progress");
    let start = info.head_args(head, "veryfast", 4).unwrap();
    for args in [&whole, &join, &start] {
        let words = words(args);
        assert_eq!(words.last(), Some(&"file:/proc/self/fd/1"));
        assert!(words.contains(&"-nostdin"));
        let inputs: Vec<_> = words
            .windows(2)
            .filter(|pair| pair[0] == "-i")
            .map(|pair| pair[1])
            .collect();
        assert!(
            inputs
                .iter()
                .all(|input| ["/proc/self/fd/0", "list.txt"].contains(input)),
            "{inputs:?}"
        );
        assert_eq!(
            words.iter().filter(|word| **word == "-protocol_whitelist").count(),
            inputs.len()
        );
        assert_eq!(
            words.iter().filter(|word| **word == "-format_whitelist").count(),
            inputs.len()
        );
    }
    for args in [&whole, &join] {
        assert_eq!(after(args, "-map_metadata"), Some("-1"));
        assert_eq!(after(args, "-map_chapters"), Some("-1"));
        assert_eq!(after(args, "-metadata:s:a:0"), Some("language=eng"));
        assert_eq!(
            after(args, "-metadata:s:a:1"),
            None,
            "a tag that is no language is left out"
        );
        assert_eq!(after(args, "-disposition:a:0"), Some("default"));
        assert_eq!(after(args, "-disposition:a:1"), Some("0"));
    }
    assert_eq!(after(&join, "-c:v"), Some("copy"));
    assert_eq!(after(&whole, "-c:v"), Some("libx264"));
    assert_eq!(
        Info::join_list(CUT, KEY, "head.mp4"),
        "ffconcat version 1.0\nfile 'head.mp4'\nduration 1.583833\nfile '/proc/self/fd/0'\ninpoint 4.000500\noutpoint 8.732833\n"
    );
}

#[test]
fn deep_color_and_large_pictures_choose_their_encoder() {
    for (format, encoder) in [
        ("yuv420p", "libx264"),
        ("nv12", "libx264"),
        ("yuvj422p", "libx264"),
        ("yuv420p10le", "libx265"),
        ("p010le", "libx265"),
        ("gbrp12be", "libx265"),
    ] {
        let mut video = recorded();
        video["pix_fmt"] = json!(format);
        let args = info(video, &[], "0").encode_args(CUT, 4, "progress").unwrap();
        assert_eq!(after(&args, "-c:v"), Some(encoder), "{format}");
    }
    let mut video = recorded();
    assert_eq!(
        after(
            &info(video.clone(), &[], "0").encode_args(CUT, 4, "p").unwrap(),
            "-preset"
        ),
        Some("veryfast")
    );
    video["width"] = json!(3840);
    video["height"] = json!(2160);
    assert_eq!(
        after(&info(video, &[], "0").encode_args(CUT, 4, "p").unwrap(), "-preset"),
        Some("ultrafast")
    );
}

#[test]
fn times_count_from_where_the_file_begins() {
    let args = info(recorded(), &[sound(1, "eng")], "1.5")
        .encode_args(CUT, 4, "progress")
        .unwrap();
    let graph = after(&args, "-filter_complex").unwrap();
    assert!(graph.starts_with("[0:0]trim=start=3.916167:end=10.232833,"), "{graph}");
    assert!(
        graph.contains("[0:1]atrim=start=3.916667:end=10.233333,asetpts=PTS-(3.916667)/TB"),
        "{graph}"
    );
    assert_eq!(
        after(&args, "-ss"),
        Some("1.000000"),
        "a seek counts from the start by itself"
    );
}

#[test]
fn work_and_size_are_bounded_by_what_the_file_holds_and_not_by_what_it_says() {
    let day = 86_400_000_000;
    assert!(writing(day, 100 << 10).cpu_seconds < 6_000);
    assert!(most_bytes(100 << 10) < 300 << 20);
    let hour_of_4k = writing(3_600_000_000, 1 << 30);
    assert!(hour_of_4k.cpu_seconds > 3_600 * 200, "ordinary work is not cut short");
    const { assert!(CHECKING.cpu_seconds > crate::ffmpeg::READING.cpu_seconds * 10) };
    let args = info(recorded(), &[sound(1, "und")], "0")
        .encode_args(CUT, 4, "p")
        .unwrap();
    assert!(
        after(&args, "-filter_complex")
            .unwrap()
            .contains("apad=whole_dur=1.000000")
    );
}

proptest! {
    #[test]
    fn a_margin_never_reaches_the_frame_before(earlier in 0..1_000_000_u64, gap in 1..50_000_u64) {
        let later = earlier + gap;
        let between = between(earlier, later);
        prop_assert!(between > earlier && between <= later);
        prop_assert!(later - between <= HAIR);
    }
}

#[test]
fn sound_that_nothing_decodes_is_left_out_and_the_rest_keeps_its_place() {
    let mut spatial = sound(1, "und");
    spatial.as_object_mut().unwrap().remove("sample_fmt");
    let both = info(recorded(), &[spatial.clone(), sound(2, "eng")], "0");
    assert_eq!((both.audio_tracks().count(), both.kept_sound().count()), (2, 1));
    let args = both.encode_args(CUT, 4, "p").unwrap();
    let graph = after(&args, "-filter_complex").unwrap();
    assert!(graph.contains("[0:2]atrim") && !graph.contains("[0:1]atrim"), "{graph}");
    assert_eq!(after(&args, "-metadata:s:a:0"), Some("language=eng"));
    let none = info(recorded(), &[spatial], "0");
    assert!(
        !after(&none.encode_args(CUT, 4, "p").unwrap(), "-filter_complex")
            .unwrap()
            .contains("atrim")
    );
    assert!(!words(&none.join_args(CUT, "list.txt", "p")).contains(&"-filter_complex"));
}

#[test]
fn a_list_with_a_frame_that_has_no_time_is_known() {
    assert!(lacks_times(b"N/A,0.033,K__\n") && lacks_times(b"0.1,0.033,K__\nN/A,0.033,___\n"));
    assert!(!lacks_times(b"0.1,N/A,K__\n0.2,N/A,___\n") && !lacks_times(b""));
    let info = info(recorded(), &[], "1.5");
    let frames = info.frames(
        b"1,1.500000\n0,1.533000\n0,N/A\n0,1.600000\n",
        5,
        1_000_000,
        Listing::Decoded,
    );
    assert_eq!(
        frames.iter().map(|frame| (frame.start, frame.key)).collect::<Vec<_>>(),
        [(0, true), (33_000, false), (49_667, false), (100_000, false)]
    );
}

#[test]
fn parameter_sets_are_told_apart_only_by_a_whole_hash() {
    let hash = "ab".repeat(32);
    assert_eq!(parameter_sets(format!("SHA256:{hash}\n").as_bytes()), Some(hash));
    for printed in ["", "N/A\n", "SHA256:abcd\n", "CRC32:12345678\n"] {
        assert_eq!(parameter_sets(printed.as_bytes()), None);
    }
}

#[test]
fn a_still_picture_or_a_video_of_no_length_is_not_offered() {
    assert!(info(recorded(), &[], "0").can_trim());
    let song = Info::parse(
        br#"{"streams":[{"index":0,"codec_type":"audio"}],"format":{"format_name":"mp3","duration":"30"}}"#,
    )
    .unwrap();
    let endless = Info::parse(
        br#"{"streams":[{"index":0,"codec_type":"video","width":4,"height":4}],"format":{"format_name":"matroska"}}"#,
    )
    .unwrap();
    assert!(!song.can_trim() && !endless.can_trim());
    for (frames, offered) in [(0, true), (2, false)] {
        let data = json!({
            "streams": [{"index": 0, "codec_type": "video", "width": 4, "height": 4, "has_b_frames": frames}],
            "format": {"format_name": "avi", "duration": "30"},
        });
        let old = Info::parse(data.to_string().as_bytes()).unwrap();
        assert_eq!((old.can_trim(), old.hides_its_times()), (offered, !offered));
    }
}
