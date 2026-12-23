//! The layout of displays: each monitor's mode, place, and
//! scale, which the shell sets over its control channel and the compositor
//! keeps by the monitor's identity.

use crate::common;

use std::path::PathBuf;

use common::{Compositor, control::Control, own_uid};
use crowbar_compositor::geometry::Rect;

const OK: &str = r#"{"reply":"ok"}"#;
/// The monitor the tests plug in.
const MONITOR: &str = "CRB Studio 27 SN0042";

fn layout_file(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fulcrum-layout-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("layout")
}

/// A compositor that keeps its layout in `file`, with the monitor plugged
/// in as one output that can show two modes, and a second output beside it.
fn plugged(file: PathBuf) -> Compositor {
    Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.keep_layout_in(&file);
        // Light the monitor in its saved mode as a real DRM backend does.
        let size = state
            .saved_mode(MONITOR)
            .map_or((2560, 1440), |(width, height, _)| (width, height));
        let output = state.add_output("DP-1", size, 60_000);
        // 27" at 2560x1440 yields a default 1x scale.
        state.identify_output(
            output,
            MONITOR,
            vec![(2560, 1440, 60_000), (1920, 1080, 60_000)],
            (597, 336),
        );
        state.add_output("HDMI-A-1", (1920, 1080), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    })
}

fn rects(compositor: &Compositor) -> Vec<Rect> {
    compositor.with(|state| state.outputs().iter().map(crowbar_compositor::Output::rect).collect())
}

