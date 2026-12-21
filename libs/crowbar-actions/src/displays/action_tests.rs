// SPDX-License-Identifier: MIT
use super::*;
use crate::error::{ActionError, ErrorKind};
use crate::fulcrum::SocketFulcrumBridge;
use crate::input::InputSettings;
use crate::power::PowerSettings;
use proptest::prelude::*;
use std::sync::Mutex;

struct Desk {
    outputs: Vec<OutputInfo>,
    trial: Option<(OutputTrial, DisplayMode)>,
    writes: Vec<Value>,
    unplugged_before_write: Option<&'static str>,
}

struct FakeFulcrum(Mutex<Desk>);

fn refusal(message: &str) -> FulcrumError {
    FulcrumError::Rejected(message.into())
}

impl Desk {
    fn answer(&mut self, request: &Value) -> Result<Value, FulcrumError> {
        let request: Request = serde_json::from_value(request.clone()).unwrap();
        if !matches!(request, Request::Outputs) {
            self.writes.push(json!(request));
            if let Some(gone) = self.unplugged_before_write {
                self.outputs.retain(|output| output.name != gone);
            }
        }
        match request {
            Request::Outputs => Ok(json!(Reply::Outputs(Outputs {
                outputs: self.outputs.clone()
            }))),
            Request::ConfigureOutput(wanted) => {
                if self.trial.is_some() {
                    return Err(refusal("confirm or revert the display mode first"));
                }
                let output = self.output(&wanted.name)?;
                let right = output.x + logical_size(output.width, output.height, output.scale).0;
                output.scale = wanted.scale.map_or(output.scale, |scale| scale as i32);
                let shift = output.x + logical_size(output.width, output.height, output.scale).0 - right;
                for other in self.outputs.iter_mut().filter(|other| other.name != wanted.name) {
                    if other.x >= right {
                        other.x += shift;
                    }
                }
                let output = self.output(&wanted.name)?;
                output.x = wanted.x.map_or(output.x, |x| x as i32);
                output.y = wanted.y.map_or(output.y, |y| y as i32);
                Ok(json!(Reply::Ok))
            }
            Request::TrialOutput(wanted) => {
                if self.trial.is_some() {
                    return Err(refusal("confirm or revert the display mode first"));
                }
                let output = self.output(&wanted.name)?;
                let before = OutputDraft::from_output(output).mode();
                (output.width, output.height, output.refresh) =
                    (wanted.width as i32, wanted.height as i32, wanted.refresh as i32);
                let now = Duration::try_from(rustix::time::clock_gettime(rustix::time::ClockId::Monotonic)).unwrap();
                let trial = OutputTrial {
                    name: wanted.name,
                    deadline_ns: i64::try_from((now + Duration::from_secs(15)).as_nanos()).unwrap(),
                };
                self.trial = Some((trial.clone(), before));
                Ok(json!(Reply::OutputTrial(trial)))
            }
            Request::ConfirmOutput(named) => {
                if self.trial.as_ref().is_none_or(|(trial, _)| *trial != named) {
                    return Err(refusal("this display trial is no longer active"));
                }
                self.trial = None;
                Ok(json!(Reply::Ok))
            }
            Request::RevertOutput(named) => {
                if self.trial.as_ref().is_some_and(|(trial, _)| *trial == named) {
                    self.expire();
                }
                Ok(json!(Reply::Ok))
            }
            _ => Err(refusal("not a display request")),
        }
    }

    fn output(&mut self, name: &str) -> Result<&mut OutputInfo, FulcrumError> {
        self.outputs
            .iter_mut()
            .find(|output| output.name == name)
            .ok_or_else(|| refusal(&format!("no output {name:?}")))
    }

    fn expire(&mut self) {
        if let Some((trial, before)) = self.trial.take()
            && let Ok(output) = self.output(&trial.name)
        {
            (output.width, output.height, output.refresh) = (before.width, before.height, before.refresh);
        }
    }
}

impl FulcrumBridge for FakeFulcrum {
    fn exchange_displays(&self, request: &Value) -> Result<Value, FulcrumError> {
        self.0.lock().unwrap().answer(request)
    }
    fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
        unreachable!()
    }
    fn configure_input(&self, _: &InputSettings) -> Result<(), FulcrumError> {
        unreachable!()
    }
    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
        unreachable!()
    }
    fn configure_power(&self, _: &PowerSettings) -> Result<(), FulcrumError> {
        unreachable!()
    }
}

