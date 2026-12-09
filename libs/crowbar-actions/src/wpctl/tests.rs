// SPDX-License-Identifier: MIT
use super::*;

fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn the_program_has_one_name_and_its_path_ends_in_it() {
    assert_eq!(PROGRAM, "wpctl");
    assert_eq!(PROGRAM_PATH, "/usr/bin/wpctl");
    assert_eq!(std::path::Path::new(PROGRAM_PATH).file_name(), Some(PROGRAM.as_ref()));
}

#[test]
fn a_node_is_named_by_its_id_or_by_wireplumbers_word_for_the_default() {
    assert_eq!(Node::DefaultSink.to_string(), "@DEFAULT_AUDIO_SINK@");
    assert_eq!(Node::DefaultSource.to_string(), "@DEFAULT_AUDIO_SOURCE@");
    assert_eq!(Node::Id(0).to_string(), "0");
    assert_eq!(Node::Id(82).to_string(), "82");
    assert_eq!(Node::Id(u32::MAX).to_string(), "4294967295");
}

#[test]
fn each_command_has_its_arguments() {
    assert_eq!(status_args(), args(&["status"]));
    assert_eq!(
        get_volume_args(Node::DefaultSink),
        args(&["get-volume", "@DEFAULT_AUDIO_SINK@"])
    );
    assert_eq!(
        get_volume_args(Node::DefaultSource),
        args(&["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
    );
    assert_eq!(get_volume_args(Node::Id(61)), args(&["get-volume", "61"]));
    assert_eq!(
        set_volume_args(Node::DefaultSink, 0.85, 1.0),
        args(&["set-volume", "@DEFAULT_AUDIO_SINK@", "0.85"])
    );
    assert_eq!(
        set_volume_args(Node::Id(61), 1.25, 1.5),
        args(&["set-volume", "61", "1.25"])
    );
    assert_eq!(set_mute_args(Node::Id(82), true), args(&["set-mute", "82", "1"]));
    assert_eq!(set_mute_args(Node::Id(113), false), args(&["set-mute", "113", "0"]));
    assert_eq!(
        set_mute_args(Node::DefaultSource, true),
        args(&["set-mute", "@DEFAULT_AUDIO_SOURCE@", "1"])
    );
    assert_eq!(
        toggle_mute_args(Node::DefaultSink),
        args(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
    );
    assert_eq!(
        toggle_mute_args(Node::DefaultSource),
        args(&["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
    );
    assert_eq!(set_default_args(82), args(&["set-default", "82"]));
}

#[test]
fn a_volume_is_written_with_two_decimals_under_the_ceiling_it_is_given() {
    for (level, under_one, under_one_and_a_half) in [
        (0.0, "0.00", "0.00"),
        (-0.0, "-0.00", "-0.00"),
        (0.004, "0.00", "0.00"),
        (0.006, "0.01", "0.01"),
        (0.65, "0.65", "0.65"),
        (1.0, "1.00", "1.00"),
        (1.004, "1.00", "1.00"),
        (1.25, "1.00", "1.25"),
        (1.5, "1.00", "1.50"),
        (2.5, "1.00", "1.50"),
        (f32::MAX, "1.00", "1.50"),
        (-0.2, "0.00", "0.00"),
        (f32::MIN, "0.00", "0.00"),
        (f32::INFINITY, "0.00", "0.00"),
        (f32::NEG_INFINITY, "0.00", "0.00"),
        (f32::NAN, "0.00", "0.00"),
    ] {
        assert_eq!(format_volume(level, 1.0), under_one, "{level}");
        assert_eq!(format_volume(level, 1.5), under_one_and_a_half, "{level}");
        assert_eq!(set_volume_args(Node::Id(7), level, 1.0)[2], under_one, "{level}");
    }
    assert_eq!(clamp_level(0.4, 1.5), 0.4);
    assert_eq!(clamp_level(9.0, 1.5), 1.5);
    assert_eq!(clamp_level(f32::NAN, 1.5), 0.0);
}

#[test]
fn a_level_is_a_whole_percent_under_the_ceiling_it_is_given() {
    for (level, percent) in [
        (0.0, 0),
        (0.004, 0),
        (0.006, 1),
        (0.65, 65),
        (1.0, 100),
        (1.5, 150),
        (2.75, 150),
        (f32::INFINITY, 150),
        (-0.3, 0),
        (f32::NAN, 0),
    ] {
        assert_eq!(level_percent(level, 150.0), percent, "{level}");
    }
    assert_eq!(level_percent(1.5, 100.0), 100);
}

#[test]
fn what_get_volume_prints_is_read_as_a_level_and_whether_the_node_is_muted() {
    for (printed, level, muted) in [
        ("Volume: 0.65\n", 0.65, false),
        ("Volume: 0.40 [MUTED]\n", 0.40, true),
        ("  Volume: 1.00  \n", 1.0, false),
        ("Volume:0.30", 0.30, false),
        ("Volume: 2.75", 2.75, false),
        ("Volume: 1e0", 1.0, false),
        ("Volume: +0.25", 0.25, false),
        ("Volume: -0.0", -0.0, false),
        ("Volume: 0.5 MUTED", 0.5, false),
        ("Volume: 0.5 [MUTED] extra", 0.5, true),
        ("Volume: 0.5\nVolume: 0.9 [MUTED]", 0.5, true),
    ] {
        assert_eq!(read_volume(printed), Some(Volume { level, muted }), "{printed:?}");
    }
    for printed in [
        "Volume: 0.30[MUTED]",
        "Volume: -0.1",
        "Volume: NaN",
        "Volume: inf",
        "Volume: abc",
        "Volume:",
        "Volume: [MUTED]",
        "volume: 0.5",
        "Level: 0.5",
        "bad",
        "",
    ] {
        assert_eq!(read_volume(printed), None, "{printed:?}");
    }
}
