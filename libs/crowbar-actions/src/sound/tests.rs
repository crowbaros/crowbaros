// SPDX-License-Identifier: MIT
use super::*;
use crate::ErrorKind;

macro_rules! sample {
    ($name:literal) => {
        include_str!(concat!("../wpctl/status/samples/", $name, ".txt"))
    };
}

fn endpoint(id: u32, name: &str, volume_percent: u32, muted: bool, is_default: bool) -> AudioEndpoint {
    AudioEndpoint {
        id,
        name: name.into(),
        volume_percent,
        muted,
        is_default,
    }
}

#[test]
fn only_audio_outputs_and_inputs_with_readable_volumes_and_ids_are_listed() {
    let built_in = "Built-in Audio Analog Stereo";
    let headset = "USB Headset Analog Stereo";
    let cases = [
        (
            sample!("two-sinks-two-sources"),
            vec![
                endpoint(
                    74,
                    "HD Audio HDMI / DisplayPort 1 Output [DELL U4025QW] (Stereo)",
                    40,
                    false,
                    false,
                ),
                endpoint(82, "HD Audio Speaker", 55, true, true),
            ],
            vec![
                endpoint(59, "HD Audio Microphones", 100, false, false),
                endpoint(113, "C922 Pro Stream Webcam Analog Stereo", 42, false, true),
            ],
        ),
        (
            sample!("full-status"),
            vec![
                endpoint(57, built_in, 40, false, false),
                endpoint(61, headset, 75, false, true),
            ],
            vec![
                endpoint(58, built_in, 100, false, true),
                endpoint(62, "USB Headset Mono", 50, true, false),
            ],
        ),
        (
            sample!("no-default"),
            vec![
                endpoint(57, built_in, 40, false, false),
                endpoint(61, headset, 75, false, false),
            ],
            vec![endpoint(58, built_in, 100, false, false)],
        ),
        (
            sample!("muted-rows"),
            vec![endpoint(57, built_in, 0, true, true)],
            vec![endpoint(58, built_in, 85, true, true)],
        ),
        (
            sample!("row-without-volume"),
            vec![endpoint(61, headset, 75, false, false)],
            vec![],
        ),
        (
            sample!("names-with-brackets-and-dots"),
            vec![
                endpoint(57, "Monitor 2.1 [HDMI] (ver. 3)", 40, false, false),
                endpoint(61, "USB Audio 2.0 [Rev. B] Analog Stereo", 70, false, true),
            ],
            vec![endpoint(58, "Mic [vol: boosted] Front", 100, false, true)],
        ),
        (
            sample!("trailing-whitespace"),
            vec![
                endpoint(57, built_in, 40, false, true),
                endpoint(61, headset, 75, true, false),
            ],
            vec![endpoint(58, built_in, 100, false, true)],
        ),
        (
            sample!("volumes-out-of-range"),
            vec![endpoint(57, built_in, 150, false, false)],
            vec![],
        ),
        (
            sample!("audio-heading-twice"),
            vec![],
            vec![endpoint(58, built_in, 100, false, true)],
        ),
    ];
    for (raw, outputs, inputs) in cases {
        assert_eq!(parse_status(raw).unwrap(), SoundSnapshot { outputs, inputs }, "{raw}");
    }
    for raw in [sample!("dummy-output"), sample!("sinks-only")] {
        let state = parse_status(raw).unwrap();
        assert_eq!(state.outputs, [endpoint(32, "Dummy Output", 100, false, true)]);
        assert!(state.inputs.is_empty());
    }
    for raw in [sample!("sources-before-sinks"), sample!("video-before-audio")] {
        let state = parse_status(raw).unwrap();
        assert_eq!(state.outputs, [endpoint(57, built_in, 40, false, true)]);
        assert_eq!(state.inputs, [endpoint(58, built_in, 100, false, true)]);
    }
    for raw in [
        sample!("truncated-in-a-name"),
        sample!("truncated-in-a-volume"),
        sample!("id-not-a-number"),
    ] {
        let state = parse_status(raw).unwrap();
        assert_eq!(state.outputs, [endpoint(57, built_in, 40, false, false)]);
        assert!(state.inputs.is_empty());
    }
    for raw in [
        sample!("empty-sections"),
        sample!("sinks-under-video"),
        sample!("no-audio-heading"),
    ] {
        assert_eq!(parse_status(raw).unwrap(), SoundSnapshot::default());
    }
}

#[test]
fn a_missing_service_is_distinct_from_a_graph_without_devices() {
    for raw in ["", "Could not connect to PipeWire", "Audio service unavailable"] {
        assert_eq!(parse_status(raw).unwrap_err().kind, ErrorKind::Unavailable);
    }
    assert_eq!(
        status_not_run(&std::io::ErrorKind::NotFound.into()),
        ActionError::unavailable("WirePlumber (`wpctl`) is not installed.")
    );
    assert_eq!(
        status_not_run(&std::io::ErrorKind::PermissionDenied.into()),
        ActionError::unavailable("Could not run `wpctl`: permission denied")
    );
}