impl FakeFulcrum {
    fn two_screens() -> Self {
        let mode = |width, height, refresh| DisplayMode { width, height, refresh };
        let screen = |name: &str, x| OutputInfo {
            name: name.into(),
            identity: format!("EDID-{name}"),
            width: 2560,
            height: 1440,
            refresh: 60_000,
            x,
            y: 0,
            scale: 120,
            modes: vec![
                mode(2560, 1440, 60_000),
                mode(1920, 1080, 59_951),
                mode(1920, 1080, 120_000),
                mode(1920, 1080, 60_000),
            ],
        };
        Self(Mutex::new(Desk {
            outputs: vec![screen("DP-1", 0), screen("DP-2", 2560)],
            trial: None,
            writes: Vec::new(),
            unplugged_before_write: None,
        }))
    }

    fn outputs(&self) -> Vec<OutputInfo> {
        self.0.lock().unwrap().outputs.clone()
    }

    fn writes(&self) -> Vec<Value> {
        self.0.lock().unwrap().writes.clone()
    }

    fn configure(&self, args: Value) -> Result<DisplayConfigured, ActionError> {
        configure_with(&serde_json::from_value(args).unwrap(), self)
    }
}

fn trial_args(name: &str, trial: &DisplayTrial) -> DisplayTrialArgs {
    DisplayTrialArgs {
        name: name.into(),
        trial_id: trial.trial_id.clone(),
    }
}