#[test]
fn the_shell_reads_each_output_and_its_modes() {
    let compositor = plugged(layout_file("read"));
    let mut control = Control::connect(&compositor);

    let reply = control.ask(r#"{"op":"outputs"}"#);

    assert!(reply.starts_with(r#"{"reply":"outputs","outputs":[{"name":"DP-1","identity":"CRB Studio 27 SN0042","width":2560,"height":1440,"refresh":60000,"x":0,"y":0,"scale":120,"modes":[{"width":2560,"height":1440,"refresh":60000},{"width":1920,"height":1080,"refresh":60000}]}"#), "{reply}");
    assert!(reply.contains(r#""name":"HDMI-A-1","identity":"HDMI-A-1""#), "{reply}");
}

#[test]
fn the_shell_sets_a_mode_a_place_and_a_scale_and_the_monitor_keeps_them() {
    let file = layout_file("kept");
    {
        let compositor = plugged(file.clone());
        let mut control = Control::connect(&compositor);

        let reply = control.ask(
            r#"{"op":"configure_output","name":"DP-1","width":1920,"height":1080,"refresh":60000,"x":1920,"y":0,"scale":180}"#,
        );
        assert_eq!(reply, OK);
        let ok = control.ask(r#"{"op":"configure_output","name":"HDMI-A-1","x":0,"y":0}"#);
        assert_eq!(ok, OK);
        assert_eq!(
            rects(&compositor),
            [Rect::new(1920, 0, 1280, 720), Rect::new(0, 0, 1920, 1080)]
        );
    }

    let compositor = plugged(file);
    let (size, rect) = compositor.with(|state| (state.outputs()[0].size, state.outputs()[0].rect()));
    assert_eq!(rect, Rect::new(1920, 0, 1280, 720));
    assert_eq!(
        compositor.with(|state| state.saved_mode(MONITOR)),
        Some((1920, 1080, 60_000)),
        "the mode, for a backend to light the monitor in"
    );
    assert_eq!(size, (1920, 1080));
}

#[test]
fn what_the_layout_cannot_take_is_refused_and_changes_nothing() {
    let compositor = plugged(layout_file("refused"));
    let mut control = Control::connect(&compositor);
    let before = rects(&compositor);

    for request in [
        r#"{"op":"configure_output","name":"DP-2","scale":120}"#,
        r#"{"op":"configure_output","name":"DP-1","scale":135}"#,
        r#"{"op":"configure_output","name":"DP-1","scale":480}"#,
        r#"{"op":"configure_output","name":"DP-1","width":800,"height":600}"#,
        r#"{"op":"configure_output","name":"DP-1","width":1920}"#,
        r#"{"op":"configure_output","name":"DP-1","x":5}"#,
        r#"{"op":"configure_output","name":"DP-1","colour":"blue"}"#,
    ] {
        let reply = control.ask(request);
        assert!(reply.starts_with(r#"{"reply":"error""#), "{request} gave {reply}");
    }
    assert_eq!(rects(&compositor), before);
}

#[test]
fn a_place_out_of_range_is_refused_before_any_of_the_request_is_applied() {
    let file = layout_file("far");
    let compositor = plugged(file.clone());
    let mut control = Control::connect(&compositor);
    let shown = r#"{"op":"outputs"}"#;
    let before = control.ask(shown);

    for (x, y) in [
        (1_000_001, 0),
        (0, -1_000_001),
        (i64::from(i32::MAX), 0),
        (0, i64::from(i32::MIN)),
        (i64::MAX, 0),
    ] {
        let reply = control.ask(&format!(
            r#"{{"op":"configure_output","name":"DP-1","width":1920,"height":1080,"x":{x},"y":{y},"scale":180}}"#
        ));
        assert!(reply.starts_with(r#"{"reply":"error""#), "{x},{y} gave {reply}");
        assert!(reply.contains("within 1000000 pixels"), "{reply}");
        assert_eq!(control.ask(shown), before, "{x},{y}");
        assert!(!file.exists(), "{x},{y} was saved");
    }

    for (x, y) in [(1_000_000, -1_000_000), (-1_000_000, 1_000_000)] {
        let place = format!(r#"{{"op":"configure_output","name":"DP-1","x":{x},"y":{y}}}"#);
        assert_eq!(control.ask(&place), OK);
        assert_eq!(rects(&compositor)[0], Rect::new(x, y, 2560, 1440));
        compositor.with(|state| state.pointer_moved(f64::MAX, f64::MAX));
    }
}

#[test]
fn a_saved_place_out_of_range_is_left_out_and_the_pointer_still_moves() {
    for (x, y) in [(i64::from(i32::MAX), 0), (0, i64::from(i32::MAX)), (1 << 31, 1_000_001)] {
        let file = layout_file("far-saved");
        let kept = r#""width":1920,"height":1080,"refresh":60000"#;
        std::fs::write(
            &file,
            format!(r#"{{"identity":"{MONITOR}",{kept},"x":{x},"y":{y},"scale":180}}"#),
        )
        .unwrap();
        let layout = file.clone();
        let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
            state.keep_layout_in(&layout);
            plug(state, "DP-1", MONITOR, (2560, 1440, 60_000), DENSE_MM);
            state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        });

        compositor.with(|state| state.pointer_moved(f64::MAX, f64::MAX));
        assert_eq!(
            rects(&compositor),
            [Rect::new(0, 0, 1280, 720)],
            "{x},{y}: the saved mode and scale, and a place of Fulcrum's own"
        );

        compositor.with(|state| state.add_output("HDMI-A-1", (1920, 1080), 60_000));
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"HDMI-A-1","x":0,"y":720}"#),
            OK
        );
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(
            saved.contains(&format!(r#"{{"identity":"{MONITOR}",{kept},"scale":180}}"#)),
            "{saved}"
        );
    }
}

#[test]
fn a_display_fulcrum_places_itself_stays_in_range() {
    let compositor = plugged(layout_file("pushed"));
    let mut control = Control::connect(&compositor);
    for request in [
        r#"{"op":"configure_output","name":"DP-1","scale":360}"#,
        r#"{"op":"configure_output","name":"HDMI-A-1","x":1000000,"y":0}"#,
        r#"{"op":"configure_output","name":"DP-1","scale":120}"#,
    ] {
        assert_eq!(control.ask(request), OK);
    }
    assert_eq!(rects(&compositor)[1].x, 1_000_000, "moved along by a new scale");

    compositor.with(|state| state.add_output("DP-3", (1920, 1080), 60_000));
    assert_eq!(rects(&compositor)[2].x, 1_000_000, "placed to the right of the others");

    drop(control);
    let mut control = Control::connect(&compositor);
    let deadline = trial(&mut control);
    assert_eq!(decide(&mut control, "revert_output", deadline), OK);
    assert_eq!(rects(&compositor)[1].x, 1_000_000, "put back after a trial");
}

/// A 4K monitor of 27 inches.
const DENSE: &str = "CRB Studio 27 4K SN0043";
const DENSE_MM: (u32, u32) = (597, 336);
const FOUR_K: (i32, i32, i32) = (3840, 2160, 60_000);

/// Plugs a monitor in as a backend does: lit in the mode the layout keeps,
/// or else its own, and then named.
fn plug(
    state: &mut crowbar_compositor::State,
    name: &str,
    identity: &str,
    mode: (i32, i32, i32),
    mm: (u32, u32),
) -> u64 {
    let (width, height, refresh) = state.saved_mode(&state.layout_key(identity, name)).unwrap_or(mode);
    let output = state.add_output(name, (width, height), refresh);
    state.identify_output(output, identity, vec![mode], mm);
    output
}

/// A compositor that keeps its layout in `file`, with the dense monitor
/// plugged in.
fn dense(file: PathBuf) -> Compositor {
    Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.keep_layout_in(&file);
        plug(state, "DP-1", DENSE, FOUR_K, DENSE_MM);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    })
}

fn scales(compositor: &Compositor) -> Vec<u32> {
    compositor.with(|state| state.outputs().iter().map(|output| output.scale_120).collect())
}

#[test]
fn a_dense_monitor_the_layout_does_not_name_starts_at_a_readable_scale() {
    let file = layout_file("dense");
    let compositor = dense(file.clone());

    assert_eq!(scales(&compositor), [180]);
    assert_eq!(rects(&compositor), [Rect::new(0, 0, 2560, 1440)]);
    assert!(!file.exists(), "a scale the person did not set is not kept");
}

#[test]
fn a_monitor_that_reports_no_size_starts_at_1() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        plug(state, "DP-1", DENSE, FOUR_K, (0, 0));
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });

    assert_eq!(scales(&compositor), [120]);
}

#[test]
fn the_scale_the_person_set_wins_over_the_default_after_a_restart() {
    let file = layout_file("chosen");
    {
        let compositor = dense(file.clone());
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"DP-1","scale":120}"#),
            OK
        );
        assert_eq!(scales(&compositor), [120]);
    }

    let compositor = dense(file);
    assert_eq!(scales(&compositor), [120]);
}

#[test]
fn a_monitor_plugged_in_again_keeps_the_scale_the_person_set() {
    let compositor = dense(layout_file("replugged"));
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.ask(r#"{"op":"configure_output","name":"DP-1","scale":210}"#),
        OK
    );

    let scale = compositor.with(|state| {
        let number = state.outputs()[0].number;
        state.remove_output(number);
        let output = plug(state, "HDMI-A-1", DENSE, FOUR_K, DENSE_MM);
        state.outputs().iter().find(|o| o.number == output).unwrap().scale_120
    });
    assert_eq!(scale, 210);
}

#[test]
fn a_monitor_plugged_in_again_without_a_chosen_scale_takes_the_default_again() {
    let compositor = dense(layout_file("replugged-default"));

    let scale = compositor.with(|state| {
        let number = state.outputs()[0].number;
        state.remove_output(number);
        let output = plug(state, "DP-1", DENSE, FOUR_K, DENSE_MM);
        state.outputs().iter().find(|o| o.number == output).unwrap().scale_120
    });
    assert_eq!(scale, 180);
}

/// A compositor that keeps its layout in `file`, with two dense monitors of
/// one model that report one identity, `DP-1` plugged in first.
fn twins(file: PathBuf) -> Compositor {
    Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.keep_layout_in(&file);
        plug(state, "DP-1", DENSE, FOUR_K, DENSE_MM);
        plug(state, "DP-2", DENSE, FOUR_K, DENSE_MM);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    })
}

#[test]
fn two_monitors_that_report_one_identity_keep_a_place_each() {
    let file = layout_file("twins");
    {
        let compositor = dense(file.clone());
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"DP-1","scale":120}"#),
            OK
        );
    }
    let first = std::fs::read_to_string(&file).unwrap();

    {
        let compositor = twins(file.clone());
        assert_eq!(
            rects(&compositor),
            [Rect::new(0, 0, 3840, 2160), Rect::new(3840, 0, 2560, 1440)],
            "the second comes up to the right of the first, at a scale of its own"
        );

        assert_eq!(
            compositor.with(|state| state.saved_mode(&state.layout_key(DENSE, "DP-2"))),
            None,
            "the second is not lit in the mode kept for the first"
        );
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"DP-2","x":0,"y":2160,"scale":120}"#),
            OK
        );
        let kept = std::fs::read_to_string(&file).unwrap();
        assert!(kept.contains(first.trim()), "the first's place is as it was: {kept}");
    }

    let compositor = twins(file.clone());
    assert_eq!(
        rects(&compositor),
        [Rect::new(0, 0, 3840, 2160), Rect::new(0, 2160, 3840, 2160)]
    );
    drop(compositor);

    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.keep_layout_in(&file);
        plug(state, "DP-2", DENSE, FOUR_K, DENSE_MM);
        plug(state, "DP-1", DENSE, FOUR_K, DENSE_MM);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    assert_eq!(
        rects(&compositor),
        [Rect::new(0, 2160, 3840, 2160), Rect::new(0, 0, 3840, 2160)],
        "each keeps its place when the second connects first"
    );
}