#[test]
fn every_volume_below_the_highest_is_written_in_hundredths_only_when_it_changes_and_the_readback_wins() {
    let mut graph = parse_status(sample!("dummy-output")).unwrap();
    let target = Target::new(EndpointKind::Output, &graph.outputs[0]);
    for before in 0..=150 {
        graph.outputs[0].volume_percent = before;
        for percent in 0..=150 {
            let change = Change::Volume { percent };
            let args = SoundSetArgs {
                target: target.clone(),
                change,
            };
            let mut writes = 0;
            let mut reads = 0;
            let result = set_with(
                &args,
                || {
                    reads += 1;
                    let mut latest = graph.clone();
                    if reads == 2 {
                        latest.outputs[0].volume_percent = percent;
                        latest.outputs[0].muted = true;
                    }
                    Ok(latest)
                },
                |id, op| {
                    writes += 1;
                    assert_eq!(op, change);
                    assert_eq!(id, 32);
                    let level = format!("{}.{:02}", percent / 100, percent % 100);
                    assert_eq!(change_args(id, op), ["set-volume", "32", &level]);
                    Ok(())
                },
            )
            .unwrap();
            let written = before != percent || percent == MAX_VOLUME_PERCENT;
            assert_eq!(writes, usize::from(written));
            assert_eq!(reads, 1 + writes);
            assert_eq!(result.outputs[0].volume_percent, percent);
            assert_eq!(result.outputs[0].muted, written);
        }
    }
}

#[test]
fn invalid_percentages_and_empty_names_are_refused_before_inspecting_devices() {
    let mut args = SoundSetArgs {
        target: Target {
            kind: EndpointKind::Input,
            id: 42,
            name: "Mic".into(),
        },
        change: Change::Volume { percent: 151 },
    };
    let refused = |args: &SoundSetArgs| set_with(args, || panic!("read"), |_, _| panic!("write")).unwrap_err();
    for percent in [151, 255, 1000, u32::MAX] {
        args.change = Change::Volume { percent };
        let error = refused(&args);
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(error.message.contains("0 to 150"));
    }
    args.target.name = " ".into();
    args.change = Change::Default {};
    assert_eq!(refused(&args).kind, ErrorKind::InvalidInput);
}

#[test]
fn no_change_or_stale_identity_never_writes_to_a_device() {
    let state = parse_status(sample!("full-status")).unwrap();
    for kind in [EndpointKind::Input, EndpointKind::Output] {
        let endpoint = kind.endpoints(&state).iter().find(|e| e.is_default).unwrap();
        let target = Target::new(kind, endpoint);
        for change in [
            Change::Default {},
            Change::Mute { muted: endpoint.muted },
            Change::Volume {
                percent: endpoint.volume_percent,
            },
        ] {
            let args = SoundSetArgs {
                target: target.clone(),
                change,
            };
            let checked = |graph: SoundSnapshot| set_with(&args, || Ok(graph.clone()), |_, _| panic!("write"));
            assert_eq!(checked(state.clone()).unwrap(), state);
            let mut wrong_kind = SoundSnapshot::default();
            match kind {
                EndpointKind::Input => wrong_kind.outputs.push(endpoint.clone()),
                EndpointKind::Output => wrong_kind.inputs.push(endpoint.clone()),
            }
            let mut duplicate = state.clone();
            duplicate.inputs.push(endpoint.clone());
            for graph in [SoundSnapshot::default(), wrong_kind, duplicate] {
                let error = checked(graph).unwrap_err();
                assert_eq!(error.kind, ErrorKind::Conflict);
            }
        }
    }
}

#[test]
fn a_lost_device_or_a_failed_write_is_never_reported_as_success_or_retried() {
    let graph = parse_status(sample!("dummy-output")).unwrap();
    let args = SoundSetArgs {
        target: Target::new(EndpointKind::Output, &graph.outputs[0]),
        change: Change::Mute { muted: true },
    };
    let mut reads = [graph.clone(), SoundSnapshot::default()].into_iter();
    let error = set_with(&args, || Ok(reads.next().unwrap()), |_, _| Ok(())).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    let failed = ActionError::io("Could not mute.");
    let mut once = Some(graph);
    assert_eq!(
        set_with(&args, || Ok(once.take().unwrap()), |_, _| Err(failed.clone())),
        Err(failed)
    );
}

fn listing(default: u32, volume: u32) -> SoundSnapshot {
    SoundSnapshot {
        outputs: vec![
            endpoint(32, "Speakers", volume, false, default == 32),
            endpoint(45, "HDMI", 40, false, default == 45),
        ],
        inputs: Vec::new(),
    }
}

fn hdmi(change: Change) -> SoundSetArgs {
    SoundSetArgs {
        target: Target {
            kind: EndpointKind::Output,
            id: 45,
            name: "HDMI".into(),
        },
        change,
    }
}

#[test]
fn a_new_default_succeeds_only_once_it_is_the_default() {
    for (follows, succeeds) in [(1, true), (4, true), (u32::MAX, false)] {
        let mut reads = 0;
        let mut writes = 0;
        let result = set_with(
            &hdmi(Change::Default {}),
            || {
                reads += 1;
                Ok(listing(if reads > follows { 45 } else { 32 }, 40))
            },
            |_, _| {
                writes += 1;
                Ok(())
            },
        );
        assert_eq!(writes, 1);
        match result {
            Ok(updated) => assert!(succeeds && updated.outputs[1].is_default, "{follows}"),
            Err(error) => assert!(!succeeds && error.kind == ErrorKind::Conflict, "{follows} {error:?}"),
        }
    }
}

#[test]
fn the_highest_volume_is_written_even_if_the_device_already_reads_as_that_high() {
    let mut args = hdmi(Change::Volume {
        percent: MAX_VOLUME_PERCENT,
    });
    args.target.id = 32;
    args.target.name = "Speakers".into();
    let mut written = None;
    set_with(
        &args,
        || Ok(listing(32, MAX_VOLUME_PERCENT)),
        |id, change| {
            written = Some((id, change));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(written, Some((32, args.change)));
}