#[test]
fn a_mode_place_scale_or_display_that_cannot_be_had_is_refused_before_fulcrum_is_asked_to_change() {
    for (args, reason) in [
        (
            json!({"name":"DP-1","width":800,"height":600}),
            "DP-1 has no mode 800x600.",
        ),
        (
            json!({"name":"DP-1","refresh":75_000}),
            "DP-1 has no mode 2560x1440 at 75000 mHz.",
        ),
        (json!({"name":"DP-1","width":1920}), "DP-1 has no mode 1920x1440."),
        (json!({"name":"DP-2","x":2559}), "DP-2 would overlap DP-1."),
        (
            json!({"name":"DP-1","x":0,"y":0,"scale_percent":104}),
            "in steps of 5, not 104",
        ),
        (json!({"name":"DP-1","scale_percent":305}), "in steps of 5, not 305"),
        (
            json!({"name":"DP-9","scale_percent":150}),
            "No display is named \"DP-9\". Connected: DP-1, DP-2.",
        ),
        (json!({"name":"DP-1"}), "at least one setting"),
        (json!({"name":"","x":1}), "Name the display"),
        (
            json!({"name":"DP-1","width":1920,"height":1080,"scale_percent":100}),
            "Change the mode on its own.",
        ),
        (
            json!({"name":"DP-1","width":1920,"height":1080,"y":9}),
            "Change the mode on its own.",
        ),
    ] {
        let fulcrum = FakeFulcrum::two_screens();
        let before = fulcrum.outputs();
        let error = fulcrum.configure(args.clone()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{args}");
        assert!(error.message.contains(reason), "{args}: {}", error.message);
        assert_eq!((fulcrum.outputs(), fulcrum.writes()), (before, Vec::new()), "{args}");
    }
}

#[test]
fn a_display_that_leaves_before_the_change_reaches_fulcrum_is_a_conflict_and_the_other_stays() {
    for args in [
        json!({"name":"DP-2","scale_percent":150}),
        json!({"name":"DP-2","width":1920,"height":1080}),
    ] {
        let fulcrum = FakeFulcrum::two_screens();
        fulcrum.0.lock().unwrap().unplugged_before_write = Some("DP-2");
        let stays = fulcrum.outputs()[0].clone();
        let error = fulcrum.configure(args).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert_eq!(fulcrum.outputs(), [stays]);
    }
}

#[test]
fn with_no_fulcrum_every_action_is_unavailable() {
    let missing = std::env::temp_dir().join(format!("cb-act-displays-none-{}", std::process::id()));
    for fulcrum in [SocketFulcrumBridge::at(missing), SocketFulcrumBridge::disabled()] {
        let args = DisplaysConfigureArgs {
            name: "DP-1".into(),
            x: Some(0),
            ..Default::default()
        };
        let trial = DisplayTrialArgs {
            name: "DP-1".into(),
            trial_id: "1".into(),
        };
        for error in [
            list_with(&fulcrum).unwrap_err(),
            configure_with(&args, &fulcrum).unwrap_err(),
            keep_with(&trial, &fulcrum).unwrap_err(),
            revert_with(&trial, &fulcrum).unwrap_err(),
        ] {
            assert_eq!(error.kind, ErrorKind::Unavailable);
        }
    }
}

#[test]
fn a_field_left_out_is_not_sent_and_a_display_already_so_is_left_alone() {
    let fulcrum = FakeFulcrum::two_screens();
    assert!(
        !fulcrum
            .configure(json!({"name":"DP-2","x":2560,"refresh":60_000}))
            .unwrap()
            .changed
    );
    assert!(fulcrum.writes().is_empty());
    let done = fulcrum.configure(json!({"name":"DP-2","y":-200})).unwrap();
    assert_eq!((done.changed, done.trial), (true, None));
    assert!(
        fulcrum
            .configure(json!({"name":"DP-1","scale_percent":100}))
            .unwrap()
            .changed
    );
    assert_eq!(
        fulcrum.writes(),
        [
            json!({"op":"configure_output","name":"DP-2","x":2560,"y":-200}),
            json!({"op":"configure_output","name":"DP-1","scale":120}),
        ]
    );
}

#[test]
fn a_new_size_takes_its_highest_rate_and_is_only_tried_until_it_is_kept() {
    let fulcrum = FakeFulcrum::two_screens();
    let done = fulcrum
        .configure(json!({"name":"DP-1","width":1920,"height":1080}))
        .unwrap();
    let trial = done.trial.unwrap();
    assert!((14..=15).contains(&trial.expires_in_seconds));
    assert_eq!(
        fulcrum.writes(),
        [json!({"op":"trial_output","name":"DP-1","width":1920,"height":1080,"refresh":120_000})]
    );
    let blocked = fulcrum
        .configure(json!({"name":"DP-2","scale_percent":150}))
        .unwrap_err();
    assert_eq!(blocked.kind, ErrorKind::Conflict);

    assert!(keep_with(&trial_args("DP-1", &trial), &fulcrum).unwrap().kept);
    assert!(!revert_with(&trial_args("DP-1", &trial), &fulcrum).unwrap().kept);
    assert_eq!(fulcrum.outputs()[0].refresh, 120_000);
}

#[test]
fn a_trial_that_timed_out_or_lost_its_display_cannot_be_kept() {
    let fulcrum = FakeFulcrum::two_screens();
    let before = fulcrum.outputs();
    let start = || {
        fulcrum
            .configure(json!({"name":"DP-1","width":1920,"height":1080,"refresh":59_951}))
            .unwrap()
            .trial
            .unwrap()
    };
    let trial = trial_args("DP-1", &start());
    fulcrum.0.lock().unwrap().expire();
    assert_eq!(keep_with(&trial, &fulcrum).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(fulcrum.outputs(), before);

    let trial = trial_args("DP-1", &start());
    {
        let mut desk = fulcrum.0.lock().unwrap();
        desk.outputs.remove(0);
        desk.trial = None;
    }
    assert_eq!(keep_with(&trial, &fulcrum).unwrap_err().kind, ErrorKind::Conflict);
    revert_with(&trial, &fulcrum).unwrap();
    assert_eq!(fulcrum.outputs(), before[1..]);
}

#[test]
fn a_list_gives_the_desktop_each_display_covers() {
    let fulcrum = FakeFulcrum::two_screens();
    fulcrum.0.lock().unwrap().outputs[1].scale = 180;
    let list = list_with(&fulcrum).unwrap();
    let second = &list.displays[1];
    assert_eq!(
        (second.scale_percent, second.logical_width, second.logical_height),
        (150, 1707, 960)
    );
    assert_eq!(second.modes.len(), 4);
}

#[test]
fn drafts_that_would_cover_another_display_send_nothing() {
    let fulcrum = FakeFulcrum::two_screens();
    let live = fulcrum.outputs();
    let mut drafts: Vec<_> = live.iter().map(OutputDraft::from_output).collect();
    drafts[0].scale = 150;
    drafts[1].x = 0;
    let stopped = apply_outputs(&fulcrum, &live, &drafts).unwrap_err();
    assert_eq!(stopped.applied, Vec::<String>::new());
    assert_eq!(stopped.error, refusal("DP-2 would overlap DP-1."));
    assert!(fulcrum.writes().is_empty());
}

#[test]
fn a_mode_the_monitor_no_longer_offers_is_refused_even_while_it_shows() {
    let fulcrum = FakeFulcrum::two_screens();
    fulcrum.0.lock().unwrap().outputs[1].modes.remove(0);
    let named = json!({"name":"DP-2","width":2560,"height":1440,"x":3000});
    assert_eq!(fulcrum.configure(named).unwrap_err().kind, ErrorKind::InvalidInput);
    assert!(fulcrum.writes().is_empty());
    assert!(fulcrum.configure(json!({"name":"DP-2","x":3000})).unwrap().changed);
}

#[test]
fn a_place_named_with_a_scale_is_refused_when_the_display_grows_over_another() {
    let fulcrum = FakeFulcrum::two_screens();
    {
        let mut desk = fulcrum.0.lock().unwrap();
        desk.outputs[0].scale = 240;
        (desk.outputs[1].x, desk.outputs[1].y) = (0, 720);
    }
    let grown = json!({"name":"DP-1","x":0,"y":0,"scale_percent":100});
    assert_eq!(
        fulcrum.configure(grown).unwrap_err().message,
        "DP-1 would overlap DP-2."
    );
    assert!(fulcrum.writes().is_empty());
    assert!(
        fulcrum
            .configure(json!({"name":"DP-1","scale_percent":100}))
            .unwrap()
            .changed
    );
}

#[test]
fn an_old_trial_cannot_end_a_newer_one_and_a_trial_needs_its_name_and_id() {
    let fulcrum = FakeFulcrum::two_screens();
    let start = || {
        let args = json!({"name":"DP-1","width":1920,"height":1080});
        trial_args("DP-1", &fulcrum.configure(args).unwrap().trial.unwrap())
    };
    let old = start();
    revert_with(&old, &fulcrum).unwrap();
    let new = start();
    revert_with(&old, &fulcrum).unwrap();
    assert_eq!(fulcrum.outputs()[0].width, 1920);
    assert_eq!(keep_with(&old, &fulcrum).unwrap_err().kind, ErrorKind::Conflict);
    let sent = fulcrum.writes().len();
    let signed = format!("+{}", new.trial_id);
    let padded = format!("0{}", new.trial_id);
    for (name, trial_id) in [
        ("", new.trial_id.as_str()),
        ("DP-1", ""),
        ("DP-1", "0"),
        ("DP-1", "-1"),
        ("DP-1", "x"),
        ("DP-1", &signed),
        ("DP-1", &padded),
    ] {
        let args = DisplayTrialArgs {
            name: name.into(),
            trial_id: trial_id.into(),
        };
        assert_eq!(keep_with(&args, &fulcrum).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    assert_eq!(fulcrum.writes().len(), sent);
    assert!(keep_with(&new, &fulcrum).unwrap().kept);
}

#[test]
fn with_no_display_connected_the_list_is_empty_and_a_name_is_refused() {
    let fulcrum = FakeFulcrum::two_screens();
    fulcrum.0.lock().unwrap().outputs.clear();
    assert!(list_with(&fulcrum).unwrap().displays.is_empty());
    let error = fulcrum.configure(json!({"name":"DP-1","x":0})).unwrap_err();
    assert_eq!(error.message, "No display is named \"DP-1\". None is connected.");
}

proptest! {
    #[test]
    fn the_places_judged_are_the_places_fulcrum_leaves(
        screens in proptest::collection::vec((1..9_i32, 1..9_i32, -9..9_i32, -9..9_i32, 20..=60_i32), 1..4),
        wanted in proptest::collection::vec((-9..9_i32, -9..9_i32, 20..=60_i32, any::<bool>(), any::<bool>()), 4),
    ) {
        let live: Vec<_> = screens.iter().enumerate().map(|(index, &(width, height, x, y, scale))| OutputInfo {
            name: format!("DP-{index}"), identity: String::new(), refresh: 60_000, modes: Vec::new(),
            width: width * 100, height: height * 100, x: x * 100, y: y * 100, scale: scale * SCALE_STEP,
        }).collect();
        let drafts: Vec<_> = live.iter().zip(wanted).map(|(output, (x, y, scale, moves, scales))| {
            let mut draft = OutputDraft::from_output(output);
            if moves { (draft.x, draft.y) = (x * 100, y * 100); }
            if scales { draft.scale = scale * SCALE_STEP; }
            draft
        }).collect();
        let fulcrum = FakeFulcrum(Mutex::new(Desk {
            outputs: live.clone(), trial: None, writes: Vec::new(), unplugged_before_write: None,
        }));
        send_drafts(&fulcrum, &live, &drafts).unwrap();
        prop_assert_eq!(layout::settled(&live, &drafts), layout::settled(&fulcrum.outputs(), &[]));
    }
}

#[test]
fn values_no_display_could_take_are_refused_even_with_no_fulcrum() {
    for args in [
        json!({"name":"DP-1","width":0}),
        json!({"name":"DP-1","height":-1}),
        json!({"name":"DP-1","refresh":-1}),
        json!({"name":"DP-1","x":PLACE_LIMIT + 1}),
        json!({"name":"DP-1","y":-PLACE_LIMIT - 1}),
        json!({"name":"DP-1","scale_percent":101}),
    ] {
        let parsed = serde_json::from_value(args.clone()).unwrap();
        let error = configure_with(&parsed, &SocketFulcrumBridge::disabled()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{args}");
    }
}
