use super::StatusList::{Devices, Filters, Sinks, Sources, Streams};
use super::StatusTree::{Audio, Settings, Video};
use super::*;

fn shape(text: &str) -> Vec<(StatusTree, Option<StatusList>, usize)> {
    read(text)
        .into_iter()
        .map(|section| (section.tree, section.list, section.rows.len()))
        .collect()
}

fn rows_of(text: &str, tree: StatusTree, list: StatusList) -> Vec<StatusRow<'_>> {
    read(text)
        .into_iter()
        .filter(|section| section.tree == tree && section.list == Some(list))
        .flat_map(|section| section.rows)
        .collect()
}

fn row(is_default: bool, id: u32, name: &str, level: f32, muted: bool) -> StatusRow<'_> {
    StatusRow {
        is_default,
        id: Some(id),
        name,
        volume: Some(StatusVolume {
            level: Some(level),
            muted,
        }),
    }
}

fn row_without_volume(is_default: bool, id: u32, name: &str) -> StatusRow<'_> {
    StatusRow {
        is_default,
        id: Some(id),
        name,
        volume: None,
    }
}

#[test]
fn every_heading_and_label_opens_a_section_and_the_lines_before_the_first_heading_are_left_out() {
    let text = include_str!("samples/full-status.txt");
    assert_eq!(
        shape(text),
        [
            (Audio, None, 0),
            (Audio, Some(Devices), 2),
            (Audio, Some(Sinks), 2),
            (Audio, Some(Sources), 2),
            (Audio, Some(Filters), 0),
            (Audio, Some(Streams), 3),
            (Video, None, 0),
            (Video, Some(Devices), 1),
            (Video, Some(Sinks), 0),
            (Video, Some(Sources), 1),
            (Video, Some(Filters), 0),
            (Video, Some(Streams), 0),
            (Settings, None, 2),
        ]
    );
    assert_eq!(
        rows_of(text, Audio, Sinks),
        [
            row(false, 57, "Built-in Audio Analog Stereo", 0.40, false),
            row(true, 61, "USB Headset Analog Stereo", 0.75, false),
        ]
    );
    assert_eq!(
        rows_of(text, Audio, Sources),
        [
            row(true, 58, "Built-in Audio Analog Stereo", 1.0, false),
            row(false, 62, "USB Headset Mono", 0.50, true),
        ]
    );
    assert_eq!(
        rows_of(text, Video, Sources),
        [row_without_volume(true, 63, "Integrated Camera (V4L2)")]
    );
    assert_eq!(shape(include_str!("samples/no-audio-heading.txt")), []);
    assert_eq!(shape(""), []);
}

#[test]
fn sections_come_in_the_order_of_the_text_and_a_repeated_heading_opens_a_section_with_no_list() {
    assert_eq!(
        shape(include_str!("samples/sources-before-sinks.txt")),
        [
            (Audio, None, 0),
            (Audio, Some(Streams), 1),
            (Audio, Some(Sources), 1),
            (Audio, Some(Devices), 1),
            (Audio, Some(Sinks), 1),
        ]
    );
    assert_eq!(
        shape(include_str!("samples/video-before-audio.txt")),
        [
            (Video, None, 0),
            (Video, Some(Devices), 1),
            (Video, Some(Sources), 1),
            (Audio, None, 0),
            (Audio, Some(Sinks), 1),
            (Audio, Some(Sources), 1),
        ]
    );
    let twice = read(include_str!("samples/audio-heading-twice.txt"));
    assert_eq!(
        twice
            .iter()
            .map(|section| (section.tree, section.list, section.rows.len()))
            .collect::<Vec<_>>(),
        [
            (Audio, None, 0),
            (Audio, Some(Sinks), 0),
            (Audio, None, 1),
            (Audio, Some(Sources), 1),
        ]
    );
    assert_eq!(
        twice[2].rows,
        [row(true, 57, "Built-in Audio Analog Stereo", 0.40, false)]
    );
}

#[test]
fn a_name_keeps_its_brackets_and_dots_and_ends_at_the_last_volume() {
    let text = include_str!("samples/names-with-brackets-and-dots.txt");
    assert_eq!(
        rows_of(text, Audio, Sinks),
        [
            row(false, 57, "Monitor 2.1 [HDMI] (ver. 3)", 0.40, false),
            row(true, 61, "USB Audio 2.0 [Rev. B] Analog Stereo", 0.70, false),
        ]
    );
    assert_eq!(
        rows_of(text, Audio, Sources),
        [row(true, 58, "Mic [vol: boosted] Front", 1.0, false)]
    );
    assert_eq!(
        rows_of(include_str!("samples/trailing-whitespace.txt"), Audio, Sinks),
        [
            row(true, 57, "Built-in Audio Analog Stereo", 0.40, false),
            row(false, 61, "USB Headset Analog Stereo", 0.75, true),
        ]
    );
}

#[test]
fn a_row_is_kept_with_what_could_be_read_of_its_id_and_volume() {
    assert_eq!(
        rows_of(include_str!("samples/row-without-volume.txt"), Audio, Sinks),
        [
            row_without_volume(true, 57, "Built-in Audio Analog Stereo"),
            row(false, 61, "USB Headset Analog Stereo", 0.75, false),
        ]
    );
    assert_eq!(
        rows_of(include_str!("samples/id-not-a-number.txt"), Audio, Sinks),
        [
            StatusRow {
                is_default: true,
                id: None,
                name: "USB Headset Analog Stereo",
                volume: Some(StatusVolume {
                    level: Some(0.75),
                    muted: false,
                }),
            },
            row(false, 57, "Built-in Audio Analog Stereo", 0.40, false),
        ]
    );
    assert_eq!(
        rows_of(include_str!("samples/volumes-out-of-range.txt"), Audio, Sinks),
        [
            row(false, 57, "Built-in Audio Analog Stereo", 2.0, false),
            StatusRow {
                is_default: true,
                id: Some(61),
                name: "USB Headset Analog Stereo",
                volume: Some(StatusVolume {
                    level: None,
                    muted: false,
                }),
            },
            row(false, 64, "Line Out", -0.10, false),
            row(false, 65, "Front Panel", f32::INFINITY, false),
        ]
    );
    assert_eq!(
        rows_of(include_str!("samples/truncated-in-a-name.txt"), Audio, Sinks),
        [
            row(false, 57, "Built-in Audio Analog Stereo", 0.40, false),
            row_without_volume(true, 61, "USB Headset Ana"),
        ]
    );
    assert_eq!(
        rows_of(include_str!("samples/truncated-in-a-volume.txt"), Audio, Sinks),
        [
            row(false, 57, "Built-in Audio Analog Stereo", 0.40, false),
            StatusRow {
                is_default: true,
                id: Some(61),
                name: "USB Headset Analog Stereo",
                volume: Some(StatusVolume {
                    level: None,
                    muted: false,
                }),
            },
        ]
    );
}
