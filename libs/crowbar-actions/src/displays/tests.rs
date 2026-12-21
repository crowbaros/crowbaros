// SPDX-License-Identifier: MIT
use super::*;
use crate::fulcrum::SocketFulcrumBridge;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

macro_rules! contract {
    ($message:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/settings-bridge/",
            $message,
            ".json"
        )))
        .unwrap()
    };
}

fn socket_path(label: &str) -> PathBuf {
    PathBuf::from("/tmp").join(format!("cb-act-displays-{}-{label}.sock", std::process::id()))
}

fn mode(width: i32, height: i32, refresh: i32) -> DisplayMode {
    DisplayMode { width, height, refresh }
}

#[test]
fn display_client_speaks_fulcrums_settings_bridge_contract() {
    let path = socket_path("contract");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();

    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in [
            contract!("outputs.reply"),
            contract!("configure_output.reply"),
            contract!("trial_output.reply"),
            contract!("confirm_output.reply"),
            contract!("trial_output.reply"),
            contract!("revert_output.reply"),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            seen.push(serde_json::from_str::<Value>(line.trim_end()).unwrap());
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
        seen
    });

    let bridge = SocketFulcrumBridge::at(&path);
    let outputs = fetch_outputs(&bridge).unwrap();
    assert_eq!(
        outputs,
        [
            OutputInfo {
                name: "DP-1".into(),
                identity: "CRB Studio 27 SN0042".into(),
                width: 2560,
                height: 1440,
                refresh: 60000,
                x: 0,
                y: 0,
                scale: 120,
                modes: vec![mode(2560, 1440, 60000), mode(1920, 1080, 59951)],
            },
            OutputInfo {
                name: "HDMI-A-1".into(),
                identity: "HDMI-A-1".into(),
                width: 1920,
                height: 1080,
                refresh: 60000,
                x: 2560,
                y: 0,
                scale: 120,
                modes: vec![mode(1920, 1080, 60000)],
            },
        ]
    );

    let drafts = [
        OutputDraft {
            width: 1920,
            height: 1080,
            refresh: 59951,
            x: 2560,
            y: 1080,
            scale: 180,
            pin_scale: false,
        },
        OutputDraft::from_output(&outputs[1]),
    ];
    assert_eq!(apply_outputs(&bridge, &outputs, &drafts), Ok(vec!["DP-1".to_string()]));

    for decision in [OutputDecision::Keep, OutputDecision::Revert] {
        let trial = trial_output(&bridge, "DP-1", mode(1920, 1080, 59_951)).unwrap();
        assert_eq!(trial.name, "DP-1");
        assert_eq!(trial.deadline_ns, 15_000_000_000);
        decide_output(&bridge, &trial, decision).unwrap();
    }
    assert_eq!(
        server.join().unwrap(),
        [
            contract!("outputs.request"),
            contract!("configure_output.request"),
            contract!("trial_output.request"),
            contract!("confirm_output.request"),
            contract!("trial_output.request"),
            contract!("revert_output.request"),
        ]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_absolute_trial_deadline_counts_only_the_time_still_available() {
    let clock = || Duration::try_from(rustix::time::clock_gettime(rustix::time::ClockId::Monotonic)).unwrap();
    let before = clock();
    for deadline in [Duration::ZERO, before, before + Duration::from_secs(8)] {
        let trial = OutputTrial {
            name: "DP-1".into(),
            deadline_ns: i64::try_from(deadline.as_nanos()).unwrap(),
        };
        let remaining = trial_remaining(&trial);
        assert!((deadline.saturating_sub(clock())..=deadline.saturating_sub(before)).contains(&remaining));
    }
}

#[test]
fn an_apply_that_stops_partway_names_the_displays_it_configured() {
    let path = socket_path("partway");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        for reply in [r#"{"reply":"ok"}"#, r#"{"reply":"error","message":"mode refused"}"#] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
    });
    let first = OutputInfo {
        name: "DP-1".into(),
        identity: "EDID-DP-1".into(),
        width: 1920,
        height: 1080,
        refresh: 60000,
        x: 0,
        y: 0,
        scale: 120,
        modes: vec![],
    };
    let live = [
        first.clone(),
        OutputInfo {
            name: "DP-2".into(),
            identity: "EDID-DP-2".into(),
            x: 1920,
            ..first
        },
    ];
    let drafts: Vec<OutputDraft> = live
        .iter()
        .map(|output| OutputDraft {
            scale: 180,
            ..OutputDraft::from_output(output)
        })
        .collect();

    assert_eq!(
        apply_outputs(&SocketFulcrumBridge::at(&path), &live, &drafts),
        Err(ApplyStopped {
            applied: vec!["DP-1".to_string()],
            error: FulcrumError::Rejected("mode refused".into()),
        })
    );
    server.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_draft_carried_onto_a_newer_reading_keeps_only_the_parts_it_changed() {
    let before = OutputInfo {
        name: "DP-2".into(),
        identity: "EDID-DP-2".into(),
        width: 1920,
        height: 1080,
        refresh: 60000,
        x: 1920,
        y: 0,
        scale: 120,
        modes: vec![],
    };
    let now = OutputInfo {
        x: 960,
        y: 40,
        scale: 150,
        ..before.clone()
    };
    let mut draft = OutputDraft::from_output(&before);
    draft.width = 1280;
    draft.height = 720;

    let carried = draft.carried_onto(&before, &now);

    assert_eq!(carried.mode(), mode(1280, 720, 60000));
    assert_eq!((carried.x, carried.y, carried.scale), (960, 40, 150));
    draft.y = 10;
    draft.scale = 240;
    let carried = draft.carried_onto(&before, &now);
    assert_eq!((carried.x, carried.y), (1920, 10), "a place is carried whole");
    assert_eq!(carried.scale, 240);
}

#[test]
fn configure_request_only_includes_changed_fields() {
    let live = OutputInfo {
        name: "Virtual-1".into(),
        identity: "EDID-Virtual-1".into(),
        width: 1280,
        height: 720,
        refresh: 60000,
        x: 0,
        y: 0,
        scale: 120,
        modes: vec![mode(1280, 720, 60000), mode(1920, 1080, 59951)],
    };
    let mut draft = OutputDraft::from_output(&live);
    assert!(draft.to_configure_request(&live).is_none());
    let pinned = OutputDraft {
        pin_scale: true,
        ..draft.clone()
    };
    assert_eq!(
        pinned.to_configure_request(&live),
        Some(json!({ "op": "configure_output", "name": "Virtual-1", "scale": 120 }))
    );
    let denser = OutputInfo {
        scale: 180,
        ..live.clone()
    };
    assert_eq!(pinned.carried_onto(&live, &denser), pinned);

    draft.scale = 150;
    assert_eq!(
        draft.to_configure_request(&live),
        Some(json!({
            "op": "configure_output",
            "name": "Virtual-1",
            "scale": 150
        }))
    );

    draft.width = 1920;
    draft.height = 1080;
    draft.refresh = 59951;
    assert_eq!(
        draft.to_configure_request(&live),
        Some(json!({
            "op": "configure_output",
            "name": "Virtual-1",
            "width": 1920,
            "height": 1080,
            "refresh": 59951,
            "scale": 150
        }))
    );
}

#[test]
fn a_display_request_is_the_line_its_op_and_then_each_field_in_the_contracts_order_make() {
    assert_eq!(outputs_request().to_string(), json!({ "op": "outputs" }).to_string());

    let live = OutputInfo {
        name: "Virtual-1".into(),
        identity: "EDID-Virtual-1".into(),
        width: 1280,
        height: 720,
        refresh: 60000,
        x: 0,
        y: 0,
        scale: 120,
        modes: vec![mode(1280, 720, 60000), mode(1920, 1080, 59951)],
    };
    let everything = OutputDraft {
        width: 1920,
        height: 1080,
        refresh: 59951,
        x: -1920,
        y: 360,
        scale: 150,
        pin_scale: false,
    };
    assert_eq!(
        everything.to_configure_request(&live).unwrap().to_string(),
        json!({
            "op": "configure_output",
            "name": "Virtual-1",
            "width": 1920,
            "height": 1080,
            "refresh": 59951,
            "x": -1920,
            "y": 360,
            "scale": 150,
        })
        .to_string()
    );

    let moved = OutputDraft {
        y: 360,
        ..OutputDraft::from_output(&live)
    };
    assert_eq!(
        moved.to_configure_request(&live).unwrap().to_string(),
        json!({ "op": "configure_output", "name": "Virtual-1", "x": 0, "y": 360 }).to_string()
    );
}

#[test]
fn a_missing_socket_is_unavailable_and_a_reply_that_is_not_the_display_list_fails() {
    let missing = socket_path("missing");
    let _ = std::fs::remove_file(&missing);
    assert_eq!(
        fetch_outputs(&SocketFulcrumBridge::at(&missing)),
        Err(FulcrumError::Unavailable(crate::fulcrum::DISPLAYS_UNAVAILABLE.into()))
    );

    assert_eq!(
        parse_outputs_reply(json!({ "reply": "ok" })),
        Err(FulcrumError::Failed("Unexpected reply when reading displays.".into()))
    );
    let Err(FulcrumError::Failed(message)) = parse_outputs_reply(json!({ "reply": "outputs", "outputs": [{}] })) else {
        panic!("a display with no name must not parse");
    };
    assert!(message.starts_with("Could not parse display list: "), "{message}");
}