#[test]
fn a_monitor_already_shown_keeps_its_key_and_another_on_its_connector_does_not() {
    let compositor = twins(layout_file("twins-keys"));

    let keys = compositor.with(|state| {
        let first = state.outputs()[0].number;
        state.remove_output(first);
        (
            state.layout_key(DENSE, "DP-2"),
            state.layout_key(MONITOR, "DP-2"),
            state.layout_key(DENSE, "DP-1"),
        )
    });

    assert_eq!(
        keys,
        (format!("{DENSE} DP-2"), MONITOR.to_owned(), DENSE.to_owned()),
        "the second keeps its key once the first is gone, a different monitor on its connector has its own, and the first comes back to its own"
    );
}

#[test]
fn only_a_chosen_scale_survives_mode_changes_and_a_restart() {
    let path = layout_file("auto-mode");
    let open = || {
        let file = path.clone();
        Compositor::start_with(own_uid(), own_uid(), move |state| {
            state.keep_layout_in(&file);
            let output = plug(state, "DP-1", DENSE, FOUR_K, DENSE_MM);
            state.set_output_modes(output, vec![FOUR_K, (1920, 1080, 60_000)]);
            state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        })
    };
    let low = r#"{"op":"configure_output","name":"DP-1","width":1920,"height":1080}"#;
    let high = r#"{"op":"configure_output","name":"DP-1","width":3840,"height":2160}"#;
    {
        let compositor = open();
        let mut control = Control::connect(&compositor);
        assert_eq!(scales(&compositor), [180]);
        assert_eq!(control.ask(low), OK);
        assert_eq!(scales(&compositor), [120]);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("scale"));
    }
    {
        let compositor = open();
        let mut control = Control::connect(&compositor);
        assert_eq!(scales(&compositor), [120]);
        assert_eq!(control.ask(high), OK);
        assert_eq!(scales(&compositor), [180]);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"DP-1","scale":180}"#),
            OK
        );
        assert_eq!(control.ask(low), OK);
        assert_eq!(scales(&compositor), [180]);
    }
    let compositor = open();
    let mut control = Control::connect(&compositor);
    assert_eq!(scales(&compositor), [180]);
    assert_eq!(control.ask(high), OK);
    assert_eq!(control.ask(low), OK);
    assert_eq!(scales(&compositor), [180]);
}

const TRIAL: &str = r#"{"op":"trial_output","name":"DP-1","width":1920,"height":1080,"refresh":60000}"#;

fn trial(control: &mut Control) -> i64 {
    let reply = common::json::Json::read(&control.ask(TRIAL));
    assert_eq!(reply.field("reply").text(), "output_trial");
    assert_eq!(reply.field("name").text(), "DP-1");
    let common::json::Json::Number(deadline) = reply.field("deadline_ns") else {
        panic!("missing trial deadline");
    };
    *deadline
}

fn decide(control: &mut Control, op: &str, deadline: i64) -> String {
    control.ask(&format!(r#"{{"op":"{op}","name":"DP-1","deadline_ns":{deadline}}}"#))
}

#[test]
fn a_trial_is_live_but_restart_and_revert_leave_only_the_saved_layout() {
    let path = layout_file("trial");
    let saved = {
        let compositor = plugged(path.clone());
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"DP-1","scale":150}"#),
            OK
        );
        let saved = std::fs::read(&path).unwrap();
        trial(&mut control);
        drop(control);
        assert_eq!(rects(&compositor)[0].width, 1536);
        assert_eq!(
            compositor.with(|state| state.saved_mode(MONITOR)),
            Some((2560, 1440, 60_000))
        );
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        saved
    };
    {
        let compositor = plugged(path.clone());
        let mut control = Control::connect(&compositor);
        let before = rects(&compositor);
        assert_eq!(before[0].width, 2048);
        let deadline = trial(&mut control);
        for request in [
            TRIAL,
            r#"{"op":"configure_output","name":"DP-1","scale":180}"#,
            r#"{"op":"configure_output","name":"HDMI-A-1","x":0,"y":0}"#,
        ] {
            assert!(control.ask(request).contains("error"), "{request}");
        }
        assert_eq!(decide(&mut control, "revert_output", deadline), OK);
        assert_eq!(rects(&compositor), before);
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        let deadline = trial(&mut control);
        assert_eq!(decide(&mut control, "confirm_output", deadline), OK);
        assert_eq!(decide(&mut control, "revert_output", deadline), OK);
        assert_eq!(
            compositor.with(|state| state.saved_mode(MONITOR)),
            Some((1920, 1080, 60_000))
        );
    }
    let compositor = plugged(path);
    assert_eq!(rects(&compositor)[0].width, 1536);
}

#[test]
fn a_saved_neighbor_still_sits_beside_a_confirmed_mode_after_restart() {
    let path = layout_file("trial-neighbor");
    let open = || {
        let path = path.clone();
        Compositor::start_with(own_uid(), own_uid(), move |state| {
            state.keep_layout_in(&path);
            let output = plug(state, "DP-1", MONITOR, (2560, 1440, 60_000), DENSE_MM);
            state.set_output_modes(output, vec![(2560, 1440, 60_000), (1920, 1080, 60_000)]);
            plug(state, "DP-2", DENSE, FOUR_K, DENSE_MM);
            state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        })
    };
    let kept = {
        let compositor = open();
        let mut control = Control::connect(&compositor);
        assert_eq!(
            control.ask(r#"{"op":"configure_output","name":"DP-2","x":2560,"y":48,"scale":240}"#),
            OK
        );
        let saved = std::fs::read(&path).unwrap();
        let deadline = trial(&mut control);
        let shifted = rects(&compositor);
        assert_eq!(shifted[1], Rect::new(1920, 48, 1920, 1080));
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        assert_eq!(decide(&mut control, "confirm_output", deadline), OK);
        shifted
    };
    assert_eq!(rects(&open()), kept);
}

#[test]
fn partial_scale_scrolls_cannot_cross_a_mode_trial() {
    use crowbar_compositor::InputSource;
    for delta in [0., -5., -20.] {
        let compositor = plugged(layout_file("trial-scroll-partial"));
        compositor.pointer(500, 400);
        let mut control = Control::connect(&compositor);
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, 125, true, 1);
            state.pointer_axis_from(InputSource::Human, 0., -5., 2);
        });
        let deadline = trial(&mut control);
        compositor.with(move |state| state.pointer_axis_from(InputSource::Human, 0., delta, 3));
        assert_eq!(decide(&mut control, "revert_output", deadline), OK);
        compositor.with(|state| state.pointer_axis_from(InputSource::Human, 0., -10., 4));
        assert_eq!(scales(&compositor)[0], 120);
        compositor.with(|state| {
            state.pointer_axis_from(InputSource::Human, 0., -5., 5);
            state.handle_key_from(InputSource::Human, 125, false, 6);
        });
        assert_eq!(scales(&compositor)[0], 126);
    }
}

#[test]
fn scroll_saves_and_disconnect_never_capture_the_trial_mode() {
    use crowbar_compositor::InputSource;
    let path = layout_file("trial-scroll");
    let compositor = plugged(path.clone());
    compositor.pointer(500, 400);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 125, true, 1);
        state.pointer_axis_from(InputSource::Human, 0., -15., 2);
    });
    assert_eq!(scales(&compositor)[0], 126);
    let mut control = Control::connect(&compositor);
    let deadline = trial(&mut control);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains(r#""width":2560"#));
    assert!(saved.contains(r#""scale":126"#));
    compositor.with(|state| {
        state.pointer_axis_from(InputSource::Human, 0., -15., 3);
        state.handle_key_from(InputSource::Human, 125, false, 4);
        assert_eq!(state.outputs()[0].scale_120, 126);
        state.remove_output(state.outputs()[0].number);
    });
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    drop(control);
    let mut control = Control::connect(&compositor);
    assert!(decide(&mut control, "confirm_output", deadline).contains("error"));
    assert_eq!(
        control.ask(r#"{"op":"configure_output","name":"HDMI-A-1","scale":150}"#),
        OK
    );
    assert!(std::fs::read_to_string(&path).unwrap().contains(&saved));
}

#[test]
fn a_failed_keep_leaves_the_old_layout_in_memory_and_the_trial_revertible() {
    let path = layout_file("trial-save-error");
    std::fs::create_dir(path.with_extension("new")).unwrap();
    let compositor = plugged(path.clone());
    let before = rects(&compositor);
    let mut control = Control::connect(&compositor);
    let deadline = trial(&mut control);
    assert!(decide(&mut control, "confirm_output", deadline).contains("error"));
    assert_eq!(compositor.with(|state| state.saved_mode(MONITOR)), None);
    assert_eq!(decide(&mut control, "revert_output", deadline), OK);
    assert_eq!(rects(&compositor), before);
    assert!(!path.exists());
}

#[test]
fn a_trial_rejects_incomplete_ambiguous_or_unchanged_modes_without_touching_the_layout() {
    let path = layout_file("trial-invalid");
    let compositor = plugged(path.clone());
    let mut control = Control::connect(&compositor);
    let before = rects(&compositor);
    for invalid in [
        r#"{"op":"trial_output","name":"DP-1","width":1920,"height":1080}"#,
        r#"{"op":"trial_output","name":"DP-1","width":1920,"height":1080,"refresh":0}"#,
        r#"{"op":"trial_output","name":"DP-1","width":1920,"height":1080,"refresh":59999}"#,
        r#"{"op":"trial_output","name":"DP-1","width":2560,"height":1440,"refresh":60000}"#,
        r#"{"op":"trial_output","name":"DP-1","width":1920,"height":1080,"refresh":60000,"scale":180}"#,
        r#"{"op":"confirm_output","name":"DP-1"}"#,
        r#"{"op":"confirm_output","name":"DP-1","deadline_ns":1}"#,
    ] {
        assert!(control.ask(invalid).contains("error"), "{invalid}");
    }
    assert_eq!(rects(&compositor), before);
    assert!(!path.exists());
}
